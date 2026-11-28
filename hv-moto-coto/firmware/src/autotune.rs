use core::ptr;

use bytemuck::{Pod, Zeroable};
use core_logic::lambda_tune::find_pi;
use defmt::info;
use embassy_rp::{
    flash::{Async, Flash},
    gpio::Input,
    peripherals::{FLASH, PIN_7},
    Peri,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, watch::Receiver};
use embassy_time::{Duration, Instant, Timer};

use crate::{
    roll_current::RollingCurrent, speed_sense::double_tap, AUTOTUNE_OVERRIDE, CONFIG_START,
    FLASH_MUT_SIZE, FLOOR_TBL_CNT, I_WATCH, MOT_LOOP_EN, PI_TBL_CNT, PWM_WATCH, RPM_RAW_WATCH,
};

//as described in lib.rs, basically this is here to generate a lookup table and optimize the pid parameters

// pub async fn run_thy_tune<'a>(
//     flash_mut: &Mutex<CriticalSectionRawMutex, Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>>,
//     rpm_raw_watch: &mut Receiver<'a, CriticalSectionRawMutex, u16, 100>,
//     i_watch: &mut Receiver<'a, CriticalSectionRawMutex, f32, 5>,
// ) -> Self {
//     //Tell the motor req signals to ignore mesa inputs
//     let tune_sender = AUTOTUNE_OVERRIDE.sender();
//     tune_sender.send(true);

//     //Start with the current parameters TODO manage to unwrap TODO
//     let mut the_tune = PidConfig::load(flash_mut).await.unwrap();

//     //Generate the lookup tables by slowly incrementing pwm
//     the_tune.gen_floor_tbl(rpm_raw_watch).await;

//     //Generate PID lookup tbl
//     the_tune.gen_pid_tbl(rpm_raw_watch, i_watch).await;

//     //Save the tune TODO manage the unwrap TODO
//     the_tune.save(flash_mut).await.unwrap();
//     tune_sender.send(false);
//     the_tune
// }

async fn gen_floor_tbl<'a>(rpm_filt_watch: &mut Receiver<'a, CriticalSectionRawMutex, u16, 100>) {
    //disable pid controlled motor loop
    MOT_LOOP_EN.signal(false);
    Timer::after_secs(1).await; // give the motor loop time to fully shut down

    //pull the current config

    //rip through divisions of FLOOR_TBL_CNT pwm signals
    for (i, pwm) in (0..FLOOR_TBL_CNT)
        .map(|i| (1000 as f64 * i as f64 / (FLOOR_TBL_CNT as f64 - 1.0)) as u16)
        .enumerate()
    {
        PWM_WATCH.sender().send(pwm);
        Timer::after(Duration::from_millis(50)).await; //short pause to allow controller to react

        self.floor_table_rpm[i] = double_tap(rpm_filt_watch).await;
        self.floor_table_pwm[i] = pwm;
    }
    MOT_LOOP_EN.signal(true);
}

// async fn gen_pid_tbl<'a>(
//     &mut self,
//     rpm_raw_watch: &mut Receiver<'a, CriticalSectionRawMutex, u16, 100>,
//     i_watch: &mut Receiver<'a, CriticalSectionRawMutex, f32, 5>,
// ) {
//     //disable pid controlled motor loop
//     MOT_LOOP_EN.signal(false);
//     Timer::after_secs(1).await; // give the motor loop time to fully shut down

//     //Save the times, pwms and rpms into arrays to feed to a core logic fn that
//     // will calculate the P & I terms
//     let mut times: [f32; 2] = [0.0, 0.0]; //times surrounding the 0.6321K time constant

//     //CURRENT -- use current to detect 1 time constant
//     let mut i_range: [f32; 2] = [0.0, 0.0]; //resulting steady state current
//     let mut rolling_current: RollingCurrent<ROLL_BUF_LNG> = RollingCurrent::fill(i_watch).await;

//     //Save pwm amount for lambda tuning
//     let mut pwm_range: [u16; 2] = [0, 0]; //the setpoint start finish
//     let mut rpm_range: [u64; 2] = [0, 0]; //resulting steady state rpms

//     //start pwm at zero and give the motor sufficient time to settle down
//     PWM_WATCH.sender().send(0);

//     //rip through divisions of PI_TBL_CNT pwm signals
//     for (i, pwm) in (0..PI_TBL_CNT)
//         .map(|i| (1000 as f64 * i as f64 / (PI_TBL_CNT as f64 - 1.0)) as u16)
//         .enumerate()
//     {
//         rolling_current.wait_ms(1000, i_watch).await;
//         rolling_current.wait_till_steady(50.0, i_watch).await;
//         //Set the pwm range
//         pwm_range.rotate_left(1);
//         pwm_range[1] = pwm;

//         //move over current to make room for the finish (the last one's finish is the new ones start)
//         i_range.rotate_left(1);

//         //find the other end of the current range
//         PWM_WATCH.sender().send(pwm_range[1]);
//         rolling_current.wait_ms(1000, i_watch).await;
//         rolling_current.wait_till_steady(0.05, i_watch).await;
//         i_range[1] = rolling_current.mean();

//         //set the rpm range for lookup table
//         rpm_range.rotate_left(1);
//         rpm_range[1] = rpm_raw_watch.changed().await as u64;

//         //Go back to the starting line
//         PWM_WATCH.sender().send(pwm_range[0]);
//         rolling_current.wait_ms(3000, i_watch).await;
//         info!("C");

//         //Set the current goal for 1 time constant
//         let i_goal = (0.6321 * (i_range[1] - i_range[0])) + i_range[0];

//         //Tell mcu to pwm to the finish line and start the timer
//         let timer = Instant::now();
//         PWM_WATCH.sender().send(pwm);
//         loop {
//             rolling_current.update(i_watch).await;
//             times.rotate_left(1); //move old time to first slot

//             //Once rpm updates update the right slot with the new values
//             times[1] = timer.elapsed().as_micros() as f32;

//             // info!("new currents {:?}", rolling_current.last_two());
//             // info!("new times {}", times);
//             // info!(
//             //     "goal: {} current crossed: {}, i_range:{}",
//             //     i_goal,
//             //     rolling_current.crossed(i_goal),
//             //     i_range
//             // );
//             //Once in the right rpm range surrounding 1 time const
//             if rolling_current.crossed(i_goal) && rolling_current.slope() <= 0.0 {
//                 // calculate k = dRPM/dPWM
//                 let k =
//                     (i_range[1] - i_range[0]) / ((pwm_range[1] - pwm_range[0]) as f32 / 1000f32);

//                 info!("k = {}, i_range: {}, pwm_range: {}", k, i_range, pwm_range);
//                 //determine P and I components
//                 let (kp, ki) = find_pi(15.0, k, times, rolling_current.last_two(), i_goal);

//                 //Terminal info ------------------
//                 // info!(
//                 //     "rpm_range: {:?}\npwm_range: {:?}\nk = {}\ncurrents = {:?}\ntimes = {:?}",
//                 //     rpm_range,
//                 //     pwm_range,
//                 //     k,
//                 //     rolling_current.last_two(),
//                 //     times
//                 // );
//                 info!(
//                     "For {} -> {}:\nkp = {} \nki = {}",
//                     rpm_range[0], rpm_range[1], kp, ki
//                 );
//                 //Terminal info ------------------

//                 //save the info into self
//                 self.pi_table_rpm[i] = rpm_range[1] as f32;
//                 self.pi_table_p[i] = kp;
//                 self.pi_table_i[i] = ki;

//                 //reset the rpms and times for the next rpm range
//                 times = [0.0; 2];
//                 break;
//             }
//         }
//     }

//     //first and second kp ki should match
//     self.pi_table_rpm[0] = 0.0;
//     self.pi_table_p[0] = self.pi_table_p[1];
//     self.pi_table_i[0] = self.pi_table_i[1];
//     MOT_LOOP_EN.signal(true);
// }

//task reacting to whether the button for enabling autotune is depressed or not
//use debounce to avoid noise on trigger
const DEBOUNCE_THRESHOLD_US: u64 = 2000;
#[embassy_executor::task]
pub async fn atune_btn_run(
    autotune_button_p: Peri<'static, PIN_7>,
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) {
    let mut atune_btn = Input::new(autotune_button_p, embassy_rp::gpio::Pull::Down);
    let mut rpm_raw_watch = RPM_RAW_WATCH.receiver().unwrap(); //Direct feed from the hall sensor
    let mut i_watch = I_WATCH.receiver().unwrap(); //Direct feed from the hall sensor

    //watch for a button press and then fire off the autotune fn
    loop {
        atune_btn.wait_for_rising_edge().await;
        Timer::after_micros(DEBOUNCE_THRESHOLD_US).await;
        PidConfig::run_thy_tune(flash_mut, &mut rpm_raw_watch, &mut i_watch).await;
    }
}
