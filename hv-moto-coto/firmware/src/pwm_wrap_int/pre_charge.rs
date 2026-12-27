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
use core::{cell::RefCell, sync::atomic::AtomicU16};
use embassy_rp::gpio::Output;
use embassy_sync::blocking_mutex::{raw::CriticalSectionRawMutex, Mutex};
use embassy_time::Instant;

use crate::pwm_wrap_int::safety_checks::ControllerState;

/// ****************************************************************************************************************************************************
/// # TYPE DEFINITIONS
/// ****************************************************************************************************************************************************
/// Pre-charge subcircuit state machine
#[derive(Clone, Copy, PartialEq)]
pub enum PreChargeState {
    /// When the subcircuit is charging up the caps so the fet is open and the bus voltage hasn't hit steady state yet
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
    /// Pre charging process takes longer than **TIME_TO_THRESH_PANIC_MS** to reach **THRESH_VOLT_CHG**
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

/// ****************************************************************************************************************************************************
/// # GLOBAL VARIABLES
/// ****************************************************************************************************************************************************
///
/// This mutex represents the publically accessible state of the pre charge circuit
pub static PRE_CHG_STATE: Mutex<CriticalSectionRawMutex, RefCell<PreChargeState>> =
    Mutex::new(RefCell::new(PreChargeState::FetOpenNotConverged));

/// ****************************************************************************************************************************************************
/// # LOCAL VARIABLES
/// ****************************************************************************************************************************************************
///
/// ## FET CONTROL
/// Mutex that directly controls the General Purpose Output *(GPO)* that turns on and off the precharge fet.
/// we keep this local so that the only way to control this output is through exposed public fns.
const PRE_CHG_FET_GPO: Mutex<CriticalSectionRawMutex, RefCell<Option<Output<'static>>>> =
    Mutex::new(RefCell::new(None));

/// ## THRESHOLDS TO PANIC
/// Local timer to mark the start of the pre charge
const TIME_STARTED: Mutex<CriticalSectionRawMutex, RefCell<Option<Instant>>> =
    Mutex::new(RefCell::new(None));

/// ### Timeout Fault
const THRESH_TIME_TO_PANIC_MS: u64 = 500;
const THRESH_VOLT_CHG: f32 = 150f32;

/// ### Ripple Fault
const RIPPLE_TIME_TO_PANIC_MS: u64 = THRESH_TIME_TO_PANIC_MS + 500;
const RIPPLE_CNT_IN_CLEAR: AtomicU16 = AtomicU16::new(0); //Keep track of number of values clearing hv precharge
const RIPPLE_CNT_TO_PASS: u16 = 1000;
const RIPPLE_VPP_TO_CLEAR: u16 = 3;

/// ****************************************************************************************************************************************************
/// # PUBLIC FUNCTIONS
/// ****************************************************************************************************************************************************
/// This function allows main to initialize the **PRE_CHG_FET_GPO** with the peripheral without
/// exposing the mutex to the rest of the program.
///
/// # Safety
/// It is imperative that the *fet_gpio* represents *p.PIN_20* on Board_V1 otherwise we'll be switching some
/// random pin
pub fn init_pre_charge_gpio(fet_gpio: Output<'static>) {
    PRE_CHG_FET_GPO.lock(|cell| *cell.borrow_mut() = Some(fet_gpio));
}

/// Function that boots up the pre charge
/// checks to make sure the **CONT_STATE** is in *ControllerState::PreCharge* or latches to
/// a fault state
///
/// Multiple things in here can set a *PreChargeState::Faulted(PreChargeFault::ImproperTrigger)*
/// - ControllerState != PreCharge
/// - PreChargeState is already a fault
/// - Pre charge Timer has already been started
pub fn start_pre_chg() {
    // If the controller isn't in the precharge state then set error state
    // Also if the precharge state is already an error state then set error
    if ControllerState::read(|state| state.clone()) != ControllerState::PreCharge
        || check_pre_chg().is_faulted()
    {
        PRE_CHG_STATE.lock(|cell| {
            *cell.borrow_mut() = PreChargeState::Faulted(PreChargeFault::ImproperTrigger)
        });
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
/// TODO
pub fn update_pre_charge(cur_hv: f32) -> PreChargeState {
    todo!();
}

/// ****************************************************************************************************************************************************
/// # PRIVATE FUNCTIONS
/// ****************************************************************************************************************************************************
///
/// Function that checks the current state of the pre charge circuit
fn check_pre_chg() -> PreChargeState {
    PRE_CHG_STATE.lock(|cell| *cell.borrow())
}
