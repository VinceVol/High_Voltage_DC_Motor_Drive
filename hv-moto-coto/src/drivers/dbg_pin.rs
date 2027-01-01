//! This module is purely for degugging real time speed by writing directly to the rp2350 representative gpio register
//! the bit needed to make the set gpio go high or low
//! # SET DEBUG PIN HIGH
//! ```
//! debug_high(8);
//! ````
//! # SET DEBUG PIN LOW
//! ```
//! debug_low(8);
//! ```

/// Define the SIO register base addresses as constants
const SIO_BASE: usize = 0xD000_0000;

///GPIO set Register start
const GPIO_OUT_SET: usize = SIO_BASE + 0x018;

///GPIO clear register start
const GPIO_OUT_CLR: usize = SIO_BASE + 0x020;

/// Set the `pin` high
#[inline(always)]
pub fn debug_high(pin: u32) {
    unsafe {
        // Writing a 1 to a bit in GPIO_OUT_SET forces that pin high instantly
        core::ptr::write_volatile(GPIO_OUT_SET as *mut u32, 1 << pin);
    }
}

/// Set the `pin` low
#[inline(always)]
pub fn debug_low(pin: u32) {
    unsafe {
        // Writing a 1 to a bit in GPIO_OUT_CLR forces that pin low instantly
        core::ptr::write_volatile(GPIO_OUT_CLR as *mut u32, 1 << pin);
    }
}
