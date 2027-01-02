//! This module mainly provides helper safety checks to determine whether things are in or out of range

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

/// Simple inline function for checking that the high voltage voltage is in spec during
/// `NormalOp`
#[inline]
pub fn oor_high_volt(high_volt: f32) -> bool {
    if high_volt > HV_UNDER_VOLT || high_volt < HV_OVER_VOLT {
        true
    } else {
        false
    }
}

/// Simple inline function for checking that the motor current reading is in spec during
/// `NormalOp`
#[inline]
pub fn oor_current(i_read: f32) -> bool {
    if i_read > OVER_I {
        true
    } else {
        false
    }
}
