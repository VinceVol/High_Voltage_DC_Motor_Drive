//inline adc fns to read adc pins and do unit conversions

pub enum AdcCh {
    ISense,    //Channel 0
    MesaSense, //Channel 1
    VSense,    //Channel 2
}

#[inline]
pub fn adc_read(c_to_r: AdcCh) -> u16 {
    let channel = match c_to_r {
        AdcCh::ISense => 0,
        AdcCh::MesaSense => 1,
        AdcCh::Vsense => 2,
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

const ADC_TO_MV: f32 = 1000f32 * 3.3f32 / 4095f32; //4095 discrete steps in the adc read on the pico for a max of 3.3v
const I_CORR_NUM: f32 = 100.0 * 3.3 / 5.0; //Correction factor for the current sense 100mv/A

#[inline]
//mA
pub fn adc_to_i(adc_cnt: u16) -> f32 {
    // 3300mV/2 comes from TMCS chip reading 0Amps on center we use I_CORR_OFF as we
    // (mv-3300mV/2)*(A/mv)*(1000 mA/A) = mA
    // ADJUST BELOW BASEd ON CUR SENSE -- Board V1 is centered at 1.65*4.3/5
    // with a sensitivity of 3.3/5*100 mv/A (Resistor divider)
    ((ADC_TO_MV * (adc_cnt as f32) - (1650f32 * 3.3 / 5.0)) / I_CORR_NUM) * 1000f32
}

//This was measured when the mcu regulated voltage was = 3.3061v
const HV_SCALE: f32 = 0.165207334;
const HV_OFFSET: f32 = 294.0213835 + 2.0; //Adding 2.0 for adc drift
pub fn adc_to_hv(adc_cnt: u16) -> f32 {
    HV_SCALE * (adc_cnt as f32) - HV_OFFSET
}
