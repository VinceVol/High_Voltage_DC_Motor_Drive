use core::{cell::RefCell, sync::atomic::AtomicU16};

//High speed safety checks
use defmt::Format;
use embassy_sync::{
    blocking_mutex::{raw::CriticalSectionRawMutex, Mutex},
    watch::Watch,
};
use embassy_time::Instant;

use crate::pwm_wrap_int::{
    pwm_drive::{h_bridge_dis_all, h_bridge_set_duty},
    *,
};

//state watch used for top level tasks like displaying the err state if there is one
pub static STATE_WATCH: Watch<CriticalSectionRawMutex, ControllerState, 5> = Watch::new();

//Controller state saved in a blocking mutex such that isrs can use it and disable everything if needed
// const instead of static as we only want to access it through mutate & read methods
const CONT_STATE: Mutex<CriticalSectionRawMutex, RefCell<ControllerState>> =
    Mutex::new(RefCell::new(ControllerState::PreCharge));

#[derive(Clone, PartialEq)]
pub enum ControllerState {
    PreCharge,
    NormalOp(Direction),
    NG(ControllerError),
}

impl ControllerState {
    fn startup() -> Self {
        //disable eveything on startup
        PRE_CHG_FET_GPO.lock(|cell| cell.borrow_mut().as_mut().unwrap().set_low()); //Go through pre charge resistor
        DR_EN_GPO.lock(|cell| cell.borrow_mut().as_mut().unwrap().set_low()); //disable gate drives
        h_bridge_dis_all(); //turn pwm fully off

        //Run the precharge fn
        // TODO

        //Update top level and return
        STATE_WATCH.sender().send(ControllerState::PreCharge); //let top level know state
        ControllerState::PreCharge
    }
    fn set_normal(&mut self) {
        if *self == ControllerState::PreCharge {
            PRE_CHG_FET_GPO.lock(|cell| cell.borrow_mut().as_mut().unwrap().set_high()); //bypass pre charge resistor
            DR_EN_GPO.lock(|cell| cell.borrow_mut().as_mut().unwrap().set_high()); //enable gate drives

            let cur_dir = DIR_COMMAND.lock(|cell| cell.borrow().clone());
            *self = ControllerState::NormalOp(cur_dir);
        }
    }
    fn trig_err(&mut self, error_state: ControllerError) {
        DR_EN_GPO.lock(|cell| cell.borrow_mut().as_mut().unwrap().set_low()); //disable gate drives
        h_bridge_dis_all(); //turn pwm fully off
        *self = ControllerState::NG(error_state);
    }
    fn update_pwm(self, new_pwm: f32) {
        if let ControllerState::NormalOp(dir) = self {
            h_bridge_set_duty(dir, new_pwm);
        }
    }
    pub fn mutate<R>(f: impl FnOnce(&mut Self) -> R) -> R {
        CONT_STATE.lock(|cell| f(&mut cell.borrow_mut()))
    }
    pub fn read<R>(f: impl FnOnce(&Self) -> R) -> R {
        CONT_STATE.lock(|cell| f(&cell.borrow()))
    }
}

#[derive(Clone, Copy, Format, PartialEq, Eq)]
pub enum ControllerError {
    CurrentOOR,     //Current out of preset range
    VoltageOOR,     //Voltage out of preset range
    Stall,          //If current is high and we stop rotating
    HallError,      //If we stop hearing back from the hall
    PreChargeError, //if the caps take too long to precharge
}

impl ControllerError {
    pub const fn as_msg(self) -> &'static str {
        match self {
            ControllerError::CurrentOOR => "CURR OOR",
            ControllerError::VoltageOOR => "VOLT OOR",
            ControllerError::Stall => "MOTOR STALL",
            ControllerError::HallError => "HALL FAULT",
            ControllerError::PreChargeError => "PRECHARGE ERR",
        }
    }
}

const UNDER_VOLT: f32 = 150f32;
const OVER_VOLT: f32 = 170f32;

#[inline]
pub fn check_high_volt(high_volt: f32) {
    if high_volt > UNDER_VOLT || high_volt < OVER_VOLT {
        ControllerState::mutate(|state| state.trig_err(ControllerError::VoltageOOR))
    }
}

const TIME_STARTED: Mutex<CriticalSectionRawMutex, RefCell<Option<Instant>>> =
    Mutex::new(RefCell::new(None));

const CNT_IN_CLEAR: AtomicU16 = AtomicU16::new(0); //Keep track of number of values clearing hv precharge
const TIME_PRE_CHG_PANIC_MS: u64 = 500;
const PRE_CHG_CNT_TO_PASS: u16 = 1000;

#[inline]
pub fn check_precharge(high_volt: f32) {
    //Check if the timer for the precharge has been started, if not start it
    TIME_STARTED.lock(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.is_none() {
            *guard = Some(Instant::now());
        }
    });

    //If the precharge takes too long throw an error
    if TIME_STARTED.lock(|cell| cell.borrow().unwrap().elapsed().as_millis().clone())
        > TIME_PRE_CHG_PANIC_MS
    {
        ControllerState::mutate(|state| state.trig_err(ControllerError::PreChargeError))
    }

    //Cnt based pre charge checks -- avoids blocking delays
    //Each time the caps are above the set threshold, add to the CNT_IN_CLEAR
    if high_volt > UNDER_VOLT {
        CNT_IN_CLEAR.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }

    //If the cnt passes another set threshold then set the controller state to normal
    if CNT_IN_CLEAR.load(core::sync::atomic::Ordering::Relaxed) > PRE_CHG_CNT_TO_PASS {
        ControllerState::mutate(|state| state.set_normal())
    }
}

const OVER_I: f32 = 15f32;

#[inline]
pub fn check_current(i_read: f32) {
    if i_read > OVER_I {
        ControllerState::mutate(|state| state.trig_err(ControllerError::CurrentOOR))
    }
}
