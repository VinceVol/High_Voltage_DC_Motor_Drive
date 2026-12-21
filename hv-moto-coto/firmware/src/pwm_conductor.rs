//init functions and drivers for creating a center aligned adc read with dead time
// on pwm channels

use core::task::RawWaker;

use defmt::{println, Format};
use embassy_rp::{
    interrupt::InterruptExt,
    peripherals::{PIN_14, PIN_15, PIN_2, PIN_3, PWM_SLICE1, PWM_SLICE7},
    pwm::{Config, Pwm},
    Peri,
};
use rp_pac::interrupt;

use crate::{
    I_CORR_NUM, I_INTR, I_WATCH, PWM_DEAD_TIME_NS, PWM_FREQ, PWM_RANGE, V_CORR_NUM, V_CORR_OFF,
    V_WATCH,
};

const CLK_FREQ: f32 = 150e6f32;
const CYCLE_CNT: f32 = CLK_FREQ / (PWM_FREQ as f32);
const DEAD_CYCLE_CNT: f32 = PWM_DEAD_TIME_NS * CYCLE_CNT / (1e9f32 / (PWM_FREQ as f32));
pub static MIN_PWM_PCT: f32 = (2.5 / 100.0) * PWM_RANGE;
const LEFT_LEG_CH: usize = 1;
const RIGHT_LEG_CH: usize = 7;

#[derive(Clone, Copy, PartialEq, Eq, Format)]
pub enum Direction {
    Forward,
    Reverse,
}

pub struct FullBridge {
    direction: Direction,
}

impl Default for FullBridge {
    fn default() -> Self {
        Self {
            direction: Direction::Forward,
        }
    }
}
impl FullBridge {
    pub fn set_duty(&mut self, pwm_pct: f32) {
        //the A side of the channel is set to the inverse in the pwm_hard_init fn so
        // we need to take the pwm_range - pwm_pct for the high side
        // println!("Entering the set duty loop! with {}", pwm_pct);

        let pwm_pct = pwm_pct.clamp(MIN_PWM_PCT, PWM_RANGE);

        let a_cycle_set = 0.5 * CYCLE_CNT * (pwm_pct / 100f32);
        let b_cycle_set = a_cycle_set + DEAD_CYCLE_CNT;
        //Configure the pwm compare levels and duty cycle

        // println!("A_cycle = {}\nB_cycle = {}", a_cycle_set, b_cycle_set);

        match self.direction {
            Direction::Forward => {
                rp_pac::PWM.ch(RIGHT_LEG_CH).cc().write(|w| {
                    w.set_a(0u16);
                    w.set_b(0u16);
                });
                rp_pac::PWM.ch(LEFT_LEG_CH).cc().write(|w| {
                    w.set_a(a_cycle_set as u16);
                    w.set_b(b_cycle_set as u16);
                });
            }
            Direction::Reverse => {
                rp_pac::PWM.ch(LEFT_LEG_CH).cc().write(|w| {
                    w.set_a(0u16);
                    w.set_b(0u16);
                });
                rp_pac::PWM.ch(RIGHT_LEG_CH).cc().write(|w| {
                    w.set_a(a_cycle_set as u16);
                    w.set_b(b_cycle_set as u16);
                });
            }
        }
    }

    pub fn set_direction(&mut self, new_dir: Direction) {
        self.direction = new_dir;
    }

    pub fn dis_all(&mut self) {
        rp_pac::PWM.ch(LEFT_LEG_CH).cc().write(|w| {
            w.set_a(0u16);
            w.set_b(0u16);
        });
        rp_pac::PWM.ch(RIGHT_LEG_CH).cc().write(|w| {
            w.set_a(0u16);
            w.set_b(0u16);
        });
    }
}

pub fn pwm_hard_init(
    pwm_p_a: Peri<'static, PIN_2>,  //High Side Slice 1A
    dir_p_b: Peri<'static, PIN_3>,  //Low Side Slice 1B
    pwm_p_b: Peri<'static, PIN_14>, //High Side Slice 7A
    dir_p_a: Peri<'static, PIN_15>, //Low Side Slice 7B
    pwm_slice_1: Peri<'static, PWM_SLICE1>,
    pwm_slice_7: Peri<'static, PWM_SLICE7>,
) -> (Pwm<'static>, Pwm<'static>) {
    //INTERRUPT SETUP --------
    //Unmask the PWM wrap and timer interrupt in the NVIC
    unsafe {
        cortex_m::peripheral::NVIC::unmask(rp_pac::Interrupt::PWM_IRQ_WRAP_0);
    }

    //set the pwm wrap and the center aligned adc timer interrupt to the highest priority
    rp_pac::interrupt::PWM_IRQ_WRAP_0.set_priority(embassy_rp::interrupt::Priority::P0);

    //Enable the interrupts -- e in int'e'
    rp_pac::PWM.irq0_inte().modify(|w| {
        w.set_ch1(true);
    });
    //INTERRUPT SETUP --------

    // Invert b to help prevent heat buildup through motor inductance induced current pushing through lower
    // leg fet. The gate drivers have built in dead time to help us out
    // Left Leg
    let mut config = Config::default();
    config.top = (CLK_FREQ / (2f32 * PWM_FREQ as f32)) as u16;
    config.compare_a = 0;
    config.phase_correct = true;
    config.compare_b = 0;
    config.invert_b = true;

    let left_leg = Pwm::new_output_ab(pwm_slice_1, pwm_p_a, dir_p_b, config.clone());
    let right_leg = Pwm::new_output_ab(pwm_slice_7, pwm_p_b, dir_p_a, config);

    //ALIGN PWM SLICES-------------------------------------------------------
    // slices 1 and 7 are disabled while resetting counters
    rp_pac::PWM.en().modify(|w| {
        w.set_ch1(false);
        w.set_ch7(false);
    });

    // Zero each slice's counter register (CTR) -- need to zero em out because the embassy pwm outputs start the
    // pwm and rp::pac::PWM.en() on it's own wont reset the counter
    for slice in [1usize, 7] {
        rp_pac::PWM.ch(slice).ctr().write(|w| w.set_ctr(0));
    }

    // secret sauce -- the pico can enable slices all at the same time with this call
    rp_pac::PWM.en().write(|w| {
        w.set_ch7(true);
        w.set_ch1(true);
    });
    //ALIGN PWM SLICES-------------------------------------------------------

    //Important!! Return these so they dont get dropped
    (left_leg, right_leg)
}

const ADC_TO_MV: f32 = 1000f32 * 3.3f32 / 4095f32; //4095 discrete steps in the adc read on the pico for a max of 3.3v

//This was measured when the mcu regulated voltage was = 3.3061v
const HV_SCALE: f32 = 0.165207334;
const HV_OFFSET: f32 = 294.0213835 + 2.0; //Adding 2.0 for adc drift
#[interrupt]
fn PWM_IRQ_WRAP_0() {
    // Select ADC input channel for PIN_26 (which is ADC channel 0)
    debug_high(8);
    //CURRENT SENSE -------------------------------------
    rp_pac::ADC.cs().modify(|w| {
        w.set_en(true); // Select channel 0 for pin 26
        w.set_ainsel(0);
        w.set_start_once(true); // Trigger a single conversion
    });

    // Poll until conversion is complete (takes ~2us, safe inside an ISR)
    while !rp_pac::ADC.cs().read().ready() {
        // Spin-wait briefly for hardware flag
    }

    // Read the 12-bit result register
    let adc_i_v = rp_pac::ADC.result().read().result();
    //sending the converted 4095 max to voltage max
    // grab raw data
    // 3300mV/2 comes from TMCS chip reading 0Amps on center we use I_CORR_OFF as we
    // (mv-3300mV/2)*(A/mv)*(1000 mA/A) = mA
    // ADJUST BELOW BASEd ON CUR SENSE -- Board V1 is centered at 1.65*4.3/5
    // with a sensitivity of 3.3/5*100 mv/A (Resistor divider)
    let raw_current =
        ((ADC_TO_MV * (adc_i_v as f32) - (1650f32 * 3.3 / 5.0)) / I_CORR_NUM) * 1000f32; //mA
    I_WATCH.sender().send(raw_current);
    // println!("{}", &raw_current);
    //CURRENT SENSE -------------------------------------

    //VOLTAGE SENSE -------------------------------------
    rp_pac::ADC.cs().modify(|w| {
        w.set_en(true); // Select channel 0 for pin 26
        w.set_ainsel(2);
        w.set_start_once(true); // Trigger a single conversion
    });

    while !rp_pac::ADC.cs().read().ready() {}

    // Read the 12-bit result register
    let adc_hv_v = rp_pac::ADC.result().read().result();
    let raw_voltage = HV_SCALE * (adc_hv_v as f32) - HV_OFFSET;
    V_WATCH.sender().send(raw_voltage);
    //VOLTAGE SENSE -------------------------------------

    //Reset the interrupt -- r in int'r'
    rp_pac::PWM.intr().write(|w| w.set_ch1(true));
}

// --- 1. SET DEBUG PIN HIGH (GPIO 8) ---
// debug_high(8);
// --- 3. SET DEBUG PIN LOW (GPIO 8) ---
// debug_low(8);
// Define the SIO register base addresses as constants
const SIO_BASE: usize = 0xD000_0000;
const GPIO_OUT_SET: usize = SIO_BASE + 0x018;
const GPIO_OUT_CLR: usize = SIO_BASE + 0x020;

#[inline(always)]
pub fn debug_high(pin: u32) {
    unsafe {
        // Writing a 1 to a bit in GPIO_OUT_SET forces that pin high instantly
        core::ptr::write_volatile(GPIO_OUT_SET as *mut u32, 1 << pin);
    }
}

#[inline(always)]
pub fn debug_low(pin: u32) {
    unsafe {
        // Writing a 1 to a bit in GPIO_OUT_CLR forces that pin low instantly
        core::ptr::write_volatile(GPIO_OUT_CLR as *mut u32, 1 << pin);
    }
}
