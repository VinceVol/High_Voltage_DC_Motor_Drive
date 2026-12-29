//! This module owns the main safety bits surrounding the operation of the motor controller
//! on BoardV1 there are only a few MCU controllable safety circuits
//! 1. Gate drive enable pin
//! 2. PWM output setpoint
//!
//! In addition to controlling these values, this module is in charge of the `CONT_STATE`
//! which essentially means that if something bad happens, this module needs to make sure
//! that error state is latched and that the system cannot try and resume normal operations
//! afterwards

use core::cell::RefCell;

//High speed safety checks
use defmt::Format;
use embassy_sync::{
    blocking_mutex::{raw::CriticalSectionRawMutex, Mutex},
    watch::Watch,
};

use crate::drivers::pwm_wrap_int::{
    pre_charge::PreChargeState, pwm_drive::h_bridge_dis_all,
    safety_checks::ControllerState::NormalOp, *,
};

// ****************************************************************************************************************************************************
// # TYPE DEFINITIONS
// ****************************************************************************************************************************************************
/// This enum contains the different adc read hw options
#[derive(Clone, Copy, PartialEq)]
pub enum ControllerState {
    /// Controller is in the pre charge stage for the caps
    PreCharge,

    /// Controller is in normal operation
    NormalOp(Direction),

    /// Controller is NG - no good - some error has occured
    NG(ControllerError),
}

/// Controller Error enum represents the overarching ways the motor controller can fail
/// `HallError` and `PreChargeError` have nested errors within themselves but as of 12-27-26
/// those nested errors aren't being put to use -- this will change in a future update
#[derive(Clone, Copy, Format, PartialEq, Eq)]
pub enum ControllerError {
    /// Current out of preset range
    CurrentOOR,

    /// Voltage out of set range
    VoltageOOR,

    /// Motor has stalled
    Stall,

    /// Speed reading error
    HallError,

    /// Pre charge circuit error
    PreChargeError,
}

impl ControllerError {
    /// This is a helper function for printing the errors that have occured on the
    /// ssd1306 display or in a println! statement
    pub const fn as_msg(self) -> &'static str {
        match self {
            ControllerError::CurrentOOR => "CURR OOR",
            ControllerError::VoltageOOR => "VOLT OOR",
            ControllerError::Stall => "MOTOR STALL",
            ControllerError::HallError => "HALL FAULT",
            ControllerError::PreChargeError => "PRECHARGE ERR",
        }
    }
}

// ****************************************************************************************************************************************************
// # GLOBAL VARIABLES
// ****************************************************************************************************************************************************
/// state watch used for top level tasks like displaying the err state if there is one
pub static STATE_WATCH: Watch<CriticalSectionRawMutex, ControllerState, 5> = Watch::new();

// ****************************************************************************************************************************************************
// # LOCAL VARIABLES
// ****************************************************************************************************************************************************
/// Mutex that directly controls the output of GPIO that enables the gate drives
static DR_EN_GPO: Mutex<CriticalSectionRawMutex, RefCell<Option<Output<'static>>>> =
    Mutex::new(RefCell::new(None));

/// Controller state saved in a blocking mutex such that isrs can use it and disable everything if needed
/// local as we only want to access it through mutate & read methods
static CONT_STATE: Mutex<CriticalSectionRawMutex, RefCell<ControllerState>> =
    Mutex::new(RefCell::new(ControllerState::PreCharge));

/// ## High Voltage Checks
/// Lower high voltage limit
const HV_UNDER_VOLT: f32 = 150f32;
/// Upper high voltage limit
const HV_OVER_VOLT: f32 = 170f32;

/// ## Current Checks
/// Upper current limit
const OVER_I: f32 = 15000f32; //mA

// ****************************************************************************************************************************************************
// # PUBLIC FUNCTIONS
// ****************************************************************************************************************************************************
/// This function allows main to initialize the `DR_EN_GPO` with the peripheral without
/// exposing the mutex to the rest of the program.
///
/// ## Safety
/// The initialization obviously needs to correspond to the actual hardware gpio or this won't work
///
/// Output should default low on startup
pub fn init_dr_en_gpio(dr_en_gpio: Output<'static>) {
    DR_EN_GPO.lock(|cell| *cell.borrow_mut() = Some(dr_en_gpio));
}

/// Function that checks the current controller state
pub fn get_controller_state() -> ControllerState {
    CONT_STATE.lock(|cell| *cell.borrow())
}

/// ## IMPORTANT
/// This serves as the main init function for the entire controller where the drives are
/// disabled, the pwm output is disabled and the precharging of the caps starts off
///
/// The main mutex surrounding the controller state: `CONT_STATE` is set on startup
/// but the functions following the `startup controller()` fn will modify it's state
pub fn startup_controller() {
    //disable eveything on startup
    disable_drives();
    h_bridge_dis_all(); //turn pwm fully off

    //Run the precharge fn
    // TODO
    // start_pre_chg();

    //Update state
    set_cont_state(ControllerState::PreCharge);

    //Update top level
    STATE_WATCH.sender().send(ControllerState::PreCharge); //let top level know state
}

/// pub facing fn for transitioning from the precharge state to the normal operating state
/// gets called furing `update_pre_charge(raw_hv)` in *pwm_wrap_int.rs* once the voltage converges
pub fn set_controller_normal() {
    //TODO
    // if get_controller_state() == ControllerState::PreCharge
    //     && get_pre_chg_state() == PreChargeState::FetOpenConverged
    // {
    //     //attempt to conclude the precharge stage if it fails any reason latch into an
    //     // error state
    //     if finish_precharge().is_none() {
    //         trig_controller_err(ControllerError::PreChargeError);
    //         //important to return otherwise the trig_error
    //         return;
    //     }

    //     enable_drives();
    //     let cur_dir = DIR_COMMAND.lock(|cell| *cell.borrow());
    //     set_cont_state(NormalOp(cur_dir));
    // }
}

/// This is a public fn for latching the controller into an error state
pub fn trig_controller_err(error_state: ControllerError) {
    disable_drives();
    h_bridge_dis_all(); //turn pwm fully off
    set_cont_state(ControllerState::NG(error_state));
}

/// Simple inline function for checking that the high voltage voltage is in spec during
/// `NormalOp`
#[inline]
pub fn check_high_volt(high_volt: f32) {
    if high_volt > HV_UNDER_VOLT || high_volt < HV_OVER_VOLT {
        trig_controller_err(ControllerError::VoltageOOR)
    }
}

/// Simple inline function for checking that the motor current reading is in spec during
/// `NormalOp`
#[inline]
pub fn check_current(i_read: f32) {
    if i_read > OVER_I {
        trig_controller_err(ControllerError::CurrentOOR)
    }
}

// ****************************************************************************************************************************************************
// # PRIVATE FUNCTIONS
// ****************************************************************************************************************************************************
/// EN drive helper function -- confirms first that the controller state isn't faulted
fn enable_drives() {
    if matches!(get_controller_state(), ControllerState::NormalOp(_)) {
        DR_EN_GPO.lock(|cell| cell.borrow_mut().as_mut().unwrap().set_high());
    } else {
        disable_drives();
    }
}
/// DIS drive helper function -- mainly to prevent the mutex from floating around the public fns
fn disable_drives() {
    DR_EN_GPO.lock(|cell| cell.borrow_mut().as_mut().unwrap().set_low());
}
/// Controller state change helper function -- makes sure the controller isn't in a error state before
/// allowing for the change
fn set_cont_state(new_state: ControllerState) {
    //if we're not in the NG state then allow for a state change
    if !matches!(get_controller_state(), ControllerState::NG(_)) {
        CONT_STATE.lock(|cell| *cell.borrow_mut() = new_state);
    }
}
