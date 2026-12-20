use core::fmt::write;
use core::sync::atomic::AtomicU16;
use core::sync::atomic::Ordering::Relaxed;

use defmt::Format;
use embassy_futures::select::{select, Either};
use embassy_rp::{
    flash::{Async, Flash},
    peripherals::FLASH,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, watch::Receiver};
use embassy_time::{Duration, Ticker};
use embedded_graphics::mono_font::iso_8859_1::FONT_5X8;
use embedded_graphics::{
    geometry::Point,
    mono_font::MonoTextStyleBuilder,
    pixelcolor::BinaryColor,
    text::{Baseline, Text},
    Drawable,
};
use embedded_menu::SelectValue;
use heapless::String;
use ssd1306::{mode::BufferedGraphicsModeAsync, size::DisplaySize128x32, Ssd1306Async};

use crate::{
    button::ButtonSignal, saved_param::ControllerConfig, BUTTON_SIGNAL, FLASH_MUT_SIZE,
    MOT_RUN_MODE, NEW_CONT_PARA,
};

//use atomics to store the pid parameters across tasks
// convert all back to 0->1.0 normalized scale within the tasks
pub static I_KP: AtomicU16 = AtomicU16::new(0);
pub static I_KI: AtomicU16 = AtomicU16::new(0);
pub static RPM_KP: AtomicU16 = AtomicU16::new(0);
pub static RPM_KI: AtomicU16 = AtomicU16::new(0);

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

pub async fn enter_rpm_tune_screen<'a, DI>(
    rpm_raw_watch: &mut Receiver<'a, CriticalSectionRawMutex, u16, 100>,
    display: &mut Ssd1306Async<DI, DisplaySize128x32, BufferedGraphicsModeAsync<DisplaySize128x32>>,
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) where
    DI: display_interface::AsyncWriteOnlyDataCommand,
{
    //Load up the pid atomics
    let _current_pid = ControllerConfig::load_i_pid(flash_mut).await;
    let _speed_pid = ControllerConfig::load_rpm_pid(flash_mut).await;
    let mut current_config = ControllerConfig::load(flash_mut).await.unwrap();

    //set the starting speed and go from there
    let mut rpm_stpt = 0;

    //Text display sizing
    let main_style = MonoTextStyleBuilder::new()
        .font(&FONT_5X8)
        .text_color(BinaryColor::On)
        .build();
    let mut main_buf: String<100> = String::new();

    //Use selected screen to know what to upload to the buf
    let mut selected_item = PIDOption::SetPoint;
    let mut refresh_ticker = Ticker::every(Duration::from_millis(400)); //Display min refresh rate 24HZ

    //save last rpm and current for display
    let mut last_rpm = 0;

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
            }
            Either::Second(btn) => {
                match btn {
                    ButtonSignal::LongPress => {
                        //Save the new tune to the flash
                        current_config.i_kp = I_KP.load(Relaxed) as f32 / 1000f32;
                        current_config.i_ki = I_KI.load(Relaxed) as f32 / 1000f32;
                        current_config.rpm_kp = RPM_KP.load(Relaxed) as f32 / 1000f32;
                        current_config.rpm_ki = RPM_KI.load(Relaxed) as f32 / 1000f32;
                        current_config.save(flash_mut).await.unwrap();
                        return;
                    }
                    ButtonSignal::SingleClick => {
                        selected_item.next();
                    }
                    //Based on what we have selected update the setpoint atomic
                    ButtonSignal::GoRight => match selected_item {
                        PIDOption::SetPoint => {
                            rpm_stpt += 20;
                            MOT_RUN_MODE.signal(crate::motor::MotorRunMode::Rpm(rpm_stpt as f32));
                            NEW_CONT_PARA.signal(true);
                        }
                        PIDOption::KP => {
                            let _ = RPM_KP.update(Relaxed, Relaxed, |sp| sp + 10);
                            NEW_CONT_PARA.signal(true);
                        }
                        PIDOption::KI => {
                            let _ = RPM_KI.update(Relaxed, Relaxed, |sp| sp + 10);
                            NEW_CONT_PARA.signal(true);
                        }
                    },
                    //Based on what we have selected update the setpoint atomic
                    ButtonSignal::GoLeft => match selected_item {
                        PIDOption::SetPoint => {
                            rpm_stpt -= 20;
                            MOT_RUN_MODE.signal(crate::motor::MotorRunMode::Rpm(rpm_stpt as f32));
                            NEW_CONT_PARA.signal(true);
                        }
                        PIDOption::KP => {
                            let _ = RPM_KP.update(Relaxed, Relaxed, |sp| sp - 10);
                            NEW_CONT_PARA.signal(true);
                        }
                        PIDOption::KI => {
                            let _ = RPM_KI.update(Relaxed, Relaxed, |sp| sp - 10);
                            NEW_CONT_PARA.signal(true);
                        }
                    },

                    _ => (),
                }
            }
        }

        main_buf.clear();
        let _ = write(
            &mut main_buf,
            format_args!(
                "RPM SP:{}\nKp:{}\nKi:{}\nDiff RPM:{}",
                rpm_stpt,
                (RPM_KP.load(Relaxed) as f32) / 1000f32,
                (RPM_KI.load(Relaxed) as f32) / 1000f32,
                (last_rpm as i16) - (rpm_stpt as i16),
            ),
        );
    }
}

pub async fn enter_i_tune_screen<'a, DI>(
    i_watch: &mut Receiver<'a, CriticalSectionRawMutex, f32, 10>,
    display: &mut Ssd1306Async<DI, DisplaySize128x32, BufferedGraphicsModeAsync<DisplaySize128x32>>,
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) where
    DI: display_interface::AsyncWriteOnlyDataCommand,
{
    //Load up the pid atomics
    let _current_pid = ControllerConfig::load_i_pid(flash_mut).await;
    let _speed_pid = ControllerConfig::load_rpm_pid(flash_mut).await;
    let mut current_config = ControllerConfig::load(flash_mut).await.unwrap();

    //set the starting speed and go from there
    let mut i_stpt = 0;

    //Text display sizing
    let main_style = MonoTextStyleBuilder::new()
        .font(&FONT_5X8)
        .text_color(BinaryColor::On)
        .build();
    let mut main_buf: String<100> = String::new();

    //Use selected screen to know what to upload to the buf
    let mut selected_item = PIDOption::SetPoint;
    let mut refresh_ticker = Ticker::every(Duration::from_millis(400)); //Display min refresh rate 24HZ

    //save last rpm and current for display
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
                last_current = i_watch.get().await;
            }
            Either::Second(btn) => {
                match btn {
                    ButtonSignal::LongPress => {
                        //Save the new tune to the flash
                        current_config.i_kp = I_KP.load(Relaxed) as f32 / 1000f32;
                        current_config.i_ki = I_KI.load(Relaxed) as f32 / 1000f32;
                        current_config.rpm_kp = RPM_KP.load(Relaxed) as f32 / 1000f32;
                        current_config.rpm_ki = RPM_KI.load(Relaxed) as f32 / 1000f32;
                        current_config.save(flash_mut).await.unwrap();
                        return;
                    }
                    ButtonSignal::SingleClick => {
                        selected_item.next();
                    }
                    //Based on what we have selected update the setpoint atomic
                    ButtonSignal::GoRight => match selected_item {
                        PIDOption::SetPoint => {
                            i_stpt += 20;
                            MOT_RUN_MODE.signal(crate::motor::MotorRunMode::Torque(i_stpt as f32));
                            NEW_CONT_PARA.signal(true);
                        }
                        PIDOption::KP => {
                            let _ = I_KP.update(Relaxed, Relaxed, |sp| sp + 10);
                            NEW_CONT_PARA.signal(true);
                        }
                        PIDOption::KI => {
                            let _ = I_KI.update(Relaxed, Relaxed, |sp| sp + 10);
                            NEW_CONT_PARA.signal(true);
                        }
                    },
                    //Based on what we have selected update the setpoint atomic
                    ButtonSignal::GoLeft => match selected_item {
                        PIDOption::SetPoint => {
                            i_stpt -= 20;
                            MOT_RUN_MODE.signal(crate::motor::MotorRunMode::Torque(i_stpt as f32));
                            NEW_CONT_PARA.signal(true);
                        }
                        PIDOption::KP => {
                            let _ = I_KP.update(Relaxed, Relaxed, |sp| sp - 10);
                            NEW_CONT_PARA.signal(true);
                        }
                        PIDOption::KI => {
                            let _ = I_KI.update(Relaxed, Relaxed, |sp| sp - 10);
                            NEW_CONT_PARA.signal(true);
                        }
                    },

                    _ => (),
                }
            }
        }

        main_buf.clear();
        let _ = write(
            &mut main_buf,
            format_args!(
                "Current SP:{}\nKp:{}\nKi:{}\nDiff mA:{}",
                i_stpt,
                (I_KP.load(Relaxed) as f32) / 1000f32,
                (I_KI.load(Relaxed) as f32) / 1000f32,
                last_current - (i_stpt as f32),
            ),
        );
    }
}
