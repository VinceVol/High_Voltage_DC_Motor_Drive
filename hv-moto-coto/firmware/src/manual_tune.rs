use core::fmt::write;
use core::sync::atomic::AtomicU16;
use core::sync::atomic::Ordering::Relaxed;

use defmt::Format;
use embassy_futures::select::{select, Either};
use embassy_rp::rom_data::reboot;
use embassy_rp::{
    flash::{Async, Flash},
    peripherals::FLASH,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, watch::Receiver};
use embassy_time::Timer;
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
use crate::MOT_LOOP_EN;
use crate::{
    bus_init::TwiDevice, button::ButtonSignal, safety::ControllerCond,
    saved_param::ControllerConfig, BUTTON_SIGNAL, FLASH_MUT_SIZE, I_WATCH, RPM_RAW_WATCH,
    RPM_REQ_WATCH, SAFETY_WATCH,
};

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
    i_watch: &mut Receiver<'a, CriticalSectionRawMutex, f32, 5>,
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
    I_SP.store(0u16, core::sync::atomic::Ordering::Relaxed);
    I_KP.store(
        (current_config.i_kp * 1000f32) as u16,
        core::sync::atomic::Ordering::Relaxed,
    );
    I_KI.store(
        (current_config.i_ki * 1000f32) as u16,
        core::sync::atomic::Ordering::Relaxed,
    );
    RPM_SP.store(0u16, core::sync::atomic::Ordering::Relaxed);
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
    let mut selected_item = PIDOption::KP;

    //save last rpm and current for display
    let mut last_rpm = 0;
    let mut last_current = 0.0;

    loop {
        //Refresh display ---------------------------
        display.clear_buffer();
        let _ = Text::with_baseline(main_buf.as_str(), Point::zero(), main_style, Baseline::Top)
            .draw(display);
        display.flush().await.unwrap();
        //Refresh display ---------------------------

        //Check for inputs or new rpm data
        match select(rpm_raw_watch.changed(), BUTTON_SIGNAL.wait()).await {
            Either::First(new_rpm) => {
                last_rpm = new_rpm;
                last_current = i_watch.get().await;
            }
            Either::Second(btn) => {
                match btn {
                    ButtonSignal::LongPress => match selected_screen {
                        ManTuneScreen::CurrentPID => {
                            selected_screen = ManTuneScreen::RPMPID;
                        }
                        ManTuneScreen::RPMPID => return,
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
                        "Current SP:{}\nKi:{}\nKp:{}\nDiff mA:{}",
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
                        "RPM SP:{}\nKi:{}\nKp:{}\nDiff RPM:{}",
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
