//! hiearchal state machine of `PreChargeState`
//!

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

/// Events being fed to the HSM -- effectively inputs to to the `.dispatch` method
#[derive(Copy, Clone)]
pub enum PreChargeEvent {
    /// Explicit operator/system request to enter pre-charge.
    StartPreCharge,
    /// Check the pre charge state and update accordingly
    CheckPreCharge,
    ///Finish pre charge by bypassing the precharge resistor
    FinishPreCharge,
}

/// This action feeds the runner wrapper what to do with the peripherals
pub struct PreChargeActions {
    /// controls the gpio that en or disables the fet
    pub bypass_resistor: bool,
}

/// Hiearchal state machine owning the `PreChargeState`
pub struct PreChargeHSM {
    /// The current state of the hsm
    state: PreChargeState,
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
//
impl PreChargeHSM {
    ///Initialization function
    pub fn init() -> Self {
        Self {
            state: PreChargeState::FetOpenCharging,
            rppl_cnt_in_clr: 0u16,
            rppl_min: 0u16,
            rppl_max: 200u16,
        }
    }
    /// state getter
    pub fn get_state(&self) -> PreChargeState {
        self.state
    }
    /// `dispatch` gets called by the runner
    pub fn dispatch(
        &mut self,
        event: PreChargeEvent,
        time_elapsed_ms: u64,
        bus_hv: f32,
    ) -> PreChargeActions {
        let mut actions = PreChargeActions::default();

        match (self.state, event) {
            // latch the faulted state
            (PreChargeState::Faulted(_), _) => return actions,
            (PreChargeState::FetOpenCharging, PreChargeEvent::StartPreCharge) => {}
            (PreChargeState::FetOpenCharging, PreChargeEvent::CheckPreCharge) => {
                if time_elapsed_ms > THRESH_TIME_TO_PANIC_MS {
                    self.transition_to(
                        PreChargeState::Faulted(PreChargeFault::Timeout),
                        &mut actions,
                    );
                    //SAFETY: Return immediately so the fault can bubble up
                    return actions;
                } else if bus_hv > THRESH_VOLT_CHG {
                    self.transition_to(PreChargeState::FetOpenNotConverged, &mut actions);
                }
            }
            (PreChargeState::FetOpenNotConverged, PreChargeEvent::CheckPreCharge) => {
                if time_elapsed_ms > RIPPLE_TIME_TO_PANIC_MS {
                    self.transition_to(
                        PreChargeState::Faulted(PreChargeFault::Ripple),
                        &mut actions,
                    );
                    //SAFETY: Return immediately so the fault can bubble up
                    return actions;
                } else if self.converged(bus_hv as u16) {
                    self.transition_to(PreChargeState::FetOpenConverged, &mut actions);
                }
            }
            (PreChargeState::FetOpenConverged, PreChargeEvent::FinishPreCharge) => {
                self.transition_to(PreChargeState::FetClosed, &mut actions);
            }
            _ => self.transition_to(
                PreChargeState::Faulted(PreChargeFault::ImproperTrigger),
                &mut actions,
            ),
        }

        actions
    }
}

// ****************************************************************************************************************************************************
// # PRIVATE FUNCTIONS
// ****************************************************************************************************************************************************
//
impl PreChargeHSM {
    /// Handles the actual transition and actions needed to take by the runner when transitioning states.
    /// - Skips repeat states
    /// - checks for faults first
    fn transition_to(&mut self, new_state: PreChargeState, actions: &mut PreChargeActions) {
        //skip repeat states
        if self.state == new_state {
            return;
        }

        match new_state {
            PreChargeState::Faulted(_) => {
                actions.bypass_resistor = false;
                self.state = new_state;
            }
            PreChargeState::FetClosed => {
                actions.bypass_resistor = true;
                self.state = new_state;
            }
            _ => self.state = new_state,
        }
    }

    /// Helper fn that:
    /// 1. Takes the new voltage and checks wether its a new `.ripple_min` or `.ripple_max`
    /// 2. If within the bounds then add to `ripple_cnt_in_clr` else update min or max and rst the count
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
impl Default for PreChargeActions {
    /// default to disable the drives and doing nothing
    fn default() -> Self {
        Self {
            bypass_resistor: false,
        }
    }
}
