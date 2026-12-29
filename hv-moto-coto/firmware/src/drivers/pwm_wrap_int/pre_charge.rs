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
use core::sync::atomic::{AtomicU8, Ordering};

use embassy_rp::gpio::Output;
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

/// `AtomicU8` wrapper for `PreChargeState` such that the state can be written and read to at high speeds
pub struct AtomicPreChargeState(AtomicU8);

///`PreChargeCircuit` marks the struct containing all pertanent information for the precharge circuit that must live on past
/// a single function call
///
/// The `PreChargeState` itself needs to be accessible to other functions and is stored within it's own atomic: `AtomicPreChargeState`
pub struct PreChargeCircuit {
    /// `state` owns the ISR `PreChargeState`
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
// # GLOBAL VARIABLES
// ****************************************************************************************************************************************************
//
/// publicly accessible pre charge circuit state.
/// - `.store` is only happening within the module
/// - `.load` is accessible everywhere
///
/// The atomic should mainly be used by the *app/controller.rs* module to decide when the controller is
/// ok to move into the `NormalOp` state
pub static PRE_CHARGE_STATE: AtomicPreChargeState =
    AtomicPreChargeState::new(PreChargeState::FetOpenCharging);

// ****************************************************************************************************************************************************
// # LOCAL VARIABLES
// ****************************************************************************************************************************************************
// ### Timeout Fault
/// How much time do we have to hit the `THRESH_VOLT_CHG`
const THRESH_TIME_TO_PANIC_MS: u64 = 500;
/// The voltage threwhold we'd like to cross during precharge
const THRESH_VOLT_CHG: f32 = 150f32;

// ### Ripple Fault
/// How much total time the precharge circuit must be in action to stop trying to reach a steady state voltage on the bus.
const RIPPLE_TIME_TO_PANIC_MS: u64 = THRESH_TIME_TO_PANIC_MS + 500;

/// The number of good in range voltage readings needed to wrap up the precharge sequence
const RIPPLE_CNT_TO_PASS: u16 = 1000;

/// The voltage range *vpp* allowed to continue adding to the `RIPPLE_CNT_TO_PASS`
const RIPPLE_VPP_TO_CLEAR: u16 = 3;

/// Default max ripple setting
const RIPPLE_MAX_DEF: u16 = 200;

/// Default min ripple setting
const RIPPLE_MIN_DEF: u16 = 0;

// ****************************************************************************************************************************************************
// # PUBLIC FUNCTIONS
// ****************************************************************************************************************************************************
/// Simple methods for PreChargeState to indicate status
impl PreChargeState {
    /// Check whether the pre charge state is generally faulted
    pub fn is_faulted(&self) -> bool {
        matches!(self, Self::Faulted(_))
    }
}

impl AtomicPreChargeState {
    /// Classic load fn for an atomic
    #[inline]
    pub fn load(&self) -> Option<PreChargeState> {
        PreChargeState::decode_u8(self.0.load(Ordering::Acquire))
    }
}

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

    /// Public facing fn so the ISR can call to update the atomic state of the `PreChargeCircuit`: `PRE_CHARGE_STATE`.
    /// This way all internal state checks and changes happen fast but in the ISR we can call for an `.update_atomic()`
    /// so the rest of the program knows the state.
    ///
    /// This is notably also the only location that the `PRE_CHARGE_STATE` sees a `.store()` method call
    pub fn update_atomic(&self) {
        PRE_CHARGE_STATE.store(self.state)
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
            self.state = PreChargeState::FetClosed;

            //close actual fet to bypass precharge resistor
            self.fet.set_high();
            Some(())
        } else {
            //throw error if calling the finish precharge during the wrong state
            self.state = PreChargeState::Faulted(PreChargeFault::ImproperTrigger);
            None
        }
    }
}

// ****************************************************************************************************************************************************
// # PRIVATE FUNCTIONS
// ****************************************************************************************************************************************************
//
/// Simple methods for PreChargeState to indicate status
impl PreChargeState {
    /// Encodes the `PreChargeState` into a u8 so it can be stored in an atomic
    #[inline(always)]
    const fn encode_u8(&self) -> u8 {
        match *self {
            Self::FetOpenCharging => 0,
            Self::FetOpenNotConverged => 1,
            Self::FetOpenConverged => 2,
            Self::FetClosed => 3,
            Self::Faulted(fault) => {
                0x80 | match fault {
                    PreChargeFault::Timeout => 0,
                    PreChargeFault::Ripple => 1,
                    PreChargeFault::ImproperTrigger => 2,
                }
            }
        }
    }

    /// Decodes a `u8` into a `PreChargeState`
    ///
    /// # Safety
    /// The numbers being matches here need to match the numbers seen in `encode_u8`,
    /// it would be safer to use constants for this but I dont want to gum up the module.
    #[inline(always)]
    fn decode_u8(num: u8) -> Option<PreChargeState> {
        match num {
            0 => Some(PreChargeState::FetOpenCharging),
            1 => Some(PreChargeState::FetOpenNotConverged),
            2 => Some(PreChargeState::FetOpenConverged),
            3 => Some(PreChargeState::FetClosed),
            0x80 => Some(PreChargeState::Faulted(PreChargeFault::Timeout)),
            0x81 => Some(PreChargeState::Faulted(PreChargeFault::Ripple)),
            0x82 => Some(PreChargeState::Faulted(PreChargeFault::ImproperTrigger)),
            _ => None,
        }
    }
}

impl AtomicPreChargeState {
    /// Classic initialization fn for an atomic
    const fn new(state: PreChargeState) -> Self {
        Self(AtomicU8::new(state.encode_u8()))
    }

    /// Store fn for atomic
    ///
    /// # Safety
    /// This function is intentionally private such that only this module can change the global
    /// `AtomicPreChargeState` state.
    ///
    /// Additionally, this function is checking that the state is not faulted before allowing for a change
    #[inline]
    fn store(&self, state: PreChargeState) {
        if self.load().is_none_or(|s| !s.is_faulted()) {
            self.0.store(state.encode_u8(), Ordering::Release);
        }
    }
}

impl PreChargeCircuit {
    /// Helper function to check:
    /// - Is the controller in the right state? `ControllerState::PreCharge`
    /// - Is the pre charge state already faulted? `check_pre_chg().is_faulted()`
    ///
    /// Sets the precharge state on its own to a trigger error
    #[inline]
    fn improper_trigger(&mut self) -> bool {
        if get_controller_state() != ControllerState::PreCharge {
            //The store function is already preventing overwriting a fault which is why I don't bother
            // filtering for a fault vs is_none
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
                if self
                    .timer
                    .is_some_and(|t| t.elapsed().as_millis() >= THRESH_TIME_TO_PANIC_MS) =>
            {
                self.state = PreChargeState::Faulted(PreChargeFault::Timeout);
                return true;
            }
            PreChargeState::FetOpenNotConverged
                if self
                    .timer
                    .is_some_and(|t| t.as_millis() >= RIPPLE_TIME_TO_PANIC_MS) =>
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
