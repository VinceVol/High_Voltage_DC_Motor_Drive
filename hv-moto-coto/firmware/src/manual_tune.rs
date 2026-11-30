use core::fmt::write;
use core::sync::atomic::AtomicU16;
use core::sync::atomic::Ordering::Relaxed;

use defmt::Format;
use embassy_futures::select::{self, select, Either};
use embassy_rp::rom_data::reboot;
use embassy_rp::{
    flash::{Async, Flash},
    peripherals::FLASH,
};
use embassy_sync::signal::Signal;
use embassy_sync::watch::Watch;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, watch::Receiver};
use embassy_time::{Duration, Instant, Ticker, Timer};
use embedded_graphics::mono_font::iso_8859_1::FONT_5X8;
use embedded_graphics::mono_font::iso_8859_3::FONT_7X14;
use embedded_graphics::mono_font::iso_8859_9::FONT_8X13;
use embedded_graphics::{
    geometry::Point,
    mono_font::{
        ascii::{FONT_10X20, FONT_8X13_ITALIC},
        iso_8859_1::{FONT_4X6, FONT_6X12},
        MonoTextStyleBuilder,
    },
    pixelcolor::BinaryColor,
    text::{Baseline, Text},
    Drawable,
};
use embedded_menu::{
    interaction::{Action, Interaction, Navigation},
    Menu, MenuStyle, SelectValue,
};
use heapless::String;
use ssd1306::{
    mode::{BufferedGraphicsModeAsync, DisplayConfigAsync},
    rotation::DisplayRotation,
    size::DisplaySize128x32,
    I2CDisplayInterface, Ssd1306Async,
};

use crate::saved_param::MotorMode;
use crate::{
    bus_init::TwiDevice, button::ButtonSignal, safety::ControllerCond,
    saved_param::ControllerConfig, BUTTON_SIGNAL, FLASH_MUT_SIZE, I_WATCH, RPM_RAW_WATCH,
    RPM_REQ_WATCH, SAFETY_WATCH,
};
use crate::{DIR_WATCH, I_REF_RATE_US, MOT_LOOP_EN, PWM_WATCH, RPM_REF_RATE_MS};

//use atomics to store the pid parameters across tasks
// convert all back to 0->1.0 normalized scale within the tasks
pub static I_SP: AtomicU16 = AtomicU16::new(0);
pub static I_KP: AtomicU16 = AtomicU16::new(0);
pub static I_KI: AtomicU16 = AtomicU16::new(0);
pub static RPM_SP: AtomicU16 = AtomicU16::new(0);
pub static RPM_KP: AtomicU16 = AtomicU16::new(0);
pub static RPM_KI: AtomicU16 = AtomicU16::new(0);

#[derive(Copy, Clone, PartialEq, Eq, SelectValue, Format)]
enum ManTuneScreen {
    CurrentPID, //Current PID Settings
    RPMPID,     //Rpm PID Settings
}
#[derive(Copy, Clone, PartialEq, Eq, SelectValue, Format)]
enum PIDOption {
    SetPoint,
    KP,
    KI,
}

impl PIDOption {
    fn next(&mut self) {
        *self = match self {
            Self::SetPoint => Self::KP,
            Self::KP => Self::KI,
            Self::KI => Self::SetPoint,
        }
    }
}

pub async fn enter_man_tune_screen<'a, DI>(
    rpm_raw_watch: &mut Receiver<'a, CriticalSectionRawMutex, u16, 100>,
    i_watch: &mut Receiver<'a, CriticalSectionRawMutex, f32, 10>,
    display: &mut Ssd1306Async<DI, DisplaySize128x32, BufferedGraphicsModeAsync<DisplaySize128x32>>,
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) where
    DI: display_interface::AsyncWriteOnlyDataCommand,
{
    //disable pid controlled motor loop
    MOT_LOOP_EN.signal(false);
    Timer::after_secs(1).await; // give the motor loop time to fully shut down

    //Load up the pid atomics to share between this fn and the separate tasks
    let current_config = ControllerConfig::load(flash_mut).await.unwrap();
    I_SP.store(100u16, core::sync::atomic::Ordering::Relaxed);
    I_KP.store(
        (current_config.i_kp * 1000f32) as u16,
        core::sync::atomic::Ordering::Relaxed,
    );
    I_KI.store(
        (current_config.i_ki * 1000f32) as u16,
        core::sync::atomic::Ordering::Relaxed,
    );
    RPM_SP.store(100u16, core::sync::atomic::Ordering::Relaxed);
    RPM_KI.store(
        (current_config.rpm_kp * 1000f32) as u16,
        core::sync::atomic::Ordering::Relaxed,
    );
    RPM_KI.store(
        (current_config.rpm_ki * 1000f32) as u16,
        core::sync::atomic::Ordering::Relaxed,
    );

    //Big RPM and AMPS stlye and the buf we update with this info
    let main_style = MonoTextStyleBuilder::new()
        .font(&FONT_5X8)
        .text_color(BinaryColor::On)
        .build();
    let mut main_buf: String<100> = String::new();

    //Use selected screen to know what to upload to the buf
    let mut selected_screen = ManTuneScreen::CurrentPID;
    MAN_TUNE_WATCH.sender().send(ManTuneSig::CurrentLoop); //start the current loop
    let mut selected_item = PIDOption::SetPoint;
    let mut refresh_ticker = Ticker::every(Duration::from_millis(400)); //Display min refresh rate 24HZ

    //save last rpm and current for display
    let mut last_rpm = 0;
    let mut last_current = 0.0;

    loop {
        defmt::info!("ManScreen");
        //Refresh display ---------------------------
        display.clear_buffer();
        let _ = Text::with_baseline(main_buf.as_str(), Point::zero(), main_style, Baseline::Top)
            .draw(display);
        display.flush().await.unwrap();
        //Refresh display ---------------------------

        //Check for inputs or new rpm data
        match select(refresh_ticker.next(), BUTTON_SIGNAL.wait()).await {
            Either::First(_) => {
                last_rpm = rpm_raw_watch.get().await;
                last_current = i_watch.get().await;
            }
            Either::Second(btn) => {
                match btn {
                    ButtonSignal::LongPress => match selected_screen {
                        ManTuneScreen::CurrentPID => {
                            selected_screen = ManTuneScreen::RPMPID;
                            MAN_TUNE_WATCH.sender().send(ManTuneSig::RpmLoop);
                        }
                        ManTuneScreen::RPMPID => {
                            MAN_TUNE_WATCH.sender().send(ManTuneSig::StandBy);
                            MOT_LOOP_EN.signal(true); //Re enable the motor
                            return;
                        }
                    },
                    ButtonSignal::SingleClick => {
                        selected_item.next();
                    }
                    //Based on what we have selected update the setpoint atomic
                    ButtonSignal::GoRight => match selected_screen {
                        ManTuneScreen::CurrentPID => match selected_item {
                            PIDOption::SetPoint => {
                                let _ = I_SP.update(Relaxed, Relaxed, |sp| sp + 20);
                            }
                            PIDOption::KP => {
                                let _ = I_KP.update(Relaxed, Relaxed, |sp| sp + 10);
                            }
                            PIDOption::KI => {
                                let _ = I_KI.update(Relaxed, Relaxed, |sp| sp + 10);
                            }
                        },
                        ManTuneScreen::RPMPID => match selected_item {
                            PIDOption::SetPoint => {
                                let _ = RPM_SP.update(Relaxed, Relaxed, |sp| sp + 20);
                            }
                            PIDOption::KP => {
                                let _ = RPM_KP.update(Relaxed, Relaxed, |sp| sp + 10);
                            }
                            PIDOption::KI => {
                                let _ = RPM_KI.update(Relaxed, Relaxed, |sp| sp + 10);
                            }
                        },
                    },
                    //Based on what we have selected update the setpoint atomic
                    ButtonSignal::GoLeft => match selected_screen {
                        ManTuneScreen::CurrentPID => match selected_item {
                            PIDOption::SetPoint => {
                                let _ = I_SP.update(Relaxed, Relaxed, |sp| sp - 20);
                            }
                            PIDOption::KP => {
                                let _ = I_KP.update(Relaxed, Relaxed, |sp| sp - 10);
                            }
                            PIDOption::KI => {
                                let _ = I_KI.update(Relaxed, Relaxed, |sp| sp - 10);
                            }
                        },
                        ManTuneScreen::RPMPID => match selected_item {
                            PIDOption::SetPoint => {
                                let _ = RPM_SP.update(Relaxed, Relaxed, |sp| sp - 20);
                            }
                            PIDOption::KP => {
                                let _ = RPM_KP.update(Relaxed, Relaxed, |sp| sp - 10);
                            }
                            PIDOption::KI => {
                                let _ = RPM_KI.update(Relaxed, Relaxed, |sp| sp - 10);
                            }
                        },
                    },

                    _ => (),
                }
            }
        }

        match selected_screen {
            ManTuneScreen::CurrentPID => {
                main_buf.clear();
                let _ = write(
                    &mut main_buf,
                    format_args!(
                        "Current SP:{}\nKp:{}\nKi:{}\nDiff mA:{}",
                        I_SP.load(Relaxed),
                        (I_KP.load(Relaxed) as f32) / 1000f32,
                        (I_KI.load(Relaxed) as f32) / 1000f32,
                        last_current - (I_SP.load(Relaxed) as f32),
                    ),
                );
            }
            ManTuneScreen::RPMPID => {
                main_buf.clear();
                let _ = write(
                    &mut main_buf,
                    format_args!(
                        "RPM SP:{}\nKp:{}\nKi:{}\nDiff RPM:{}",
                        RPM_SP.load(Relaxed),
                        (RPM_KP.load(Relaxed) as f32) / 1000f32,
                        (RPM_KI.load(Relaxed) as f32) / 1000f32,
                        (last_rpm as i16) - (RPM_SP.load(Relaxed) as i16),
                    ),
                );
            }
        }
    }
}
#[derive(PartialEq, Eq, Copy, Clone)]
pub enum ManTuneSig {
    CurrentLoop,
    RpmLoop,
    StandBy,
}
pub static MAN_TUNE_WATCH: Watch<CriticalSectionRawMutex, ManTuneSig, 5> = Watch::new(); //Voltage Readout of caps

#[embassy_executor::task]
pub async fn run_i_pid(
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) {
    //Setup PID components
    // direction
    DIR_WATCH.sender().send(crate::pwm::Direction::Forward); //default to forward

    //current
    let mut i_watch = I_WATCH.receiver().unwrap();
    let mut current = 0.0; //Tracking current measurement pulling from I_WATCH
    let mut current_ticker = Ticker::every(Duration::from_micros(I_REF_RATE_US)); //PID Refresh Rate current loop
    let mut current_pid_output;
    let max_i = ControllerConfig::load_max_i(flash_mut).await;

    //pwm output
    let mut prev_pwm_out = 0; //PID Loop output each cycle

    //Load the parameters into the current/speed pid helper struct
    let mut current_pid = ControllerConfig::load_i_pid(flash_mut).await;

    //watch for our turn
    let mut man_tune_watch = MAN_TUNE_WATCH.receiver().unwrap();

    //TODO remove later
    let mut dbg_timer = Instant::now();

    loop {
        Timer::after_millis(40).await;
        defmt::info!("ManCurr");
        if man_tune_watch.changed().await != ManTuneSig::CurrentLoop {
            defmt::info!("Ignoring the current loop as saw the wrong signal");
            continue;
        }

        defmt::info!("Starting the Current tune loop!");
        loop {
            if man_tune_watch
                .try_get()
                .is_some_and(|sig| sig != ManTuneSig::CurrentLoop)
            {
                break;
            }
            current_ticker.next().await;
            //CURRENT LOOP
            if let Some(new_current) = i_watch.try_changed() {
                current = new_current;
            }
            let current_measured_norm = current / (max_i as f32);

            //Watch the user setpoints
            current_pid.kp = I_KP.load(Relaxed) as f32 / 1000f32;
            current_pid.ki = I_KI.load(Relaxed) as f32 / 1000f32;
            current_pid_output = current_pid.update(
                I_SP.load(Relaxed) as f32 / (max_i as f32),
                current_measured_norm,
                (I_REF_RATE_US as f32) / 10e6f32, //refresh in seconds
                prev_pwm_out == 0 || prev_pwm_out >= 1000,
            );

            if dbg_timer.elapsed().as_millis() > 400 {
                // defmt::info!(
                //     "CURRENT PID:\nnorm stpnt: {}\nnorm current: {}\noutput: {}\nkp:{}\nki:{}\nI(mA):{}",
                //     I_SP.load(Relaxed) as f32 / (max_i as f32),
                //     current_measured_norm,
                //     current_pid_output,
                //     current_pid.kp,
                //     current_pid.ki,
                //     current,
                // );
                defmt::info!("In the current PID Adj loop");
                dbg_timer = Instant::now();
            }

            // Hardware PWM output scaling (0-1000)
            let pwm_float = current_pid_output * 1000.0;
            prev_pwm_out = pwm_float.clamp(0.0, 1000.0) as i32;

            //Send that pwm to the pin
            PWM_WATCH.sender().send(prev_pwm_out as u16);
        }
    }
}

#[embassy_executor::task]
pub async fn run_rpm_pid(
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) {
    //Setup PID components
    // direction
    DIR_WATCH.sender().send(crate::pwm::Direction::Forward); //default to forward

    //current
    let mut i_watch = I_WATCH.receiver().unwrap();
    let mut current = 0.0; //Tracking current measurement pulling from I_WATCH
    let mut current_ticker = Ticker::every(Duration::from_micros(I_REF_RATE_US)); //PID Refresh Rate current loop
    let mut target_current_norm = 0.0;
    let mut current_pid_output = 0.0;
    let max_i = ControllerConfig::load_max_i(flash_mut).await;

    //rpm/speed
    let mut rpm_watch = RPM_RAW_WATCH.receiver().unwrap(); //Direct feed from the hall sensor
    let mut rpm = 0; //Tacking speed measurement pulling from RPM_FILT_WATCH
    let mut speed_ticker = Ticker::every(Duration::from_millis(RPM_REF_RATE_MS)); //PID Refresh Rate speed loop
    let max_speed = ControllerConfig::load_max_rpm(flash_mut).await;

    //pwm output
    let mut prev_pwm_out = 0; //PID Loop output each cycle

    //watch for our turn
    let mut man_tune_watch = MAN_TUNE_WATCH.receiver().unwrap();

    //Load the parameters into the current/speed pid helper struct
    let mut current_pid = ControllerConfig::load_i_pid(flash_mut).await;
    let mut speed_pid = ControllerConfig::load_rpm_pid(flash_mut).await;

    loop {
        Timer::after_millis(40).await;
        defmt::info!("ManRpm");
        if man_tune_watch.changed().await != ManTuneSig::RpmLoop {
            defmt::info!("We saw not the rpmloop signal in the tune loop");
            continue;
        }

        defmt::info!("Starting the RPM tune loop!");
        loop {
            if man_tune_watch
                .try_get()
                .is_some_and(|sig| sig != ManTuneSig::RpmLoop)
            {
                break;
            }
            //React to whichever ticker is up next
            match select::select(speed_ticker.next(), current_ticker.next()).await {
                select::Either::First(_) => {
                    //RPM LOOP
                    if let Some(new_rpm) = rpm_watch.try_get() {
                        rpm = new_rpm;
                    }
                    let norm_rpm = rpm as f32 / max_speed as f32;

                    speed_pid.kp = RPM_KP.load(Relaxed) as f32 / 1000f32;
                    speed_pid.ki = RPM_KI.load(Relaxed) as f32 / 1000f32;
                    //update pwm based on rpm and setpnt /normalize at the same time
                    target_current_norm = speed_pid
                        .update(
                            RPM_SP.load(Relaxed) as f32 / (max_speed as f32),
                            norm_rpm,
                            (RPM_REF_RATE_MS as f32) / 10e3f32, //refresh in seconds
                            false,
                        )
                        .clamp(0.0, 1.0);

                    // INFO ------------------------------------------------------------------
                    defmt::info!(
                        "sending pwm {} for rpm req {}, current rpm: {}",
                        prev_pwm_out,
                        RPM_SP.load(Relaxed) as f32 / (max_speed as f32),
                        rpm,
                    );
                    // INFO ------------------------------------------------------------------
                    defmt::info!(
                        "SPEED PID:\nnorm stpnt: {}\nnorm rpm: {}\nTarget norm curr: {}",
                        RPM_SP.load(Relaxed) as f32 / (max_speed as f32),
                        norm_rpm,
                        target_current_norm
                    );
                }
                select::Either::Second(_) => {
                    //CURRENT LOOP
                    if let Some(new_current) = i_watch.try_changed() {
                        current = new_current;
                    }
                    let current_measured_norm = current / (max_i as f32);

                    //Use previous SP
                    current_pid.kp = I_KP.load(Relaxed) as f32 / 1000f32;
                    current_pid.ki = I_KI.load(Relaxed) as f32 / 1000f32;
                    current_pid_output = current_pid.update(
                        target_current_norm,
                        current_measured_norm,
                        (I_REF_RATE_US as f32) / 10e6f32, //refresh in seconds
                        prev_pwm_out == 0 || prev_pwm_out >= 1000,
                    );
                }
            }

            // Hardware PWM output scaling (0-1000)
            let pwm_float = current_pid_output * 1000.0;
            prev_pwm_out = pwm_float.clamp(0.0, 1000.0) as i32;

            //Send that pwm to the pin
            PWM_WATCH.sender().send(prev_pwm_out as u16);
        }
    }
}
