//Thinking this represents the motor struct and task runner overall. ~big brain ish portion of the firware that decides overall what the motor is doing// I think this should include the PID bits but I haven't fully decided on the best way to structure this

use embassy_futures::select;
use embassy_rp::{
    flash::{Async, Flash},
    peripherals::FLASH,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, watch::Receiver};
use embassy_time::{Duration, Ticker, Timer};

use crate::{
    pwm_conductor::{debug_low, Direction},
    saved_param::ControllerConfig,
    DIR_REQ_SIG, DIR_WATCH, FLASH_MUT_SIZE, I_WATCH, MOT_RUN_MODE, NEW_CONT_PARA, PWM_FREQ,
    PWM_RANGE, PWM_WATCH, RPM_BFR_DIR_SWTCH, RPM_RAW_WATCH, RPM_REF_RATE_MS,
};

//Which mode the motor loop is in as well as the set point (f32)
pub enum MotorRunMode {
    Rpm(f32),    //RPM and current loop
    Torque(f32), //current loop only
    Pwm(f32),    //only pwm driven
    Estop,
}

#[embassy_executor::task]
pub async fn run_motor(
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) {
    //Setup PID components
    // direction
    let dir_watch = DIR_WATCH.sender(); //DIR_WATCH talks directly to the pwm task to tell it which dir to drive in
    let mut dir_stpt: Direction = Direction::Forward; // We default to forward
    dir_watch.send(dir_stpt); //

    //current
    let mut i_watch = I_WATCH.receiver().unwrap();
    let mut current = 0.0; //Tracking current measurement pulling from I_WATCH
    let mut target_current_norm = 0.0;
    let mut current_pid_output = 0.0;
    let max_i = ControllerConfig::load_max_i(flash_mut).await;

    //rpm/speed
    let mut rpm_watch = RPM_RAW_WATCH.receiver().unwrap(); //Direct feed from the hall sensor
    let mut rpm = 0; //Tacking speed measurement pulling from RPM_FILT_WATCH
    let mut speed_ticker = Ticker::every(Duration::from_millis(RPM_REF_RATE_MS)); //PID Refresh Rate speed loop
    let max_speed = ControllerConfig::load_max_rpm(flash_mut).await;

    //pwm output
    let mut prev_pwm_out = 0f32; //PID Loop output each cycle

    //TUNING + ADJUSTMENTS
    // the motor loop will run differently based on what mode its in. this keeps track of that
    let mut mot_run_mode = MotorRunMode::Rpm(0f32);

    //Load the parameters into the current/speed pid helper struct
    let mut current_pid = ControllerConfig::load_i_pid(flash_mut).await;
    let mut speed_pid = ControllerConfig::load_rpm_pid(flash_mut).await;

    loop {
        //check for which mode the motor loop should be in
        if let Some(sig) = MOT_RUN_MODE.try_take() {
            match sig {
                MotorRunMode::Estop => {
                    PWM_WATCH.sender().send(0f32);
                    break;
                }
                _ => mot_run_mode = sig,
            }

            //reset the tickers to avoid weird delay buildups from missed ticks
            speed_ticker.reset();
        }

        //check for new pid parameters -- from setup menu, only update with signal to avoid
        // speed bogging down from pulling atomics out of every loop
        if let Some(_) = NEW_CONT_PARA.try_take() {
            current_pid = ControllerConfig::atomic_load_rpm_pid().await;
            speed_pid = ControllerConfig::atomic_load_rpm_pid().await;

            NEW_CONT_PARA.reset();

            //reset the tickers to avoid weird delay buildups from missed ticks
            speed_ticker.reset();
        }

        //Direction change reaction
        if let Some(new_dir_set) = DIR_REQ_SIG.try_take() {
            if new_dir_set == dir_stpt {
                continue;
            }

            change_directions(new_dir_set, &mut rpm_watch).await;

            rpm = 0;
            dir_stpt = new_dir_set;
            Timer::after(Duration::from_millis(1)).await; //short pause to swap direction

            //IMPORTANT -- without resetting the ticker it loops at full speed blocking all other tasks until it gets back to the current ticker
            // without this you get ~1s delay between the low rpm + current draw + direction pin switch and the pwm pin firing
            speed_ticker.reset();
        }

        //React to whichever ticker is up next
        match select::select(speed_ticker.next(), i_watch.changed()).await {
            select::Either::First(_) => {
                //RPM LOOP
                if let Some(new_rpm) = rpm_watch.try_get() {
                    rpm = new_rpm;
                }
                let norm_rpm_stpnt = match mot_run_mode {
                    MotorRunMode::Rpm(rpm_stpt) => rpm_stpt as f32 / max_speed as f32,
                    _ => 0f32,
                };
                let norm_rpm = rpm as f32 / max_speed as f32;

                //update pwm based on rpm and setpnt /normalize at the same time
                target_current_norm = speed_pid
                    .update(
                        norm_rpm_stpnt,
                        norm_rpm,
                        (RPM_REF_RATE_MS as f32) / 10e3f32, //refresh in seconds
                        false,
                    )
                    .clamp(0.0, 1.0);

                // INFO ------------------------------------------------------------------
                // defmt::info!(
                //     "sending pwm {} for rpm req {}, current rpm: {}, direction: {:?}",
                //     prev_pwm_out,
                //     rpm_stpt,
                //     rpm,
                //     dir_stpt
                // );
                // INFO ------------------------------------------------------------------
                // defmt::info!(
                //     "SPEED PID:\nnorm stpnt: {}\nnorm rpm: {}\nTarget norm curr: {}",
                //     norm_rpm_stpnt,
                //     norm_rpm,
                //     target_current_norm
                // );
            }
            select::Either::Second(_) => {
                debug_low(8);
                //CURRENT LOOP
                if let Some(new_current) = i_watch.try_changed() {
                    current = new_current;
                }
                let current_measured_norm = current / (max_i as f32);

                //If in torque mode use that setpoint otherwise use the rpm_pid cascade loop feedback
                target_current_norm = match mot_run_mode {
                    MotorRunMode::Torque(i_stpt) => i_stpt as f32 / max_i as f32,
                    _ => target_current_norm,
                };

                current_pid_output = current_pid.update(
                    target_current_norm,
                    current_measured_norm,
                    1f32 / (PWM_FREQ as f32), //refresh in seconds
                    prev_pwm_out == 0f32 || prev_pwm_out >= 1000f32,
                );
                // defmt::info!(
                //     "CURRENT PID:\nnorm stpnt: {}\nnorm current: {}\noutput: {}",
                //     target_current_norm,
                //     current_measured_norm,
                //     current_pid_output
                // );
            }
        }

        // Hardware PWM output scaling (0-100)
        let pwm_float = current_pid_output * PWM_RANGE;
        prev_pwm_out = pwm_float.clamp(0.0, PWM_RANGE);

        if let MotorRunMode::Rpm(rpm_stpt) = mot_run_mode {
            if rpm_stpt <= 30f32 {
                prev_pwm_out = 0f32;
            }
        }

        //Send that pwm to the pin
        match mot_run_mode {
            MotorRunMode::Pwm(pwm_stpt) => PWM_WATCH.sender().send(pwm_stpt),
            _ => PWM_WATCH.sender().send(prev_pwm_out),
        }
    }
}

async fn change_directions<'a>(
    new_direction: Direction,
    rpm_watch: &mut Receiver<'a, CriticalSectionRawMutex, u16, 100>,
) {
    let mut rpm = RPM_BFR_DIR_SWTCH + 100;
    //Turn motor off before switching
    PWM_WATCH.sender().send(0f32);
    while rpm > RPM_BFR_DIR_SWTCH {
        Timer::after(Duration::from_millis(20)).await;

        // Update rpm from the watch channel without blocking
        if let Some(new_rpm) = rpm_watch.try_changed() {
            rpm = new_rpm;
        } else {
            Timer::after(Duration::from_millis(1)).await;
        }
    }
    DIR_WATCH.sender().send(new_direction);
}

pub struct Pid {
    pub kp: f32,
    pub ki: f32,
    pub kd: f32,

    pub integral: f32,
    pub prev_error: f32,
}

impl Pid {
    //To make the kp ki and kd a bit easier to adjust, the setpoint and measured inputs should be normalized
    // let setpoint = commanded_rpm / MAX_RPM;
    // let measured = actual_rpm / MAX_RPM;
    // dt is seconds
    pub fn update(&mut self, setpoint: f32, measured: f32, dt: f32, duty_clamped: bool) -> f32 {
        let error = setpoint - measured;

        if !duty_clamped {
            self.integral += error * dt;
        }

        let derivative = (error - self.prev_error) / dt;

        self.prev_error = error;

        self.kp * error + self.ki * self.integral + self.kd * derivative
    }
}
