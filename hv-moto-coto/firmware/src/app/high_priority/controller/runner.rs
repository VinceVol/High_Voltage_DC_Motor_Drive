//! The runner owns enabling the drives and running the superstate

use embassy_rp::gpio::Output;

use crate::app::high_priority::controller::superstate::{
    ControllerActions, ControllerEvent, ControllerHSM,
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
    pub pre_charge: Option<bool>,
    //TODO lots of missing outcomes
}
/// This struct is a wrapper around the `ControllerHSM` that takes ownership of the controlled peripherals
struct ControllerRunner {
    /// Owns the gpio that enables or disables the gate drives
    dr_en_fet: Output<'static>,
    /// Controller state that lives within the struct
    hsm: ControllerHSM,
}

// ****************************************************************************************************************************************************
// # PUBLIC FUNCTIONS
// ****************************************************************************************************************************************************
//
impl ControllerRunner {
    pub fn step(&mut self, event: ControllerEvent) -> ControllerStepOutcome {
        let actions = self.hsm.dispatch(event);

        // React to enable drive instructions
        if let Some(dr_en) = actions.drive_en {
            if dr_en {
                self.dr_en_fet.set_high();
            } else {
                self.dr_en_fet.set_low();
            }
        }
        ControllerStepOutcome::from_actions(actions)
    }
}

// ****************************************************************************************************************************************************
// # PRIVATE FUNCTIONS
// ****************************************************************************************************************************************************
//
impl ControllerStepOutcome {
    /// Helper fn to generate a `ControllerStepOutcome` from `ControllerActions`
    fn from_actions(actions: ControllerActions) -> Self {
        Self {
            pre_charge: actions.pre_charge_active,
        }
    }
}
