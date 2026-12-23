// Main entry point for Auralis OS
#![no_std]

use core::panic::PanicInfo;
use core::fmt::Write;

// A simple console writer for no_std environments.
// Output is currently discarded; in a real kernel this would write
// to UART/serial hardware (COM1 port 0x3F8).
struct ConsoleWriter;

impl Write for ConsoleWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // In a real kernel, this would write to UART/serial hardware.
        // For now, discard output (will be replaced with real UART later).
        for _c in s.chars() {
            // Output discarded — to be replaced with actual UART write
        }
        Ok(())
    }
}

/// Kernel entry point — called by the bootloader / QEMU
///
/// # Safety
/// This function is the kernel entry point. It is called by the bootloader
/// (Multiboot2 or UEFI) after the kernel is loaded.
#[no_mangle]
pub extern "C" fn _start() -> ! {
    // Print initialization message using our console writer
    let _ = ConsoleWriter.write_str("Auralis OS kernel initializing...\n");

    // Call the main kernel code
    kernel_main()
}

/// Main kernel code — initializes and halts
fn kernel_main() -> ! {
    // Print using our console writer
    let _ = ConsoleWriter.write_str("Auralis OS kernel active.\n");

    // Main loop — halt the CPU
    loop {
        core::hint::spin_loop();
    }
}

/// Panic handler — called if the kernel panics
#[panic_handler]
fn panic_handler(info: &PanicInfo) -> ! {
    // Print panic information
    let _ = ConsoleWriter.write_str("Kernel panic:\n");
    // Print the panic message
    if let Some(panic_msg) = info.message() {
        let _ = ConsoleWriter.write_str(panic_msg.as_str());
    }
    // Print newline
    let _ = ConsoleWriter.write_str("\n");
    // Loop forever
    loop {
        core::hint::spin_loop();
    }
}