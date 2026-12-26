#![no_std]
#![no_main]

use cortex_m_rt::entry;
use defmt::*;
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_executor::{InterruptExecutor, Spawner};
use embassy_rp::gpio::{Input, Output};
use embassy_rp::interrupt;
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::pac::interrupt as pac_interrupt;
use embassy_time::{Duration, Timer};
use hv_moto_coto::button::button_runner;
use hv_moto_coto::display::display_runner;
use hv_moto_coto::motor::run_motor;
use hv_moto_coto::safety::be_safe;
use hv_moto_coto::{adc_runner, mesa};
use static_cell::StaticCell;
use {defmt_rtt as _, panic_probe as _};

use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};

use hv_moto_coto::bus_init::{flash_init, i2c_init, spi_init};
use hv_moto_coto::speed_sense::run_hall;

// 1. Define the static executors
static EXECUTOR_HIGH: InterruptExecutor = InterruptExecutor::new();
static EXECUTOR_LOW: StaticCell<embassy_rp::executor::Executor> = StaticCell::new();

// 2. Bind the software interrupt handler for the high-priority executor
#[interrupt]
unsafe fn SWI_IRQ_0() {
    EXECUTOR_HIGH.on_interrupt()
}

#[embassy_executor::task]
async fn high_prio_task() {
    loop {
        // Preempts low_prio_task whenever woken
        info!("High priority tick");
        Timer::after(Duration::from_millis(10)).await;
    }
}

#[embassy_executor::task]
async fn low_prio_task() {
    loop {
        info!("Low priority background work");
        Timer::after(Duration::from_millis(500)).await;
    }
}

#[entry]
fn main() -> ! {
    let _p = embassy_rp::init(Default::default());
}

#[entry]
async fn main(spawner: Spawner) {
    // Initialize RP2350 peripherals/i2c/spi
    let p = embassy_rp::init(Default::default());

    //Initialize some of the shared peripheral stuff
    let _spi_bus = spi_init(p.SPI1, p.PIN_11, p.PIN_12, p.PIN_10, p.DMA_CH1, p.DMA_CH0);
    let i2c_bus = i2c_init(p.I2C1, p.PIN_18, p.PIN_19);
    let knob_i2c = I2cDevice::new(i2c_bus);
    let disp_i2c = I2cDevice::new(i2c_bus);
    let flash_p = flash_init(p.FLASH, p.DMA_CH2);

    //IMPORTANT: -- Layout screwup means all these pins need to be useless inputs --IMPORTANT
    let _gp16 = Input::new(p.PIN_16, embassy_rp::gpio::Pull::None);
    let _gp17 = Input::new(p.PIN_17, embassy_rp::gpio::Pull::None);
    let _gp21 = Input::new(p.PIN_21, embassy_rp::gpio::Pull::None);
    let _gp22 = Input::new(p.PIN_22, embassy_rp::gpio::Pull::None);
    //IMPORTANT:

    //Setup gpio 8 to be the debug pin, take advantage of embassy to init then forget
    let debug_pin = Output::new(p.PIN_8, embassy_rp::gpio::Level::Low);
    core::mem::forget(debug_pin); // Keeps pin configured, avoids ownership headaches

    //Initialize int driven mutexes and pwm peripherals
    let pre_chg_fet_gpio = Output::new(p.PIN_20, embassy_rp::gpio::Level::Low);
    let dr_en = Output::new(p.PIN_1, embassy_rp::gpio::Level::Low);

    //init mutexes
    hv_moto_coto::i_am_speed::PRE_CHG_FET.lock(|cell| *cell.borrow_mut() = Some(pre_chg_fet_gpio));
    hv_moto_coto::i_am_speed::DR_EN.lock(|cell| *cell.borrow_mut() = Some(dr_en));
    hv_moto_coto::i_am_speed::PWM_COMMAND.lock(|cell| *cell.borrow_mut() = 0f32);

    //pwm hardware init
    let (_left, _right) =
        pwm_hard_init(pwm_p_a, dir_p_b, pwm_p_b, dir_p_a, pwm_slice_1, pwm_slice_7);

    // Configure and start the HIGH priority executor FIRST.
    // On Cortex-M33 (RP2350), lower priority numbers = higher urgency (P0 > P1 > ... > P15).
    // IMPORTANT: You MUST set the priority BEFORE calling `.start()` and NOT unmask it manually.
    pac_interrupt::SWI_IRQ_0.set_priority(Priority::P3);
    let high_spawner = EXECUTOR_HIGH.start(pac_interrupt::SWI_IRQ_0);
    let _ = high_spawner.spawn(
        hv_moto_coto::pwm_top_level::pwm_init_and_listen(
            p.PIN_2,
            p.PIN_3,
            p.PIN_14,
            p.PIN_15,
            p.PWM_SLICE1,
            p.PWM_SLICE7,
        )
        .unwrap(),
    );
    let _ = high_spawner.spawn(run_motor(flash_p).unwrap());
    let _ = high_spawner.spawn(be_safe(p.PIN_9, p.PIN_1, p.PIN_20).unwrap());
    let _ = high_spawner.spawn(run_hall(p.PIN_6.into(), flash_p).unwrap());

    //Start the LOW priority executor in thread mode (never returns)
    let low_executor = EXECUTOR_LOW.init(embassy_rp::executor::Executor::new());
    low_executor.run(|low_spawner: Spawner| {
        let _ = low_spawner.spawn(mesa::read_mesa_dir(p.PIN_0).unwrap());
        let _ = low_spawner.spawn(button_runner(knob_i2c).unwrap());
        let _ = low_spawner.spawn(display_runner(disp_i2c, flash_p).unwrap());
    });

    // let _ = spawner.spawn(adc_runner::adc_runner(p.PIN_28, p.PIN_27, p.ADC, flash_p).unwrap());
    // let _ = spawner.spawn(are_we_safe(p.PIN_20, flash_p).unwrap());
    loop {
        // info!("LED ON");
        Timer::after(Duration::from_millis(1000)).await;
        // led.set_low();
        Timer::after(Duration::from_millis(1000)).await;
    }
}
