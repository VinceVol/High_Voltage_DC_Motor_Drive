//This project is using the SSD1306 oled and this section is dedicated to running that screen

use core::fmt::write;

use defmt::{println, Format};
use embassy_futures::select::{select3, Either3};
use embassy_rp::rom_data::reboot;
use embassy_rp::{
    flash::{Async, Flash},
    peripherals::FLASH,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, watch::Receiver};
use embassy_time::{Duration, Ticker};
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

use crate::manual_tune::{enter_i_tune_screen, enter_rpm_tune_screen};
use crate::pwm_conductor::Direction;
use crate::saved_param::MotorMode;
use crate::{
    bus_init::TwiDevice, button::ButtonSignal, safety::ControllerCond,
    saved_param::ControllerConfig, BUTTON_SIGNAL, FLASH_MUT_SIZE, I_WATCH, RPM_RAW_WATCH,
    SAFETY_WATCH,
};
use crate::{DIR_REQ_SIG, MOT_RUN_MODE};

#[derive(Copy, Clone, PartialEq, Eq)]
enum ScreenOptions {
    Rpm,
    Current,
    Error,
}

#[derive(Copy, Clone, PartialEq, Eq, SelectValue, Format)]
enum MenuOptions {
    OpenLoop,
    TuneRpm,
    TuneI,
    SetRpmRange,
    SetIRange,
    SetMag,
    SetManualAuto,
    GoBack,
    None,
}

#[embassy_executor::task]
pub async fn display_runner(
    i2c_p: TwiDevice,
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) {
    let interface = I2CDisplayInterface::new(i2c_p);
    let mut display = Ssd1306Async::new(interface, DisplaySize128x32, DisplayRotation::Rotate180)
        .into_buffered_graphics_mode();

    display.init().await.expect("SSD1306 init failed");

    //keep track on incoming information
    let mut safety_watch = SAFETY_WATCH.receiver().unwrap();
    let mut i_watch = I_WATCH.receiver().unwrap();
    let mut rpm_watch = RPM_RAW_WATCH.receiver().unwrap();

    //Loop and check based on new knob info/ new rpm info or a new safety trip
    loop {
        defmt::info!("MainScreenLoop");
        enter_main_screen(
            &mut rpm_watch,
            &mut i_watch,
            &mut safety_watch,
            &mut display,
            flash_mut,
        )
        .await;
    }
}
pub async fn enter_main_screen<'a, DI>(
    rpm_raw_watch: &mut Receiver<'a, CriticalSectionRawMutex, u16, 100>,
    i_watch: &mut Receiver<'a, CriticalSectionRawMutex, f32, 10>,
    safety_watch: &mut Receiver<'a, CriticalSectionRawMutex, ControllerCond, 5>,
    display: &mut Ssd1306Async<DI, DisplaySize128x32, BufferedGraphicsModeAsync<DisplaySize128x32>>,
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) where
    DI: display_interface::AsyncWriteOnlyDataCommand,
{
    //Big RPM and AMPS stlye and the buf we update with this info
    let main_style = MonoTextStyleBuilder::new()
        .font(&FONT_10X20)
        .text_color(BinaryColor::On)
        .build();
    let mut main_buf: String<24> = String::new();

    //Sub text marking the rpm setpoint and current max
    let mini_style = MonoTextStyleBuilder::new()
        .font(&FONT_6X12)
        .text_color(BinaryColor::On)
        .build();
    let mini_y = main_style.font.character_size.height as i32 + 2;
    let mini_pos = Point::new(0, mini_y);
    let mut mini_buf: String<24> = String::new();

    //Use selected screen to know what to upload to the buf
    let mut selected_screen = ScreenOptions::Rpm;
    let mut refresh_ticker = Ticker::every(Duration::from_millis(400)); //Display min refresh rate 24HZ

    let mut last_rpm = 0;
    let mut last_rpm_stpt: i16 = 0;
    let mut last_current = 0f32;
    let mut last_cond = ControllerCond::Ok;

    //Preload flash variables so we dont need to access them every time we're interpreting a
    // button press
    let current_max_rpm = ControllerConfig::load_max_rpm(flash_mut).await;
    let current_max_i = ControllerConfig::load_max_i(flash_mut).await;
    let current_mode = ControllerConfig::load_mode(flash_mut).await;

    loop {
        defmt::info!("MainScreenLoop2");
        //Refresh display ---------------------------
        display.clear_buffer();
        let _ = Text::with_baseline(main_buf.as_str(), Point::zero(), main_style, Baseline::Top)
            .draw(display);
        let _ = Text::with_baseline(mini_buf.as_str(), mini_pos, mini_style, Baseline::Top)
            .draw(display);
        display.flush().await.unwrap();
        //Refresh display ---------------------------

        //Check for inputs or new rpm data
        match select3(
            refresh_ticker.next(),
            BUTTON_SIGNAL.wait(),
            safety_watch.changed(),
        )
        .await
        {
            Either3::First(_) => {
                last_rpm = rpm_raw_watch.get().await;
                last_current = i_watch.get().await;
            }
            Either3::Second(btn) => {
                defmt::info!("Got button signal: {:?}", btn);

                //For a knob change go thrugh the various scenarios to determine menu actions, quite bloated but the
                // statically typed menu TYPE is akward to hand off to other functions so for now this helps keep things
                // clean ish
                //MAIN RPM/ CURRENT Screen
                //
                // Depending on if the controller is in auto (takes commands from the mesa) or manual
                // mode, we need to react differently to the knob.
                //
                // AUTO
                // in auto the only functionality is entering the menu via a long press
                //
                // MANUAL
                // in manual you add the direction switch and speed stpnt adjustment
                match btn {
                    ButtonSignal::LongPress => {
                        enter_menu(rpm_raw_watch, i_watch, safety_watch, display, flash_mut).await;
                        //reset the chip so that all the firmware boots up with the new settings
                        //TODO reboot(0x00, 50, 0, 0);
                    }
                    ButtonSignal::SingleClick => {
                        match selected_screen {
                            ScreenOptions::Error => SAFETY_WATCH.sender().send(ControllerCond::Ok),
                            _ => (),
                        }
                        selected_screen = match selected_screen {
                            ScreenOptions::Rpm => ScreenOptions::Current,
                            ScreenOptions::Current => ScreenOptions::Rpm,
                            ScreenOptions::Error => ScreenOptions::Rpm,
                        }
                    }
                    //IF the motor is in manual mode the setpoing is set within this loop
                    ButtonSignal::GoRight => match current_mode {
                        MotorMode::Manual => {
                            if last_rpm_stpt <= 0 && last_rpm_stpt + 50 > 0 {
                                DIR_REQ_SIG.signal(Direction::Forward);
                            }
                            last_rpm_stpt += 50;
                            last_rpm_stpt = last_rpm_stpt
                                .clamp(-(current_max_rpm as i16), current_max_rpm as i16);
                            MOT_RUN_MODE.signal(crate::motor::MotorRunMode::Rpm(
                                last_rpm_stpt.abs() as f32,
                            ));
                        }
                        _ => (),
                    },
                    ButtonSignal::GoLeft => match current_mode {
                        MotorMode::Manual => {
                            if last_rpm_stpt >= 0 && last_rpm_stpt - 50 < 0 {
                                DIR_REQ_SIG.signal(Direction::Reverse);
                            }
                            last_rpm_stpt -= 50;
                            last_rpm_stpt = last_rpm_stpt
                                .clamp(-(current_max_rpm as i16), current_max_rpm as i16);
                            MOT_RUN_MODE.signal(crate::motor::MotorRunMode::Rpm(
                                last_rpm_stpt.abs() as f32,
                            ));
                        }
                        _ => (),
                    },
                    _ => (),
                }
            }
            Either3::Third(cont_cond) => match cont_cond {
                ControllerCond::NG(_err) => {
                    selected_screen = ScreenOptions::Error;
                    last_cond = cont_cond;
                }
                _ => (),
            },
        }

        match selected_screen {
            ScreenOptions::Rpm => {
                main_buf.clear();
                mini_buf.clear();
                let _ = write(&mut main_buf, format_args!("RPM:{}", last_rpm));
                let _ = write(&mut mini_buf, format_args!("Setpoint:{}", last_rpm_stpt));
            }
            ScreenOptions::Current => {
                main_buf.clear();
                mini_buf.clear();
                let _ = write(
                    &mut main_buf,
                    format_args!("AMPS:{:.3}", last_current / 1000f32),
                );
                let _ = write(
                    &mut mini_buf,
                    format_args!("Max I:{:.3} Amps", current_max_i as f32 / 1000f32,),
                );
            }
            ScreenOptions::Error => {
                main_buf.clear();
                mini_buf.clear();
                if let ControllerCond::NG(error) = last_cond {
                    let _ = write(&mut main_buf, format_args!("{}", error.as_msg()));
                }
            }
        }
    }
}

pub async fn enter_menu<'a, DI>(
    rpm_raw_watch: &mut Receiver<'a, CriticalSectionRawMutex, u16, 100>,
    i_watch: &mut Receiver<'a, CriticalSectionRawMutex, f32, 10>,
    _safety_watch: &mut Receiver<'a, CriticalSectionRawMutex, ControllerCond, 5>,
    display: &mut Ssd1306Async<DI, DisplaySize128x32, BufferedGraphicsModeAsync<DisplaySize128x32>>,
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) where
    DI: display_interface::AsyncWriteOnlyDataCommand,
{
    println!("STARTING A MENU LOOP !!");
    //Build the menu
    let style = MenuStyle::new(BinaryColor::On)
        .with_font(&FONT_8X13_ITALIC)
        .with_title_font(&FONT_4X6);

    //Basically clicking on new menu items will open a new screen to allow you to adjust parameters
    // ex: |Set Max Rpm |
    // if you click this then it opens another screen where you adust this number then when
    let mut menu = Menu::with_style("Settings", style)
        .add_item("Open Loop", "", |_| MenuOptions::OpenLoop)
        .add_item("Current Tune", "", |_| MenuOptions::TuneI)
        .add_item("Rpm Tune", "", |_| MenuOptions::TuneRpm)
        .add_item("Set Max Rpm", "", |_| MenuOptions::SetRpmRange)
        .add_item("Set Max Current", "", |_| MenuOptions::SetIRange)
        .add_item("Set #Magnets", "", |_| MenuOptions::SetMag)
        .add_item("Set Mode", "", |_| MenuOptions::SetManualAuto)
        .add_item("Exit", "", |_| MenuOptions::GoBack)
        .build();

    //keep track of what's been pressed
    let mut selected_value: MenuOptions = MenuOptions::None;
    let mut selected = selected_value;

    loop {
        defmt::info!("MenuLoop");
        //refresh display
        if menu.update(display) {
            display.clear_buffer();
            menu.draw(display).unwrap();
            display.flush().await.unwrap();
        }
        let new_btn_sig = BUTTON_SIGNAL.wait().await;
        defmt::info!("Got button signal: {:?}", new_btn_sig);
        //check for inputs
        match new_btn_sig {
            ButtonSignal::SingleClick => {
                menu.interact(Interaction::Action(Action::Select));
                selected = menu.selected_value();
            }
            ButtonSignal::GoRight => {
                menu.interact(Interaction::Navigation(Navigation::Previous));
            }
            ButtonSignal::GoLeft => {
                menu.interact(Interaction::Navigation(Navigation::Next));
            }
            _ => (),
        }

        //Do something with the recent menu click
        if selected != selected_value {
            selected_value = selected;
            match selected_value {
                MenuOptions::OpenLoop => {
                    enter_pwm_open_loop(display).await;
                }
                MenuOptions::TuneI => {
                    enter_i_tune_screen(i_watch, display, flash_mut).await;
                }
                MenuOptions::TuneRpm => {
                    enter_rpm_tune_screen(rpm_raw_watch, display, flash_mut).await;
                }
                MenuOptions::SetManualAuto => adjust_manual_auto(display, flash_mut).await,
                //if the set rpm range menu is selected the n pull up the adjstment screen and store
                // its returned vale into the MAX_SPINDLE_SPEED mutex
                MenuOptions::SetRpmRange => {
                    ControllerConfig::store_max_rpm(
                        adjust_screen(
                            "--Max RPM Set--",
                            ControllerConfig::load_max_rpm(flash_mut).await as f32,
                            50.0,
                            display,
                        )
                        .await as u16,
                        flash_mut,
                    )
                    .await
                }
                MenuOptions::SetIRange => {
                    ControllerConfig::store_max_i(
                        adjust_screen(
                            "--Max RPM Set--",
                            ControllerConfig::load_max_i(flash_mut).await as f32,
                            50.0,
                            display,
                        )
                        .await as u16,
                        flash_mut,
                    )
                    .await
                }
                MenuOptions::SetMag => {
                    ControllerConfig::store_mag(
                        adjust_screen(
                            "--Max RPM Set--",
                            ControllerConfig::load_mag(flash_mut).await as f32,
                            1.0,
                            display,
                        )
                        .await as u8,
                        flash_mut,
                    )
                    .await
                }
                MenuOptions::GoBack => {
                    return;
                }
                _ => (),
            }
        }
    }
}

// Adjust some value and return the new value screen
pub async fn adjust_screen<DI>(
    adjusting_str: &'static str,
    starting_value: f32,
    increments: f32,
    display: &mut Ssd1306Async<DI, DisplaySize128x32, BufferedGraphicsModeAsync<DisplaySize128x32>>,
) -> f32
where
    DI: display_interface::AsyncWriteOnlyDataCommand,
{
    //Big number showing the value we're adjusting
    let main_style = MonoTextStyleBuilder::new()
        .font(&FONT_10X20)
        .text_color(BinaryColor::On)
        .build();
    let mut main_buf: String<24> = String::new();

    //Sub text marking the rpm setpoint and current max
    let mini_style = MonoTextStyleBuilder::new()
        .font(&FONT_6X12)
        .text_color(BinaryColor::On)
        .build();
    let mini_y = main_style.font.character_size.height as i32 + 2;
    let mini_pos = Point::new(0, mini_y);

    let mut last_value = starting_value;

    loop {
        //Refresh display ---------------------------
        main_buf.clear();
        let _ = write(&mut main_buf, format_args!("{}", last_value));
        display.clear_buffer();
        let _ = Text::with_baseline(main_buf.as_str(), Point::zero(), main_style, Baseline::Top)
            .draw(display);
        let _ =
            Text::with_baseline(adjusting_str, mini_pos, mini_style, Baseline::Top).draw(display);
        display.flush().await.unwrap();
        //Refresh display ---------------------------

        match BUTTON_SIGNAL.wait().await {
            //Long press sets the value and goes back to main menu
            ButtonSignal::LongPress => {
                return last_value;
            }
            //IF the motor is in manual mode the setpoing is set within this loop
            ButtonSignal::GoRight => {
                last_value += increments;
            }
            ButtonSignal::GoLeft => {
                last_value -= increments;
            }
            _ => (),
        }
    }
}

pub async fn enter_pwm_open_loop<DI>(
    display: &mut Ssd1306Async<DI, DisplaySize128x32, BufferedGraphicsModeAsync<DisplaySize128x32>>,
) where
    DI: display_interface::AsyncWriteOnlyDataCommand,
{
    //Big number showing the value we're adjusting
    let main_style = MonoTextStyleBuilder::new()
        .font(&FONT_10X20)
        .text_color(BinaryColor::On)
        .build();
    let mut main_buf: String<24> = String::new();

    //Sub text marking the rpm setpoint and current max
    let mini_style = MonoTextStyleBuilder::new()
        .font(&FONT_6X12)
        .text_color(BinaryColor::On)
        .build();
    let mini_y = main_style.font.character_size.height as i32 + 2;
    let mini_pos = Point::new(0, mini_y);

    let mut last_value = 0;

    //FIX -- Reverse for now as Q2 failed open
    DIR_REQ_SIG.signal(Direction::Reverse);
    loop {
        //Refresh display ---------------------------
        main_buf.clear();
        let _ = write(&mut main_buf, format_args!("{}", last_value));
        display.clear_buffer();
        let _ = Text::with_baseline(main_buf.as_str(), Point::zero(), main_style, Baseline::Top)
            .draw(display);
        let _ = Text::with_baseline("pwm %", mini_pos, mini_style, Baseline::Top).draw(display);
        display.flush().await.unwrap();
        //Refresh display ---------------------------

        match BUTTON_SIGNAL.wait().await {
            //IF the motor is in manual mode the setpoing is set within this loop
            ButtonSignal::GoRight => {
                last_value += 1;
                last_value = last_value.clamp(0, 100);
                MOT_RUN_MODE.signal(crate::motor::MotorRunMode::Pwm(last_value as f32));
            }
            ButtonSignal::GoLeft => {
                last_value -= 1;
                last_value = last_value.clamp(0, 100);
                MOT_RUN_MODE.signal(crate::motor::MotorRunMode::Pwm(last_value as f32));
            }
            _ => SAFETY_WATCH.sender().send(ControllerCond::NG(
                crate::safety::ControllerError::CurrentOOR,
            )),
        }
    }
}
pub async fn adjust_manual_auto<DI>(
    display: &mut Ssd1306Async<DI, DisplaySize128x32, BufferedGraphicsModeAsync<DisplaySize128x32>>,
    flash_mut: &'static Mutex<
        CriticalSectionRawMutex,
        Flash<'static, FLASH, Async, { FLASH_MUT_SIZE }>,
    >,
) where
    DI: display_interface::AsyncWriteOnlyDataCommand,
{
    //Big number showing the value we're adjusting
    let main_style = MonoTextStyleBuilder::new()
        .font(&FONT_10X20)
        .text_color(BinaryColor::On)
        .build();
    let mut main_buf: String<24> = String::new();

    //Sub text reminder user what's being adjusted
    let mini_style = MonoTextStyleBuilder::new()
        .font(&FONT_6X12)
        .text_color(BinaryColor::On)
        .build();

    let mut last_value = ControllerConfig::load_mode(flash_mut).await;

    loop {
        //Refresh display ---------------------------
        main_buf.clear();
        let _ = write(&mut main_buf, format_args!("{}", last_value.print()));
        display.clear_buffer();
        let _ = Text::with_baseline(main_buf.as_str(), Point::zero(), main_style, Baseline::Top)
            .draw(display);
        let _ = Text::with_baseline(
            "Adjusting Mode",
            Point::zero(),
            mini_style,
            Baseline::Bottom,
        )
        .draw(display);
        display.flush().await.unwrap();
        //Refresh display ---------------------------

        match BUTTON_SIGNAL.wait().await {
            //Long press sets the value and goes back to main menu
            ButtonSignal::LongPress => {
                ControllerConfig::store_mode(last_value, flash_mut).await;
                return;
            }
            //IF the motor is in manual mode the setpoing is set within this loop
            ButtonSignal::GoRight => {
                last_value.swap();
            }
            ButtonSignal::GoLeft => {
                last_value.swap();
            }
            _ => (),
        }
    }
}
