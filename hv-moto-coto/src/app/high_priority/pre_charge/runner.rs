//! pre_charge hsm wrapper with access to actual peripherals

use embassy_rp::gpio::Output;
use embassy_time::Instant;

use crate::app::high_priority::pre_charge::hsm::{PreChargeEvent, PreChargeHSM, PreChargeState};
// ****************************************************************************************************************************************************
// # TYPE DEFINITIONS
// ****************************************************************************************************************************************************
//
/// This struct is a wrapper around the `ControllerHSM` that takes ownership of the controlled peripherals
pub struct PreChargeRunner {
    /// Owns the gpio that enables or disables the gate drives
    bypass_fet: Output<'static>,
    /// Owns the actual timer peripheral
    timer: Instant,
    /// Controller state that lives within the struct
    hsm: PreChargeHSM,
}

// ****************************************************************************************************************************************************
// # PUBLIC FUNCTIONS
// ****************************************************************************************************************************************************
//
impl PreChargeRunner {
    /// Initialization function to be called in main to pass ownership of the output from
    /// peripherals to the `PreChargeRunner`
    pub fn init(bypass_fet: Output<'static>) -> Self {
        Self {
            bypass_fet,
            timer: Instant::now(),
            hsm: PreChargeHSM::init(),
        }
    }

    /// Method called in the isr to update the HSM and output the current state of the precharge hsm
    pub fn step(&mut self, event: PreChargeEvent, bus_hv: f32) -> PreChargeState {
        let actions = self
            .hsm
            .dispatch(event, self.timer.elapsed().as_millis(), bus_hv);

        // React to enable drive instructions
        if actions.bypass_resistor {
            self.bypass_fet.set_high();
        } else {
            self.bypass_fet.set_low();
        }

        self.hsm.get_state()
    }
}
