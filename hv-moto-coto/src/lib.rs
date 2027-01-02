#![no_std]
// #![deny(missing_docs)]
#![warn(missing_docs)]
#![warn(clippy::missing_docs_in_private_items)]

use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, signal::Signal, watch::Watch,
};

use crate::app::low_priority::button::ButtonSignal;

// ****************************************************************************************************************************************************
// # MODULES
// ****************************************************************************************************************************************************
pub mod drivers {
    //! **High priority items running at the hardware level**
    //!
    //! # Priority 1 -- Hall Sensor
    //! The hall sensor/ rpm readout is the number one priority and can be done through the **TODO INT**.
    //! I believe the goal here will be to write the last gap in rising or falling edges on the hall readout
    //! to DMA to be interpreted in the `pwm_wrap_int`
    //!
    //! # Priority 2 -- Current Sense & PWM Loop
    //! Driven by the main high speed frequency setting `PWM_FREQ` and triggering at each pwm wrap, this
    //! line item is contained in the `pwm_wrap_int` module. At a high level this module is responsible for the following
    //! tasks:
    //!    1. Reading the ADC pins
    //!    2. Doing safety checks on ADC readings
    //!    3. Owning the precharge circuit
    //!    4. Owning PWM operation -- duty cycle -- dead time -- shut down
    //!
    pub mod dbg_pin;
    pub mod pwm_wrap_int;
}

pub mod app {
    //! Every module not operating at the hardware level lives here.
    //! The exception to *not operating at the hardware level* lies with hardware control that's abstracted
    //! through embassy.
    //!
    //! # Example
    //! ```
    //! let pre_charge_gpio = Output::new(p.PIN_20, embassy_rp::gpio::Level::Low);
    //! pre_charge_gpio.set_high();
    //! ```
    //! `.set_high()` is an embassy abstracted function and it is not necessary for its use to
    //! dictate that the module should live in `drivers` even though it's doing things to hardware
    //!
    pub mod high_priority {
        //! **High priority modules running at high speed but not directly controlling hardware**
        //!
        //! # Controller
        //! The heart of it all! The controller module owns the overarching controller superstate in which every
        //! other operation basis itself on
        //!
        //! # Pre-Charge Circuit
        //! This module is responsible for telling the controller the `PreChargeState` and not allowing the board
        //! to blow itself
        pub mod controller {
            //! Controller module split by runner and superstate for testability
            pub mod runner;
            pub mod superstate;
        }
        pub mod pre_charge {
            //! pre_charge module split by runner and hsm for testability
            pub mod hsm;
            pub mod runner;
        }
    }
    pub mod low_priority {
        //! **Low priority items running on an embassy executor**
        //!
        //! # I2C Bus
        //! Setup to run asynchronously -- coinciding with the embassy executor -- the i2c bus
        //! holds the `button` and `display` modules whilst being initialized by the `bus_init` module.
        //!
        //! ## Display
        //! The display itself is a ssd1306 and uses the `manual_tune` module as an aid for going through
        //! the tuning parameters of the motor. The `display` module itself contains all the methods that
        //! create a cruddy GUI for the motor controller.
        //!
        //! # The Flash
        //! The flash is being written and read in the `saved_param` module
        //!
        //! # Mesa
        //! The `mesa` module holes all things related to communicating with *Linux CNC* or other controllers
        //! through:
        //!   1. GPIO for direction
        //!   2. ADC for speed setpoint
        //!
        pub mod bus_init;
        pub mod button;
        // pub mod mesa;
        // pub mod display;
        // pub mod manual_tune;
        // pub mod saved_param;
    }
}

// ****************************************************************************************************************************************************
// # GLOBAL VARIABLES
// ****************************************************************************************************************************************************
// TODO: All these global variables need lots of cleaning up that i'll do in future revisions
//
pub static PWM_FREQ: u64 = 5000; //5KHZ -- The main overarching speed setting for everything
pub static PWM_RANGE: f32 = 100.0; //100 = fully on || 0 = fully off
pub static PWM_DEAD_TIME_NS: f32 = 2000f32; //rising and falling edge dead time

// pub static DIR_REQ_SIG: Signal<CriticalSectionRawMutex, Direction> = Signal::new(); //Voltage Readout of caps
pub static RPM_REF_RATE_MS: u64 = 1;
// pub static MOT_RUN_MODE: Signal<CriticalSectionRawMutex, MotorRunMode> = Signal::new(); //Switch between RPM/Current/pwm modes of the main motor loop
pub static NEW_CONT_PARA: Signal<CriticalSectionRawMutex, bool> = Signal::new(); //Let the main loop know whetehr or not to update the ki,kp for current and rpm loops

//Rpms coms
// pub mod speed_sense;
pub static RPM_BFR_DIR_SWTCH: u16 = 100;
pub static HALL_CNT: usize = 4; //how many samples needed for rpm feedback
pub static CURR_DRAW_THRESH_FOR_ZERO: f32 = 0.02; //The current draw at which we say with some confidence motor is off
pub static RPM_RAW_WATCH: Watch<CriticalSectionRawMutex, u16, 100> = Watch::new(); //The real rpm uploads here
                                                                                   //HIGH SPEED | HIGH PRIORITY -----------------------------------------------------------
pub static PWM_WATCH: Watch<CriticalSectionRawMutex, f32, 5> = Watch::new(); //The pwm setpoint the rest of the program is requesting

//button -- reading the rotary encoder and sending that information to the rest of the program
// the rotary encoder also includes a clickable button, hence the name
pub static BUTTON_SIGNAL: Signal<CriticalSectionRawMutex, ButtonSignal> = Signal::new();

//Direction coms
// pub static DIR_WATCH: Watch<CriticalSectionRawMutex, Direction, 5> = Watch::new(); //The direction set by the motor loop for others to act on

//Safety Coms
// pub static SAFETY_WATCH: Watch<CriticalSectionRawMutex, ControllerCond, 5> = Watch::new(); //low speed coms on errors

//--------------------------------------------------------------------------
// Current sense TMCS1126B4
pub static I_WATCH: Watch<CriticalSectionRawMutex, f32, 10> = Watch::new(); //Current Sense
pub static I_CORR_OFF: Mutex<CriticalSectionRawMutex, f32> = Mutex::new(1650f32); //Current offset from zero in the current sense loop. Calibrate when motor off
pub static I_DEL_MS: u64 = 50; //how often should we even check the current
pub static I_INTR: Signal<CriticalSectionRawMutex, u16> = Signal::new();
pub static V_REF_RATE_US: u64 = (200 * 1000000) / PWM_FREQ;

//Voltage sense -- AMC1311BDWVR
pub static V_WATCH: Watch<CriticalSectionRawMutex, f32, 5> = Watch::new(); //Voltage Readout of caps
pub static V_CORR_NUM: f32 = 683f32; //Correction factor for the voltage sense/ tune on bench
pub static V_CORR_OFF: f32 = -300f32; //Votlage offset from zero in the current sense loop

//Mesa coms -- communications from either a mesa board or user buttons (CNC or manual machine)
pub static CHANGE_THRESHOLD: i16 = 150; //Assuming the voltage output is imperfect out of the mesa, what's the threshold
pub static MESA_MON_DEL_MS: u64 = 50; //how often should we even check the mesa board outputs

//FLASH --------------------------------------------------------------------
//We created the variable CONFIG_START in the memory.x file to call out the memory location of the PID config
// its unsafe as we're telling rust to trust that CONFIG_START exists
unsafe extern "C" {
    static CONFIG_START: u32;
}
pub static FLASH_MUT_SIZE: usize = 2048 * 1024; //The allocated space for all saved variables
                                                // pub mod saved_param; //module to save all the configuration information for the controller

//Autotune -- Want to use a lookup table to get close to the requested speed and obviously tune the PID perameters to prevent oscillations but promote fast response
// pub mod autotune;
pub static PWM_OVERRIDE: Watch<CriticalSectionRawMutex, bool, 5> = Watch::new(); //tells mesa loop to stop requesting direction and rpm
pub static FLOOR_TBL_CNT: usize = 24; //Number of items in the floor lookup table for pwm to rpm
pub static PI_TBL_CNT: usize = 3; //Number of items in the PID lookup table
