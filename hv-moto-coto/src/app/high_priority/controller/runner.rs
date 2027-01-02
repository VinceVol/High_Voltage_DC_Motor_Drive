//! The runner owns enabling the drives and running the superstate

use embassy_rp::gpio::Output;

use crate::app::high_priority::{
    controller::superstate::{ControllerActions, ControllerEvent, ControllerHSM, ControllerState},
    pre_charge::hsm::PreChargeEvent,
};

// ****************************************************************************************************************************************************
// # TYPE DEFINITIONS
// ****************************************************************************************************************************************************
//
// TODO: Do we even need outcomes from the controller superstate? I know we need to broadcast
// the overall state during a fault but otherwise??
/// Sync actions that become events for the other state machines running in the same
/// environment
pub struct ControllerStepOutcome {
    /// PreCharge instruction
    pub pre_charge: Option<PreChargeEvent>,
    //TODO lots of missing outcomes
}
/// This struct is a wrapper around the `ControllerHSM` that takes ownership of the controlled peripherals
pub struct ControllerRunner {
    /// Owns the gpio that enables or disables the gate drives
    dr_en_fet: Output<'static>,
    /// Controller state that lives within the struct
    hsm: ControllerHSM,
    /// Owns the most recent instruction (action)
    instruction: ControllerActions,
}

// ****************************************************************************************************************************************************
// # PUBLIC FUNCTIONS
// ****************************************************************************************************************************************************
//
impl ControllerRunner {
    /// Initialization function to be called in main to pass ownership of the output from
    /// peripherals to the `ControllerRunner`
    pub fn init(dr_en_fet: Output<'static>) -> Self {
        Self {
            dr_en_fet,
            hsm: ControllerHSM::init(),
            instruction: ControllerActions::default(),
        }
    }

    /// Method called in the isr to update the `ControllerHSM` and `ControllerStepOutcome`
    pub fn step(&mut self, event: ControllerEvent) {
        let actions = self.hsm.dispatch(event);

        // React to enable drive instructions
        if let Some(dr_en) = actions.drive_en {
            if dr_en {
                self.dr_en_fet.set_high();
            } else {
                self.dr_en_fet.set_low();
            }
        }
        self.instruction = actions;
    }

    /// Runner state getter
    pub fn get_state(&self) -> ControllerState {
        self.hsm.get_state()
    }

    /// instruction getter
    pub fn get_inst(&self) -> ControllerActions {
        self.instruction
    }
}
