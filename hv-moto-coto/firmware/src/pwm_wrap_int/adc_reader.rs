//! inline adc fns to read adc pins and do unit conversions
//! This module will reference the following pieces of hardware:
//! - **Current Sense Chip:** [TMCS1126B42QDVGRQ1](https://www.digikey.com/short/05jzv7pv)
//! - **Voltage Sense Chip:** [AMC1311BDWVR](https://www.digikey.com/short/vf5pm82d)
//! - **VSense Iso PS:** [DHP1-5-S3-M](https://www.digikey.com/short/2575znj9)
//!
//!
/// ****************************************************************************************************************************************************
/// # TYPE DEFINITIONS
/// ****************************************************************************************************************************************************
/// This enum contains the different adc read hw options
pub enum AdcCh {
    /// Channel 0 | Current sense through [TMCS1126B42QDVGRQ1](https://www.digikey.com/short/05jzv7pv)
    Current,

    /// Channel 1 | Mesa board input for speed set point -- screw terminal -> voltage divider -> adc pin
    MesaVoltage,

    /// Channel 2 | High Voltage sense through [AMC1311BDWVR](https://www.digikey.com/short/vf5pm82d)
    HighVoltage,
}
/// ****************************************************************************************************************************************************
/// # LOCAL CONSTANTS
/// ****************************************************************************************************************************************************
/// ## ADC Generic
/// Mutliplying this by a ADC reading returns the ADC reading in mv -- based on the 4095 discrete steps in the RP2350 adc pins
const ADC_TO_MV: f32 = 1000f32 * 3.3f32 / 4095f32;

/// ## Current Sense Ch0
///Correction factor for the [TMCS1126B42QDVGRQ1](https://www.digikey.com/short/05jzv7pv). The 3.3/5.0 comes from a chip choice mistake where the 0amp read is
/// center aligned on 1.65V with a sensitivity of 100mv/A means you can only read 15A with a 3.3v supply. For this reason the TMCS output is passed through
/// a 3.3/5.0 voltage divider yielding the I_CORR_NUM below
const I_CORR_NUM: f32 = 100.0 * 3.3 / 5.0;

/// ## High Voltage Sense Ch2
/// This offset was calculated next to HV_SCALE using a linear power supply from 0->28v as a reference.
/// The high voltage sense is based on the [AMC1311BDWVR](https://www.digikey.com/short/vf5pm82d) which is supplied a cruddy isolated 3.3v via the
/// [DHP1-5-S3-M](https://www.digikey.com/short/2575znj9). On the bench the actual reference voltage read was 3.3061v.
const HV_SCALE: f32 = 0.16520733;

/// The +2.0 is accounting from adc_drift at the time
const HV_OFFSET: f32 = 294.0214 + 2.0;

/// ****************************************************************************************************************************************************
/// # PUBLIC FUNCTIONS
/// ****************************************************************************************************************************************************
/// This function represents the register write methods of reading the adc pins, where we call a *ADC.cs()*
/// (control and stats register) and we write *.en()* | *.set_ainsel(ch)* | *.set_start_once()* to read the adc
/// followed by a bit of waiting and a return.
///
/// This is described in more detail in the rp2350 documentation:
/// [12.4.3.1. One-shot sample](https://pip-assets.raspberrypi.com/categories/1214-rp2350/documents/RP-008373-DS-3-rp2350-datasheet.pdf#page=968)
#[inline]
pub fn adc_read(c_to_r: AdcCh) -> u16 {
    let channel = match c_to_r {
        AdcCh::Current => 0,
        AdcCh::MesaVoltage => 1,
        AdcCh::HighVoltage => 2,
    };
    rp_pac::ADC.cs().modify(|w| {
        w.set_en(true); // Select channel 0 for pin 26
        w.set_ainsel(channel);
        w.set_start_once(true); // Trigger a single conversion
    });

    // Poll until conversion is complete (takes ~2us)
    while !rp_pac::ADC.cs().read().ready() {
        // Spin-wait briefly for hardware flag
    }

    // Read the 12-bit result register
    rp_pac::ADC.result().read().result()
}

/// Using some of the constants above we can convert the **adc_cnt into mA**
/// 3300mV/2 comes from TMCS chip reading 0Amps on center we use I_CORR_OFF as we
/// (mv-3300mV/2)x(A/mv)x(1000 mA/A) = mA
/// ADJUST BELOW BASED ON CUR SENSE -- Board V1 is centered at 1.65x4.3/5
/// with a sensitivity of 3.3/5x100 mv/A (Resistor divider)
#[inline]
pub fn adc_to_i(adc_cnt: u16) -> f32 {
    ((ADC_TO_MV * (adc_cnt as f32) - (1650f32 * 3.3 / 5.0)) / I_CORR_NUM) * 1000f32
}

/// Again using local constants we can convert the **adc_cnt into volts** specifically for CH2 hence the **hv** in adc_to_**hv**
#[inline]
pub fn adc_to_hv(adc_cnt: u16) -> f32 {
    HV_SCALE * (adc_cnt as f32) - HV_OFFSET
}
