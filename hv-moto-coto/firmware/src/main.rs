#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_rp::gpio::{Input, Output};
use hv_moto_coto::button::button_runner;
use hv_moto_coto::display::display_runner;
use hv_moto_coto::manual_tune::{run_i_pid, run_rpm_pid, ManTuneSig, MAN_TUNE_WATCH};
use hv_moto_coto::motor::run_motor;
use hv_moto_coto::safety::{are_we_safe, be_safe};
use hv_moto_coto::{adc_runner, mesa, DIR_REQ_SIG, DIR_WATCH, PWM_RANGE, PWM_WATCH};
use panic_probe as _;

use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};

use hv_moto_coto::bus_init::{flash_init, i2c_init, spi_init};
use hv_moto_coto::speed_sense::run_hall;

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    // Initialize RP2350 peripherals/i2c/spi
    let p = embassy_rp::init(Default::default());
    let _spi_bus = spi_init(p.SPI1, p.PIN_11, p.PIN_12, p.PIN_10, p.DMA_CH1, p.DMA_CH0);
    info!("SPI initialized on RP2350!");
    let i2c_bus = i2c_init(p.I2C1, p.PIN_18, p.PIN_19);
    let knob_i2c = I2cDevice::new(i2c_bus);
    let disp_i2c = I2cDevice::new(i2c_bus);
    info!("I2C initialized on RP2350!");
    let flash_p = flash_init(p.FLASH, p.DMA_CH2);

    //IMPORTANT -- Layout screwup means all these pins need to be useless inputs --IMPORTANT
    let _gp16 = Input::new(p.PIN_16, embassy_rp::gpio::Pull::None);
    let _gp17 = Input::new(p.PIN_17, embassy_rp::gpio::Pull::None);
    let _gp21 = Input::new(p.PIN_21, embassy_rp::gpio::Pull::None);
    let _gp22 = Input::new(p.PIN_22, embassy_rp::gpio::Pull::None);
    //IMPORTANT

    let debug_pin = Output::new(p.PIN_8, embassy_rp::gpio::Level::Low);
    core::mem::forget(debug_pin); // Keeps pin configured, avoids ownership headaches

    let _ = spawner.spawn(run_hall(p.PIN_6.into(), flash_p).unwrap());
    info!("Hall sense initiated");
    let _ = spawner.spawn(adc_runner::adc_runner(p.PIN_28, p.PIN_27, p.ADC, flash_p).unwrap());
    info!("adc runner initiated");
    let _ = spawner.spawn(be_safe(p.PIN_9, p.PIN_1).unwrap());
    info!("Spawned safety loop");
    let _ = spawner.spawn(are_we_safe(p.PIN_20, flash_p).unwrap());
    info!("Spawned second safety loop");
    let _ = spawner.spawn(mesa::read_mesa_dir(p.PIN_0).unwrap());
    info!("mesa read direction pin initiated");
    let _ = spawner.spawn(
        hv_moto_coto::pwm::run_pwm(
            p.PIN_2,
            p.PIN_3,
            p.PIN_14,
            p.PIN_15,
            p.PWM_SLICE1,
            p.PWM_SLICE7,
        )
        .unwrap(),
    );
    let _ = spawner.spawn(run_motor(flash_p).unwrap());

    let _ = spawner.spawn(button_runner(knob_i2c).unwrap());
    let _ = spawner.spawn(display_runner(disp_i2c, flash_p).unwrap());

    //Start up the manual tune loops that wait for signals
    MAN_TUNE_WATCH.sender().send(ManTuneSig::StandBy);
    let _ = spawner.spawn(run_i_pid(flash_p).unwrap());
    let _ = spawner.spawn(run_rpm_pid(flash_p).unwrap());

    // let mut pwm_freq = 10f32;

    loop {
        // info!("LED ON");
        // led.set_high();
        // if pwm_freq < PWM_RANGE {
        //     ();
        //     // pwm_freq += 5.0;
        // } else {
        //     pwm_freq = 0f32;
        // }

        // PWM_WATCH.sender().send(pwm_freq);
        Timer::after(Duration::from_millis(1000)).await;

        // info!("LED OFF");
        // led.set_low();
        Timer::after(Duration::from_millis(1000)).await;
    }
}
