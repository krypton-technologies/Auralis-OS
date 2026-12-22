// Main entry point for Auralis OS
#![no_std]

use core::panic::PanicInfo;

/// Kernel entry point — called by the bootloader / QEMU
#[no_mangle]
pub extern "C" fn _start() -> ! {
    kernel_main()
}

/// Main kernel code — initializes and halts
fn kernel_main() -> ! {
    // Print to QEMU serial output
    core::print!("Auralis OS kernel initializing...\n");

    // Main loop — halt the CPU
    loop {
        core::hint::spin_loop();
    }
}

/// Panic handler — called if the kernel panics
#[panic_handler]
fn panic_handler(info: &PanicInfo) -> ! {
    core::print!("Kernel panic: {}\n", info);
    loop {
        core::hint::spin_loop();
    }
}