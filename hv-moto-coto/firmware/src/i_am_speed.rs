use core::cell::RefCell;

use embassy_rp::gpio::Output;
//Where we want to keep all the super fast stuff
use embassy_sync::blocking_mutex::{raw::CriticalSectionRawMutex, Mutex};
use rp_pac::interrupt;

use crate::{
    dbg_pin::debug_high,
    i_am_speed::{
        adc_reader::{adc_read, adc_to_hv, adc_to_i},
        pwm_drive::Direction,
        safety_checks::{check_current, check_high_volt, check_precharge, ControllerState},
    },
    I_WATCH, V_WATCH,
};

mod adc_reader;
mod pwm_drive;
mod safety_checks;

//Mutex that directly controls the output of GPIO that turns on and off the precharge fet
pub static PRE_CHG_FET: Mutex<CriticalSectionRawMutex, RefCell<Option<Output<'static>>>> =
    Mutex::new(RefCell::new(None));

//Mutex that directly controls the output of GPIO that enables the gate drives
pub static DR_EN: Mutex<CriticalSectionRawMutex, RefCell<Option<Output<'static>>>> =
    Mutex::new(RefCell::new(None));

//Mutex that directly controls the pwm setpoints
pub static DIR_COMMAND: Mutex<CriticalSectionRawMutex, RefCell<Direction>> =
    Mutex::new(RefCell::new(Direction::Forward));

//This interrupt is the main driver for this super fast stuff, basically interrupt tells different blocking
// functions what to do at a P0 (highest priority) so they run in front of any of the executor stuff

//The PWM_IRQ_WRAP_0 interrupt is setup in the pwm_low_level.rs/pwm_hard_init which is called inside
// the pwm_top_level.rs/pwm_init_and_listen fn which is called in main under the high priority executor
#[interrupt]
fn PWM_IRQ_WRAP_0() {
    debug_high(8); //Monitor on scope time to read adc to time to react in the pid loop

    //Read high priority adcs
    // Current Sense
    let adc_i_cnt = adc_read(adc_reader::AdcCh::ISense);
    let raw_current = adc_to_i(adc_i_cnt);

    //voltage sense
    let adc_v_cnt = adc_read(adc_reader::AdcCh::VSense);
    let raw_hv = adc_to_hv(adc_v_cnt);

    //Safety Checks
    match ControllerState::read(|cell| cell.clone()) {
        ControllerState::PreCharge => {
            check_precharge(raw_hv);
        }
        ControllerState::NormalOp(_) => {
            check_high_volt(raw_hv);
            check_current(raw_current);
        }
        _ => (),
    }

    //update raw data for display
    I_WATCH.sender().send(raw_current);
    V_WATCH.sender().send(raw_hv);

    //Reset the interrupt -- r in int'r'
    rp_pac::PWM.intr().write(|w| w.set_ch1(true));
}
