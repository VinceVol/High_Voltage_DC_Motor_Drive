//Use this file to control the speed of the motor

use embassy_rp::{
    interrupt::InterruptExt,
    peripherals::{PIN_14, PIN_15, PIN_2, PIN_3, PWM_SLICE1, PWM_SLICE7},
    pwm::{Config, Pwm},
    Peri,
};

use crate::{
    pwm_conductor::{pwm_hard_init, FullBridge},
    DIR_WATCH, PWM_FREQ, PWM_WATCH,
};

const PWM_DELAY_US: f32 = 1000000f32 / PWM_FREQ as f32;

//Not sure if I should really do anything more than this for the dir_pin
#[embassy_executor::task]
pub async fn run_pwm(
    pwm_p_a: Peri<'static, PIN_2>,  //High Side Slice 1A
    dir_p_b: Peri<'static, PIN_3>,  //Low Side Slice 1B
    pwm_p_b: Peri<'static, PIN_14>, //High Side Slice 7A
    dir_p_a: Peri<'static, PIN_15>, //Low Side Slice 7B
    pwm_slice_1: Peri<'static, PWM_SLICE1>,
    pwm_slice_7: Peri<'static, PWM_SLICE7>,
) {
    //watch direction and pwm
    let mut dir_watch = DIR_WATCH.receiver().unwrap();
    let mut pwm_watch = PWM_WATCH.receiver().unwrap();

    let (_left, _right) =
        pwm_hard_init(pwm_p_a, dir_p_b, pwm_p_b, dir_p_a, pwm_slice_1, pwm_slice_7);

    //Make sure we have direction instruction to start
    let mut dir = dir_watch.get().await;
    let mut pwm = 0f32;

    let mut h_bridge = FullBridge::default();
    loop {
        //only do something if a new pwm instruction is givin
        let new_pwm = pwm_watch.changed().await;
        if new_pwm != pwm {
            h_bridge.set_duty(new_pwm);
            pwm = new_pwm;
        } else {
            continue;
        }

        //check to make sure the direction hasn't changed but don't wait on it
        match dir_watch.try_changed() {
            Some(new_dir) => (), // h_bridge.set_direction(new_dir),
            None => (),
        }
    }
}
