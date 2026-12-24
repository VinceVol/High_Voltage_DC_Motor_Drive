// --- 1. SET DEBUG PIN HIGH (GPIO 8) ---
// debug_high(8);
// --- 3. SET DEBUG PIN LOW (GPIO 8) ---
// debug_low(8);
// Define the SIO register base addresses as constants
const SIO_BASE: usize = 0xD000_0000;
const GPIO_OUT_SET: usize = SIO_BASE + 0x018;
const GPIO_OUT_CLR: usize = SIO_BASE + 0x020;

#[inline(always)]
pub fn debug_high(pin: u32) {
    unsafe {
        // Writing a 1 to a bit in GPIO_OUT_SET forces that pin high instantly
        core::ptr::write_volatile(GPIO_OUT_SET as *mut u32, 1 << pin);
    }
}

#[inline(always)]
pub fn debug_low(pin: u32) {
    unsafe {
        // Writing a 1 to a bit in GPIO_OUT_CLR forces that pin low instantly
        core::ptr::write_volatile(GPIO_OUT_CLR as *mut u32, 1 << pin);
    }
}
