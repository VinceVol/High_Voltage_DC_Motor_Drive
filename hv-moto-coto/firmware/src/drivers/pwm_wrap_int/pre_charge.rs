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

struct PreChargeCircuit {
    state: PreChargeState,
    todo!();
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
static RIPPLE_CNT_IN_CLEAR: AtomicU16 = AtomicU16::new(0); //Keep track of number of values clearing hv precharge
const RIPPLE_CNT_TO_PASS: u16 = 1000;
const RIPPLE_VPP_TO_CLEAR: u16 = 3;
static RIPPLE_MIN: AtomicU16 = AtomicU16::new(0);
static RIPPLE_MAX: AtomicU16 = AtomicU16::new(200);

// ****************************************************************************************************************************************************
// # PUBLIC FUNCTIONS
// ****************************************************************************************************************************************************
/// This function allows main to initialize the `PRE_CHG_FET_GPO`with the peripheral without
/// exposing the mutex to the rest of the program.
///
/// # Safety
/// It is imperative that the `fet_gpio` represents `p.PIN_20` on Board_V1 otherwise we'll be switching some
/// random pin
///
/// **It is even more imperative that the output is set up to default low otherwise the precharge resistor
/// will be bypassed on startup**
pub fn init_pre_charge_gpio(fet_gpio: Output<'static>) {
    PRE_CHG_FET_GPO.lock(|cell| *cell.borrow_mut() = Some(fet_gpio));
}

/// Function that checks the current state of the pre charge circuit
pub fn get_pre_chg_state() -> PreChargeState {
    PRE_CHG_STATE.lock(|cell| *cell.borrow())
}

/// Function that boots up the pre charge
/// checks to make sure the `CONT_STATE` is in `ControllerState::PreCharge `or latches to
/// a fault state
///
/// Multiple things in here can set a `PreChargeState::Faulted(PreChargeFault::ImproperTrigger)`
/// - ControllerState != PreCharge
/// - PreChargeState is already a fault
/// - Pre charge Timer has already been started
pub fn start_pre_chg() {
    //Tell the fet to stay open -- should already be open if initialized properly
    PRE_CHG_FET_GPO.lock(|cell| cell.borrow_mut().as_mut().unwrap().set_low());

    if improper_trigger() {
        return;
    }

    //Check if the timer for the precharge has been started, if not start it
    TIME_STARTED.lock(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.is_none() {
            *guard = Some(Instant::now());
        } else {
            PRE_CHG_STATE.lock(|cell| {
                *cell.borrow_mut() = PreChargeState::Faulted(PreChargeFault::ImproperTrigger)
            });
        }
    });
}

/// ## MAIN PRE-CHARGE FUNCTION LOGIC
/// At the pwm_int_wrap frequency, check the hv bus:
///  1. Is the pre charge circuit being updated at the wrong time
///  2. Has it taken too long to either reach the threshold voltage or to hit steady state
///     prior to passing the threshold voltage
///  3. Check if the hv buss has passed the threshold voltage
///  4. If the hv bus has passed the threshold voltage and reached steady state then tell the
///     controller to continue into normal operation
pub fn update_pre_charge(cur_hv: f32) {
    //improper_trigger() checks and updates the state accordingly
    if improper_trigger() {
        trig_controller_err(super::safety_checks::ControllerError::PreChargeError);
        return;
    }

    //timed_out() checks and updates the state accordingly
    if timed_out() {
        trig_controller_err(super::safety_checks::ControllerError::PreChargeError);
        return;
    }

    // if in the FetOpenNotConverged state check for convergence
    // converged() is already updating the state which is why we dont see that happening here
    match get_pre_chg_state() {
        PreChargeState::FetOpenCharging if cur_hv > THRESH_VOLT_CHG => {
            set_pre_charge_state(PreChargeState::FetOpenNotConverged);
        }
        PreChargeState::FetOpenNotConverged if converged(cur_hv as u16) => {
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
pub fn finish_precharge() -> Option<()> {
    if get_pre_chg_state() == PreChargeState::FetOpenConverged {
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

// ****************************************************************************************************************************************************
// # PRIVATE FUNCTIONS
// ****************************************************************************************************************************************************
///
/// Helper function to check:
/// - Is the controller in the right state? `ControllerState::PreCharge`
/// - Is the pre charge state already faulted? `check_pre_chg().is_faulted()`
///
/// Sets the precharge state on its own to a trigger error
#[inline]
fn improper_trigger() -> bool {
    if get_controller_state() != ControllerState::PreCharge || get_pre_chg_state().is_faulted() {
        set_pre_charge_state(PreChargeState::Faulted(PreChargeFault::ImproperTrigger));
        return true;
    }
    false
}

/// Helper function to check for timeouts based on `PreChargeState`:
/// - `PreChargeState::FetOpenCharging`: have we crossed the `THRESH_VOLT_CHG` within `THRESH_TIME_TO_PANIC_MS`
/// - `PreChargeState::FetOpenNotConverged`: have we reached steady state  within `RIPPLE_TIME_TO_PANIC_MS`
///
#[inline]
fn timed_out() -> bool {
    match get_pre_chg_state() {
        PreChargeState::FetOpenCharging
            if TIME_STARTED.lock(|cell| cell.borrow().unwrap().elapsed().as_millis())
                > THRESH_TIME_TO_PANIC_MS =>
        {
            set_pre_charge_state(PreChargeState::Faulted(PreChargeFault::Timeout));
            return true;
        }
        PreChargeState::FetOpenNotConverged
            if TIME_STARTED.lock(|cell| cell.borrow().unwrap().elapsed().as_millis())
                > RIPPLE_TIME_TO_PANIC_MS =>
        {
            set_pre_charge_state(PreChargeState::Faulted(PreChargeFault::Ripple));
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
fn converged(new_volt: u16) -> bool {
    // If the count is at 0 then the the min and max need to be set to new_volt
    if RIPPLE_CNT_IN_CLEAR.load(Relaxed) == 0 {
        RIPPLE_MIN.store(new_volt, Relaxed);
        RIPPLE_MAX.store(new_volt, Relaxed);
        RIPPLE_CNT_IN_CLEAR.fetch_add(1, Relaxed);
        return false;
    }

    //Update min and max
    if new_volt < RIPPLE_MIN.load(Relaxed) {
        RIPPLE_MIN.store(new_volt, Relaxed);
    } else if new_volt > RIPPLE_MAX.load(Relaxed) {
        RIPPLE_MAX.store(new_volt, Relaxed);
    }

    //if within the vpp then incread CNT_IN_CLEAR otherwise reset the count
    if RIPPLE_MAX.load(Relaxed) - RIPPLE_MIN.load(Relaxed) <= RIPPLE_VPP_TO_CLEAR {
        RIPPLE_CNT_IN_CLEAR.fetch_add(1, Relaxed);
    } else {
        RIPPLE_MIN.store(0, Relaxed);
        RIPPLE_MAX.store(200, Relaxed);
        RIPPLE_CNT_IN_CLEAR.store(0, Relaxed);
    }

    //Check whether we've reacehd an acceptable number of passing data points
    // if we've passed then set the state to converged
    if RIPPLE_CNT_IN_CLEAR.load(Relaxed) >= RIPPLE_CNT_TO_PASS {
        set_pre_charge_state(PreChargeState::FetOpenConverged);
        true
    } else {
        false
    }
}

/// Helper fn to set pre charge state, makes sure the pre charge state isn't already in a error state
fn set_pre_charge_state(new_state: PreChargeState) {
    if !matches!(get_pre_chg_state(), PreChargeState::Faulted(_)) {
        PRE_CHG_STATE.lock(|cell| *cell.borrow_mut() = new_state);
    }
}
