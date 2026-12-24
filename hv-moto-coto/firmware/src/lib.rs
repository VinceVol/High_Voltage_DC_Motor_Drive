#![no_std]
// #![warn(missing_docs)]

use core::sync::atomic::{AtomicU16, AtomicU32};

use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex, signal::Signal, watch::Watch,
};

use crate::{
    button::ButtonSignal, motor::MotorRunMode, pwm_low_level::Direction,
    safety_top_level::ControllerCond,
};

//debug pin is how we can inline switch the gpio 8 pin on and off. Nicer to consolodate to a mod
pub mod dbg_pin;

//HIGH SPEED | HIGH PRIORITY -----------------------------------------------------------
//Everything in here is interrupt driven and based on the pwm frequency
//
//Interrupt driven main loop
pub mod i_am_speed;
//PWM -- The faster half of the pwm firmware where  the main interrupt setting the pace gets fired
pub mod pwm_low_level; //In charge of interrupts, software dead time which pins to use given a direction
pub static PWM_FREQ: u64 = 5000; //5KHZ -- The main overarching speed setting for everything
pub static PWM_RANGE: f32 = 100.0; //100 = fully on || 0 = fully off
pub static PWM_DEAD_TIME_NS: f32 = 2000f32; //rising and falling edge dead time

//motor loop driven by req signals
pub mod motor;
//AUTO MODE -- TRUE
// Read the voltage readout from the mesa pin
//
// MAN MODE -- FALSE
// Use the knob to change setpoints
pub static DIR_REQ_SIG: Signal<CriticalSectionRawMutex, Direction> = Signal::new(); //Voltage Readout of caps
pub static RPM_REF_RATE_MS: u64 = 1;
pub static MOT_RUN_MODE: Signal<CriticalSectionRawMutex, MotorRunMode> = Signal::new(); //Switch between RPM/Current/pwm modes of the main motor loop
pub static NEW_CONT_PARA: Signal<CriticalSectionRawMutex, bool> = Signal::new(); //Let the main loop know whetehr or not to update the ki,kp for current and rpm loops

//Rpms coms
pub mod speed_sense;
pub static RPM_BFR_DIR_SWTCH: u16 = 100;
pub static HALL_CNT: usize = 4; //how many samples needed for rpm feedback
pub static CURR_DRAW_THRESH_FOR_ZERO: f32 = 0.02; //The current draw at which we say with some confidence motor is off
pub static RPM_RAW_WATCH: Watch<CriticalSectionRawMutex, u16, 100> = Watch::new(); //The real rpm uploads here
                                                                                   //HIGH SPEED | HIGH PRIORITY -----------------------------------------------------------

//MED SPEED | HIGH PRIORITY
//Also important but happening over embassy exector -- safety checks mainly
//
//The slower half of the pwm firmware that runs on the executor
pub mod pwm_top_level; //In charge of communicating low speed setpoint changes to the pwm_low_level
pub static PWM_WATCH: Watch<CriticalSectionRawMutex, f32, 5> = Watch::new(); //The pwm setpoint the rest of the program is requesting

//LOW SPEED | LOW PRIORITY
//Embassy executor driven -- i2c communications and other input changes from mesa
pub mod bus_init;

//DISPLAY -- Self explanatory, want to know the rpm readout and be able to change settings on the fly
pub mod display;

//button -- reading the rotary encoder and sending that information to the rest of the program
// the rotary encoder also includes a clickable button, hence the name
pub mod button;
pub static BUTTON_SIGNAL: Signal<CriticalSectionRawMutex, ButtonSignal> = Signal::new();

//Direction coms
pub static DIR_WATCH: Watch<CriticalSectionRawMutex, Direction, 5> = Watch::new(); //The direction set by the motor loop for others to act on

//Safety Coms
pub mod safety_top_level;
pub static SAFETY_WATCH: Watch<CriticalSectionRawMutex, ControllerCond, 5> = Watch::new(); //low speed coms on errors

//--------------------------------------------------------------------------
//ADC Pins -- need to be checked together -- Current/Voltage/mesa stpt sense
pub mod adc_runner;
// Current sense TMCS1126B4
pub static I_WATCH: Watch<CriticalSectionRawMutex, f32, 10> = Watch::new(); //Current Sense
pub static I_CORR_OFF: Mutex<CriticalSectionRawMutex, f32> = Mutex::new(1650f32); //Current offset from zero in the current sense loop. Calibrate when motor off
pub static I_DEL_MS: u64 = 50; //how often should we even check the current
pub static I_INTR: Signal<CriticalSectionRawMutex, u16> = Signal::new();
pub mod roll_current;
pub static V_REF_RATE_US: u64 = (200 * 1000000) / PWM_FREQ;

//Voltage sense -- AMC1311BDWVR
pub static V_WATCH: Watch<CriticalSectionRawMutex, f32, 5> = Watch::new(); //Voltage Readout of caps
pub static V_CORR_NUM: f32 = 683f32; //Correction factor for the voltage sense/ tune on bench
pub static V_CORR_OFF: f32 = -300f32; //Votlage offset from zero in the current sense loop

//Mesa coms -- communications from either a mesa board or user buttons (CNC or manual machine)
pub mod mesa;
pub static CHANGE_THRESHOLD: i16 = 150; //Assuming the voltage output is imperfect out of the mesa, what's the threshold
pub static MESA_MON_DEL_MS: u64 = 50; //how often should we even check the mesa board outputs

//FLASH --------------------------------------------------------------------
//We created the variable CONFIG_START in the memory.x file to call out the memory location of the PID config
// its unsafe as we're telling rust to trust that CONFIG_START exists
unsafe extern "C" {
    static CONFIG_START: u32;
}
pub static FLASH_MUT_SIZE: usize = 2048 * 1024; //The allocated space for all saved variables
pub mod saved_param; //module to save all the configuration information for the controller

//Autotune -- Want to use a lookup table to get close to the requested speed and obviously tune the PID perameters to prevent oscillations but promote fast response
// pub mod autotune;
pub static PWM_OVERRIDE: Watch<CriticalSectionRawMutex, bool, 5> = Watch::new(); //tells mesa loop to stop requesting direction and rpm
pub static FLOOR_TBL_CNT: usize = 24; //Number of items in the floor lookup table for pwm to rpm
pub static PI_TBL_CNT: usize = 3; //Number of items in the PID lookup table
pub mod manual_tune; //The sequencing and display adjustments needed to walk user throguh a manual tune
