//! High level state machine driver for the entire motor controller
//! This module owns the main safety bits surrounding the operation of the motor controller
//! on BoardV1 there are only a few MCU controllable safety circuits
//! 1. Gate drive enable pin
//! 2. PWM output setpoint
//!
//! In addition to controlling these values, this module is in charge of the `CONT_STATE`
//! which essentially means that if something bad happens, this module needs to make sure
//! that error state is latched and that the system cannot try and resume normal operations
//! afterwards

use core::{cell::RefCell, sync::atomic::AtomicU8};

//High speed safety checks
use defmt::Format;
use embassy_rp::gpio::Output;
use embassy_sync::{
    blocking_mutex::{raw::CriticalSectionRawMutex, Mutex},
    watch::Watch,
};

use crate::drivers::pwm_wrap_int::pwm_drive::{h_bridge_dis_all, Direction};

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

    /// Controller is faulted
    Fault(ControllerError),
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

/// Atomic version of `ControllerState` for sharing the current state quickly
struct AtomicControllerState(AtomicU8);

/// Main struct that lives in `PWM_IRQ_WRAP_0` it contains the methods needed to step
/// the controller through its different operational states
///
/// # Safety
/// Critical that the `dr_en_fet` owns the `PIN01` in accordance with the board layout
pub struct Controller {
    /// Owns the gpio that enables or disables the gate drives
    dr_en_fet: Output<'static>,

    /// Controller state that lives within the struct
    cont_state: ControllerState,
}

// ****************************************************************************************************************************************************
// # GLOBAL VARIABLES
// ****************************************************************************************************************************************************

/// The globally readable controller state updated by `Controller.update_atomic`
pub static CONTROLLER_STATE: AtomicControllerState =
    AtomicControllerState::new(ControllerState::PreCharge);

// ****************************************************************************************************************************************************
// # LOCAL VARIABLES
// ****************************************************************************************************************************************************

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
//
impl AtomicControllerState {
    #[inline]
    pub fn load(&self) -> Option<ControllerState> {
        ControllerState::decode_u8(self.0.load(core::sync::atomic::Ordering::Acquire))
    }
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

/// This function allows main to initialize the `dr_en_fet` with the peripheral.
///
/// ## Safety
/// The initialization obviously needs to correspond to the actual hardware gpio or this won't work
///
/// Output should default low on startup
impl Controller {
    /// This `init` needs to be called in main where access to the peripherals is easy.
    /// `Controller` defaults to the precharge state
    pub fn init(dr_en_gpio: Output<'static>) -> Self {
        Self {
            dr_en_fet: dr_en_gpio,
            cont_state: ControllerState::PreCharge,
        }
    }

    /// A helper fn that should tie directly to `init` inside `main` to get things
    /// going -- disables the h bridge and sets the atomic controller state
    pub fn startup(&mut self) {
        //disable everything
        self.dr_en_fet.set_low();
        h_bridge_dis_all();

        //update atomic so PreChargeCircuit knows to startup
        self.update_atomic();
    }

    /// Method for broadcasting the structs current controller state
    pub fn update_atomic(&self) {
        CONTROLLER_STATE.store(self.cont_state);
    }
}

/// pub facing fn for transitioning from the precharge state to the normal operating state
/// gets called furing `update_pre_charge(raw_hv)` in *pwm_wrap_int.rs* once the voltage converge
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

// ****************************************************************************************************************************************************
// # PRIVATE FUNCTIONS
// ****************************************************************************************************************************************************
//
impl ControllerState {
    #[inline(always)]
    const fn encode_u8(&self) -> u8 {
        match self {
            ControllerState::PreCharge => 0,
            ControllerState::NormalOp(dir) => {
                0x10 | match dir {
                    Direction::Forward => 0,
                    Direction::Reverse => 1,
                }
            }
            ControllerState::Fault(controller_error) => {
                0x20 | match controller_error {
                    ControllerError::CurrentOOR => 0,
                    ControllerError::VoltageOOR => 1,
                    ControllerError::Stall => 2,
                    ControllerError::HallError => 3,
                    ControllerError::PreChargeError => 4,
                }
            }
        }
    }

    #[inline(always)]
    const fn decode_u8(num: u8) -> Option<ControllerState> {
        match num {
            0 => Some(ControllerState::PreCharge),
            0x10 => Some(ControllerState::NormalOp(Direction::Forward)),
            0x11 => Some(ControllerState::NormalOp(Direction::Reverse)),
            0x20 => Some(ControllerState::Fault(ControllerError::CurrentOOR)),
            0x21 => Some(ControllerState::Fault(ControllerError::VoltageOOR)),
            0x22 => Some(ControllerState::Fault(ControllerError::Stall)),
            0x23 => Some(ControllerState::Fault(ControllerError::HallError)),
            0x24 => Some(ControllerState::Fault(ControllerError::PreChargeError)),
            _ => None,
        }
    }
}

impl AtomicControllerState {
    /// `AtomicControllerState` initialization function
    const fn new(state: ControllerState) -> Self {
        Self(AtomicU8::new(state.encode_u8()))
    }

    /// Latching store method that checks to make sure the ControllerState isn't faulted
    /// keeping this private should also help prevent unwanted changes
    #[inline]
    fn store(&self, val: ControllerState) {
        if self
            .load()
            .is_none_or(|cont_state| !matches!(cont_state, ControllerState::Fault(_)))
        {
            self.0
                .store(val.encode_u8(), core::sync::atomic::Ordering::Release);
        }
    }
}
