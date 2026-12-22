// Main entry point for Auralis OS
#![no_std]

use core::panic::PanicInfo;
use core::fmt::Write;

// A simple console writer struct for no_std environments.
// Implements core::fmt::Write for use with core::fmt::write! and similar.
// Output is currently discarded; in a real kernel this would write to UART.
struct ConsoleWriter;

impl Write for ConsoleWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // Discard output for now — in a real kernel, this would write
        // to UART/serial hardware (COM1 port 0x3F8) or another console device.
        // The write_str method is called by core::fmt::write! and similar macros.
        // For now, we just accept the string without producing observable output.
        for _c in s.chars() {
            // Output discarded — will be replaced with real UART output later
        }
        Ok(())
    }
}

/// Kernel entry point — called by the bootloader / QEMU
///
/// # Safety
/// This function is the kernel entry point. It is called by the bootloader
/// (Multiboot2 or UEFI) after the kernel is loaded. The bootloader may provide
/// a boot information structure with memory map, but in its absence the kernel
/// will use a minimal default configuration.
#[no_mangle]
pub extern "C" fn _start() -> ! {
    // Print initialization message using our writer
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
    // Print the panic message — info.message() returns PanicMessage directly
    // as_str() returns Option<&str>, so we use expect with a descriptive message
    let _ = ConsoleWriter.write_str(
        info.message().as_str().expect("Kernel panic with no message string")
    );
    // Print newline
    let _ = ConsoleWriter.write_str("\n");
    // Loop forever
    loop {
        core::hint::spin_loop();
    }
}
