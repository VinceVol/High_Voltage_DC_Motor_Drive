//! The main superstate machine dictating all major state changes

use defmt::Format;

use crate::app::high_priority::pre_charge::hsm::{PreChargeEvent, PreChargeState};

// ****************************************************************************************************************************************************
// # TYPE DEFINITIONS
// ****************************************************************************************************************************************************
/// This enum represents the main controller superstate
#[derive(Clone, Copy, PartialEq)]
pub enum ControllerState {
    /// Purely firstly initialized controller state
    StartUp,
    /// Controller is in the pre charge stage for the caps
    PreCharge,
    /// Controller is changing directions or starting up/ shutting down
    MotorTransient,
    /// Controller is in normal operation
    MotorSteadyState,
    /// Controller is faulted
    Fault(ControllerFault),
}

/// Controller Error enum represents the overarching ways the motor controller can fail
#[derive(Clone, Copy, Format, PartialEq, Eq)]
pub enum ControllerFault {
    /// Current out of preset range
    CurrentOOR,
    /// Voltage out of set range
    VoltageOOR,
    /// Motor has stalled
    Stall,
    /// Speed reading error
    Hall,
    /// Pre charge circuit error
    PreCharge,
    /// State change error -- error internal to functions in this module
    Trigger,
}

/// Events being fed to the HSM -- effectively inputs to to the `.dispatch` method
pub enum ControllerEvent {
    /// Explicit operator/system request to enter pre-charge.
    StartPreCharge,
    /// Typed result bubbled up from the pre-charge substate.
    PreCharge(PreChargeState),
    /// Request to switch direction (only valid in NormalOp).
    RequestDirChange,
    /// Direction change completed.
    DirChangeComplete,
    /// Hardware or substate fault.
    Fault(ControllerFault),
}

/// Controller Hiearchal state machine
pub struct ControllerHSM {
    /// Owns the controller state
    state: ControllerState,
}

/// `ControllerHSM` actions for the runner wrapper -- this in itself is what allows
/// for portability and testability of the HSM
///
/// We use `Option<bool>` as it marks three states:
/// 1. Some(true): do this
/// 2. Some(false): don't do this
/// 3. None: ignore this
#[derive(Copy, Clone)]
pub struct ControllerActions {
    /// Enable the gate drives
    pub drive_en: Option<bool>,
    /// Start the pre-charge circuit when active and ignore it when inactive
    pub pre_charge_inst: Option<PreChargeEvent>,
    /// Fault in the event commands givin
    pub event_fault: Option<bool>,
}

// ****************************************************************************************************************************************************
// # PUBLIC FUNCTIONS
// ****************************************************************************************************************************************************
//
impl ControllerHSM {
    ///Initialization function
    pub fn init() -> Self {
        Self {
            state: ControllerState::StartUp,
        }
    }
    /// state getter
    pub fn get_state(&self) -> ControllerState {
        self.state
    }
    /// `dispatch` gets called by the runner
    pub fn dispatch(&mut self, event: ControllerEvent) -> ControllerActions {
        let mut actions = ControllerActions::default();

        match (self.state, event) {
            //SAFETY: Check the faulted state first and immediately return
            (_, ControllerEvent::Fault(cont_fault)) => {
                self.transition_to(ControllerState::Fault(cont_fault), &mut actions);
                return actions;
            }
            (ControllerState::StartUp, ControllerEvent::StartPreCharge) => {
                self.transition_to(ControllerState::PreCharge, &mut actions);
                actions.pre_charge_inst = Some(PreChargeEvent::StartPreCharge)
            }
            (ControllerState::PreCharge, ControllerEvent::PreCharge(pcs)) => match pcs {
                //Currently not doing anything extra with the precharge fault type
                PreChargeState::Faulted(_pcs_fault) => {
                    self.transition_to(
                        ControllerState::Fault(ControllerFault::PreCharge),
                        &mut actions,
                    );
                }
                PreChargeState::FetOpenConverged => {
                    self.transition_to(ControllerState::MotorTransient, &mut actions);
                    //context dependent action
                    actions.pre_charge_inst = Some(PreChargeEvent::FinishPreCharge);
                }
                _ => actions.pre_charge_inst = Some(PreChargeEvent::CheckPreCharge),
            },

            //TODO -- dont allow for _ => () in final release here
            _ => (),
        }

        actions
    }

    /// Handles the actual transition and actions needed to take by the runner when transitioning states.
    /// - Skips repeat states
    /// - checks for faults first
    fn transition_to(&mut self, new_state: ControllerState, actions: &mut ControllerActions) {
        //skip repeat states
        if self.state == new_state {
            return;
        }

        match new_state {
            ControllerState::Fault(fault) => {
                actions.drive_en = Some(false);
                self.state = ControllerState::Fault(fault);
            }
            ControllerState::PreCharge => {
                actions.drive_en = Some(false);
                self.state = ControllerState::PreCharge;
            }
            ControllerState::MotorTransient => {
                actions.drive_en = Some(true);
                self.state = ControllerState::MotorTransient;
            }
            ControllerState::MotorSteadyState => {
                actions.drive_en = Some(true);
                self.state = ControllerState::MotorSteadyState;
            }
            ControllerState::StartUp => {
                actions.event_fault = Some(true);
            }
        }
    }
}

impl Default for ControllerActions {
    /// default to disable the drives and doing nothing
    fn default() -> Self {
        Self {
            drive_en: None,
            pre_charge_inst: None,
            event_fault: None,
        }
    }
}
