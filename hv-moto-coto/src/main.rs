#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_rp::gpio::{Input, Output};
use hv_moto_coto::{
    app::high_priority::controller::runner::ControllerRunner,
    drivers::pwm_wrap_int::{
        init_controller_slot, init_pre_charge_slot, pre_charge::PreChargeCircuit,
    },
    drivers::pwm_wrap_int::{pwm_drive::pwm_hard_init, safety_checks::startup_controller},
    *,
};
use panic_probe as _;

use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};

use hv_moto_coto::app::low_priority::bus_init::{flash_init, i2c_init, spi_init};

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    // Initialize RP2350 peripherals/i2c/spi
    let p = embassy_rp::init(Default::default());
    let _spi_bus = spi_init(p.SPI1, p.PIN_11, p.PIN_12, p.PIN_10, p.DMA_CH1, p.DMA_CH0);
    let i2c_bus = i2c_init(p.I2C1, p.PIN_18, p.PIN_19);
    let knob_i2c = I2cDevice::new(i2c_bus);
    let disp_i2c = I2cDevice::new(i2c_bus);
    let flash_p = flash_init(p.FLASH, p.DMA_CH2);

    //IMPORTANT -- Layout screwup means all these pins need to be useless inputs --IMPORTANT
    let _gp16 = Input::new(p.PIN_16, embassy_rp::gpio::Pull::None);
    let _gp17 = Input::new(p.PIN_17, embassy_rp::gpio::Pull::None);
    let _gp21 = Input::new(p.PIN_21, embassy_rp::gpio::Pull::None);
    let _gp22 = Input::new(p.PIN_22, embassy_rp::gpio::Pull::None);
    //IMPORTANT

    let debug_pin = Output::new(p.PIN_8, embassy_rp::gpio::Level::Low);
    core::mem::forget(debug_pin); // Keeps pin configured, avoids ownership headaches

    //Initialize precharge
    // SAFETY: pre_charge_gpio must start low or we'll blow everything up
    let pre_charge_gpio = Output::new(p.PIN_20, embassy_rp::gpio::Level::Low);
    let pre_charge_circuit = PreChargeCircuit::init(pre_charge_gpio);
    init_pre_charge_slot(pre_charge_circuit);

    //Initialize controller
    // SAFETY: dr_en_gpio must start low or we'll blow everything up
    let dr_en_gpio = Output::new(p.PIN_1, embassy_rp::gpio::Level::Low);
    let controller_runner = ControllerRunner::init(dr_en_gpio);
    init_controller_slot(controller_runner);

    //Initialize pwm -- _left and _right need to live on so the embassy initialized
    // pwm objects dont get dropped
    let (_left, _right) = pwm_hard_init(
        p.PIN_2,
        p.PIN_3,
        p.PIN_14,
        p.PIN_15,
        p.PWM_SLICE1,
        p.PWM_SLICE7,
    );

    //With the mutexes and pwm initialized, startup the controller and it's safety checks
    startup_controller();

    // let _ = spawner.spawn(mesa::read_mesa_dir(p.PIN_0).unwrap());
    // let _ = spawner.spawn(button_runner(knob_i2c).unwrap());
    // let _ = spawner.spawn(display_runner(disp_i2c, flash_p).unwrap());

    loop {
        Timer::after(Duration::from_millis(1000)).await;
    }
}
