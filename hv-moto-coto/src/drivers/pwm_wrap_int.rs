//! This module is responsible for the pwm_wrap_int and what it is doing each cycle

use core::cell::{RefCell, UnsafeCell};

//Where we want to keep all the super fast stuff
use embassy_sync::blocking_mutex::{raw::CriticalSectionRawMutex, Mutex};
use rp_pac::interrupt;

use crate::{
    app::high_priority::{
        controller::{
            runner::ControllerRunner,
            superstate::{ControllerEvent, ControllerState},
        },
        pre_charge::runner::PreChargeRunner,
    },
    drivers::{
        dbg_pin::debug_high,
        pwm_wrap_int::{
            adc_reader::{adc_read, adc_to_hv, adc_to_i},
            pwm_drive::Direction,
        },
    },
    I_WATCH, PWM_RANGE, V_WATCH,
};

pub mod adc_reader;
pub mod pid;
pub mod pwm_drive;
pub mod safety_checks;

// ****************************************************************************************************************************************************
// ## MUTABLE STATICS
// ****************************************************************************************************************************************************
//
/// Wrapper to place an ISR-only state machine in `static`.
///
/// # Safety
/// Must only be initialized once before `PWM_IRQ_WRAP_0` is unmasked, and
/// mutated exclusively from `PWM_IRQ_WRAP_0` (never re-entered on the same core).
struct TSlot<T>(UnsafeCell<Option<T>>);
unsafe impl<T> Sync for TSlot<T> {}

// ****************************************************************************************************************************************************
// # GLOBAL VARIABLES
// ****************************************************************************************************************************************************
/// Mutex that directly controls the direction in the h bridge
pub static DIR_COMMAND: Mutex<CriticalSectionRawMutex, RefCell<Direction>> =
    Mutex::new(RefCell::new(Direction::Forward));

/// Minimum pwm percent to get a full ADC read in
pub static MIN_PWM_PCT: f32 = (2.5 / 100.0) * PWM_RANGE;

// ****************************************************************************************************************************************************
// # LOCAL VARIABLES
// ****************************************************************************************************************************************************
//
/// Local static mut of `ControllerRunner`, allowing us to have a struct contained within the `PWM_IRQ_WRAP_0` without the overhead of accessing
/// a mutex every int cycle
static CONTROLLER_SLOT: TSlot<ControllerRunner> = TSlot(UnsafeCell::new(None));

/// Local static mut of `PreChargeCircuit`, allowing us to have a struct contained within the `PWM_IRQ_WRAP_0` without the overhead of accessing
/// a mutex every int cycle
static PRE_CHARGE_SLOT: TSlot<PreChargeRunner> = TSlot(UnsafeCell::new(None));

// ****************************************************************************************************************************************************
// # INTERRUPT DEFINITION
// ****************************************************************************************************************************************************
/// This function represents the register write methods of reading the adc pins, where we call a `ADC.cs()`
/// This interrupt is the main driver for this super fast stuff, basically interrupt tells different blocking
/// functions what to do at a P0 (highest priority) so they run in front of any of the executor stuff
///
/// The PWM_IRQ_WRAP_0 interrupt is setup in the pwm_drive module ->  `pwm_hard_init(...)` which is called in main
/// consuming the pwm peripherals
///
/// This interrupt and when it fires is described in higher detail in the [documentation](https://pip-assets.raspberrypi.com/categories/1214-rp2350/documents/RP-008373-DS-3-rp2350-datasheet.pdf#page=1008)
#[interrupt]
fn PWM_IRQ_WRAP_0() {
    debug_high(8); //Monitor on scope time to read adc to time to react in the pid loop

    // SAFETY: These structs can only live here in the interrupt
    let pre_charge_runner = unsafe { &mut *PRE_CHARGE_SLOT.0.get() };
    let controller_runner = unsafe { &mut *CONTROLLER_SLOT.0.get() };

    // Read high priority adcs
    // Current Sense
    let adc_i_cnt = adc_read(adc_reader::AdcCh::Current);
    let raw_current = adc_to_i(adc_i_cnt);

    // Voltage sense
    let adc_v_cnt = adc_read(adc_reader::AdcCh::HighVoltage);
    let raw_hv = adc_to_hv(adc_v_cnt);

    if let Some(cr) = controller_runner {
        let cur_instr = cr.get_inst();
        // Handle the pre charge HSM if the controller is asking
        if let Some(c_instr) = cur_instr.pre_charge_inst {
            if let Some(pcr) = pre_charge_runner {
                let pre_chg_state = pcr.step(c_instr, raw_hv);
                cr.step(ControllerEvent::PreCharge(pre_chg_state));
            }
        }
    }

    // Update raw data for display
    I_WATCH.sender().send(raw_current);
    V_WATCH.sender().send(raw_hv);

    // Reset the interrupt -- r in int'r'
    rp_pac::PWM.intr().write(|w| w.set_ch1(true));
}

// ****************************************************************************************************************************************************
// # PUBLIC FUNCTIONS
// ****************************************************************************************************************************************************
//
/// How we intialize the `PRE_CHARGE_SLOT` with the peripherals taken in main.
/// if this is called more than once, `debug_assert` will panic
pub fn init_pre_charge_slot(circuit: PreChargeRunner) {
    // SAFETY: Called once in `main` before `PWM_IRQ_WRAP_0` is unmasked;
    // no concurrent ISR or Core 1 access exists at this point.
    unsafe {
        let slot = &mut *PRE_CHARGE_SLOT.0.get();
        debug_assert!(slot.is_none(), "PRE_CHARGE_SLOT initialized more than once");
        *slot = Some(circuit);
    }
}

/// How we intialize the `CONTROLLER_SLOT` with the peripherals taken in main.
/// if this is called more than once, `debug_assert` will panic
pub fn init_controller_slot(runner: ControllerRunner) {
    // SAFETY: Called once in `main` before `PWM_IRQ_WRAP_0` is unmasked;
    // no concurrent ISR or Core 1 access exists at this point.
    unsafe {
        let slot = &mut *CONTROLLER_SLOT.0.get();
        debug_assert!(slot.is_none(), "CONTROLLER_SLOT initialized more than once");
        *slot = Some(runner);
    }
}
