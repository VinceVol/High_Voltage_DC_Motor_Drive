//! Responsible for handling everything surrounding the precharge sub circuit.
//! The reliability of the voltage sense is mid and hence checking that the cap bus
//! voltage has reached steady state during pre-charge should be done alongside a
//! threshold and delay to make sure the caps are pre charged prior to bypassing
//! the pre charge resistor.
//!
//! The gpio controlling the pre charge resistor bypass fet is stored in a local
//! const mutex, where this file provides methods for setting that mutex via some
//! public functions
//!
//! Furthermore a few public facing functions are used to interface with opening and
//! closing the fet
use core::{
    cell::RefCell,
    sync::atomic::{AtomicU16, Ordering::Relaxed},
};
use embassy_rp::gpio::Output;
use embassy_sync::blocking_mutex::{raw::CriticalSectionRawMutex, Mutex};
use embassy_time::Instant;

use crate::drivers::pwm_wrap_int::safety_checks::{
    get_controller_state, set_controller_normal, trig_controller_err, ControllerState,
};

// ****************************************************************************************************************************************************
// # TYPE DEFINITIONS
// ****************************************************************************************************************************************************
/// Pre-charge subcircuit state machine
#[derive(Clone, Copy, PartialEq)]
pub enum PreChargeState {
    /// When the subcircuit is charging the cap and the bus voltage hasn't crossed the `THRESH_VOLT_CHG`
    FetOpenCharging,

    /// When the subcircuit has cross the threshold but the bus voltage hasn't hit steady state yet
    FetOpenNotConverged,

    /// When the subcircuit is charging up the caps so the fet is open but the bus voltage has hit steady state
    FetOpenConverged,

    /// When the subcircuit is bypassed due to normal and proper running conditions
    FetClosed,

    /// When the pre charging faults due to a timeout, voltage ripple, or failure to hit threshold
    Faulted(PreChargeFault),
}

/// Pre charge circuit failure modes
#[derive(Clone, Copy, PartialEq)]
pub enum PreChargeFault {
    /// Pre charging process takes longer than `TIME_TO_THRESH_PANIC_MS` to reach `THRESH_VOLT_CHG`
    Timeout,

    /// Post convergence voltage ripple stays within **RIPPLE_VPP_TO_CLEAR** for **RIPPLE_CNT_TO_PASS** counts
    /// while within the **RIPPLE_TIME_TO_PANIC_MS** time frame
    Ripple,

    /// Pre charge step triggered in the wrong **ControllerState**
    ImproperTrigger,
}

/// Simple methods for PreChargeState to indicate status
impl PreChargeState {
    /// Check whether the pre charge state is generally faulted
    fn is_faulted(&self) -> bool {
        matches!(self, Self::Faulted(_))
    }
}

///`PreChargeCircuit` marks the struct containing all pertanent information for the precharge circuit that must live on past
/// a single function call
pub struct PreChargeCircuit {
    /// state = current state of the ciruit
    state: PreChargeState,

    /// `fet` controls the gpio that en or disables the fet
    fet: Output<'static>,

    /// `timer` is initialized during startup to keep track of whether the pre charge has timed out
    timer: Option<Instant>,

    /// `rppl_cnt_in_clr` is a number representing the total number of voltage values, post reaching the `THRESH_VOLT_CHG`
    /// that remain within `RIPPLE_VPP_TO_CLEAR`
    rppl_cnt_in_clr: u16,

    /// `rppl_min` is the minimum voltage seen in the current go at `rppl_cnt_in_clr`
    rppl_min: u16,

    /// `rppl_max` is the maximum voltage seen in the current go at `rppl_cnt_in_clr`
    rppl_max: u16,
}

// ****************************************************************************************************************************************************
// # LOCAL VARIABLES
// ****************************************************************************************************************************************************
/// This mutex represents the locally accessible state of the pre charge circuit
/// We keep it local so that the rest of the program cannot write to the state
static PRE_CHG_STATE: Mutex<CriticalSectionRawMutex, RefCell<PreChargeState>> =
    Mutex::new(RefCell::new(PreChargeState::FetOpenNotConverged));

/// ## FET CONTROL
/// Mutex that directly controls the General Purpose Output *(GPO)* that turns on and off the precharge fet.
/// we keep this local so that the only way to control this output is through exposed public fns.
static PRE_CHG_FET_GPO: Mutex<CriticalSectionRawMutex, RefCell<Option<Output<'static>>>> =
    Mutex::new(RefCell::new(None));

/// ## THRESHOLDS TO PANIC
/// Local timer to mark the start of the pre charge
static TIME_STARTED: Mutex<CriticalSectionRawMutex, RefCell<Option<Instant>>> =
    Mutex::new(RefCell::new(None));

/// ### Timeout Fault
/// How much time do we have to hit the `THRESH_VOLT_CHG`
const THRESH_TIME_TO_PANIC_MS: u64 = 500;
/// The voltage threwhold we'd like to cross during precharge
const THRESH_VOLT_CHG: f32 = 150f32;

/// ### Ripple Fault
const RIPPLE_TIME_TO_PANIC_MS: u64 = THRESH_TIME_TO_PANIC_MS + 500;
const RIPPLE_CNT_TO_PASS: u16 = 1000;
const RIPPLE_VPP_TO_CLEAR: u16 = 3;
const RIPPLE_MAX_DEF: u16 = 200;
const RIPPLE_MIN_DEF: u16 = 0;

// ****************************************************************************************************************************************************
// # PUBLIC FUNCTIONS
// ****************************************************************************************************************************************************
impl PreChargeCircuit {
    /// This function allows for the initialization of the struct, given that we only want this to be contstructed
    /// once, the `PreChargeCircuit` struct should live inside of a `StaticCell` or a `Mutex<RefCell<>>` initialized
    /// in main
    ///
    /// # Safety
    /// It is imperative that the `fet_gpio` represents `p.PIN_20` on Board_V1 otherwise we'll be switching some
    /// random pin
    ///
    /// **It is even more imperative that the output is set up to default low otherwise the precharge resistor
    /// will be bypassed on startup**
    pub fn init(fet_gpio: Output<'static>) -> Self {
        Self {
            state: PreChargeState::FetOpenCharging,
            fet: fet_gpio,
            timer: None,
            rppl_cnt_in_clr: 0,
            rppl_min: RIPPLE_MIN_DEF,
            rppl_max: RIPPLE_MAX_DEF,
        }
    }

    /// Function that checks the current state of the pre charge circuit
    pub fn get_state(&self) -> &PreChargeState {
        &self.state
    }

    /// Function that boots up the pre charge
    /// checks to make sure the `CONT_STATE` is in `ControllerState::PreCharge `or latches to
    /// a fault state
    ///
    /// Multiple things in here can set a `PreChargeState::Faulted(PreChargeFault::ImproperTrigger)`
    /// - ControllerState != PreCharge
    /// - PreChargeState is already a fault
    /// - Pre charge Timer has already been started
    pub fn start_pre_chg(&mut self) {
        //Tell the fet to stay open -- should already be open if initialized properly
        self.fet.set_low();

        if self.improper_trigger() {
            return;
        }

        //Check if the timer for the precharge has been started, if not start it
        if self.timer.is_none() {
            self.timer = Some(Instant::now());
        } else {
            self.state = PreChargeState::Faulted(PreChargeFault::ImproperTrigger);
        }
    }
    /// ## MAIN PRE-CHARGE FUNCTION LOGIC
    /// At the pwm_int_wrap frequency, check the hv bus:
    ///  1. Is the pre charge circuit being updated at the wrong time
    ///  2. Has it taken too long to either reach the threshold voltage or to hit steady state
    ///     prior to passing the threshold voltage
    ///  3. Check if the hv buss has passed the threshold voltage
    ///  4. If the hv bus has passed the threshold voltage and reached steady state then tell the
    ///     controller to continue into normal operation
    pub fn update(&mut self, cur_hv: f32) {
        //improper_trigger() checks and updates the state accordingly
        if self.improper_trigger() {
            trig_controller_err(super::safety_checks::ControllerError::PreChargeError);
            return;
        }

        //timed_out() checks and updates the state accordingly
        if self.timed_out() {
            trig_controller_err(super::safety_checks::ControllerError::PreChargeError);
            return;
        }

        // if in the FetOpenNotConverged state check for convergence
        // converged() is already updating the state which is why we dont see that happening here
        match self.state.clone() {
            PreChargeState::FetOpenCharging if cur_hv > THRESH_VOLT_CHG => {
                self.state = PreChargeState::FetOpenNotConverged;
            }
            PreChargeState::FetOpenNotConverged if self.converged(cur_hv as u16) => {
                set_controller_normal();
            }
            _ => (),
        }
    }

    /// Public facing function for wrapping up the pre charge circuit
    ///
    /// # Safety
    /// Function calling this owns the operation of the pre charge fet and must react to the Option<> returned accordingly
    /// in any normal scenario this fn should only be called when it's already been confirmed that the PreChargeState is in the
    /// converged state
    pub fn finish_precharge(&mut self) -> Option<()> {
        if self.state == PreChargeState::FetOpenConverged {
            //Update state
            PRE_CHG_STATE.lock(|cell| *cell.borrow_mut() = PreChargeState::FetClosed);

            //close actual fet to bypass precharge resistor
            PRE_CHG_FET_GPO.lock(|cell| cell.borrow_mut().as_mut().unwrap().set_high());
            Some(())
        } else {
            //throw error if calling the finish precharge during the wrong state
            PRE_CHG_STATE.lock(|cell| {
                *cell.borrow_mut() = PreChargeState::Faulted(PreChargeFault::ImproperTrigger)
            });
            None
        }
    }
}

// ****************************************************************************************************************************************************
// # PRIVATE FUNCTIONS
// ****************************************************************************************************************************************************
//
impl PreChargeCircuit {
    /// Helper function to check:
    /// - Is the controller in the right state? `ControllerState::PreCharge`
    /// - Is the pre charge state already faulted? `check_pre_chg().is_faulted()`
    ///
    /// Sets the precharge state on its own to a trigger error
    #[inline]
    fn improper_trigger(&mut self) -> bool {
        if get_controller_state() != ControllerState::PreCharge {
            self.state = PreChargeState::Faulted(PreChargeFault::ImproperTrigger);
            return true;
        } else if self.state.is_faulted() {
            return true;
        }
        false
    }

    /// Helper function to check for timeouts based on `PreChargeState`:
    /// - `PreChargeState::FetOpenCharging`: have we crossed the `THRESH_VOLT_CHG` within `THRESH_TIME_TO_PANIC_MS`
    /// - `PreChargeState::FetOpenNotConverged`: have we reached steady state  within `RIPPLE_TIME_TO_PANIC_MS`
    ///
    #[inline]
    fn timed_out(&mut self) -> bool {
        match self.state {
            PreChargeState::FetOpenCharging
                if TIME_STARTED.lock(|cell| cell.borrow().unwrap().elapsed().as_millis())
                    > THRESH_TIME_TO_PANIC_MS =>
            {
                self.state = PreChargeState::Faulted(PreChargeFault::Timeout);
                return true;
            }
            PreChargeState::FetOpenNotConverged
                if TIME_STARTED.lock(|cell| cell.borrow().unwrap().elapsed().as_millis())
                    > RIPPLE_TIME_TO_PANIC_MS =>
            {
                self.state = PreChargeState::Faulted(PreChargeFault::Ripple);
                return true;
            }
            _ => (),
        }
        false
    }

    /// Helper fn that:
    /// 1. Takes the new voltage and checks wether its a new `RIPPLE_MIN` or `RIPPLE_MAX`
    /// 2. If within the bounds then add to `RIPPLE_CNT_IN_CLEAR` else update min or max and rst the count
    #[inline]
    fn converged(&mut self, new_volt: u16) -> bool {
        // If the count is at 0 then the the min and max need to be set to new_volt
        if self.rppl_cnt_in_clr == 0 {
            self.rppl_min = new_volt;
            self.rppl_max = new_volt;
            self.rppl_cnt_in_clr += 1;
            return false;
        }

        //Update min and max
        if new_volt < self.rppl_min {
            self.rppl_min = new_volt;
        } else if new_volt > self.rppl_max {
            self.rppl_max = new_volt;
        }

        //if within the vpp then incread CNT_IN_CLEAR otherwise reset the count
        if self.rppl_max - self.rppl_min <= RIPPLE_VPP_TO_CLEAR {
            self.rppl_cnt_in_clr += 1;
        } else {
            self.rppl_min = RIPPLE_MIN_DEF;
            self.rppl_max = RIPPLE_MAX_DEF;
            self.rppl_cnt_in_clr = 0;
        }

        //Check whether we've reacehd an acceptable number of passing data points
        // if we've passed then set the state to converged
        if self.rppl_cnt_in_clr >= RIPPLE_CNT_TO_PASS {
            self.state = PreChargeState::FetOpenConverged;
            true
        } else {
            false
        }
    }
}
