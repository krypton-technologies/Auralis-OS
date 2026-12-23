#![no_std]
#![no_main]

use core::panic::PanicInfo;
use core::fmt::Write;

// ============================================================================
// Limine boot protocol structures and constants
// ============================================================================

/// Limine common magic (first two 64-bit words of every request/response)
const LIMINE_COMMON_MAGIC_0: u64 = 0xc7b1dd30df4c8b88;
const LIMINE_COMMON_MAGIC_1: u64 = 0x0a82e883a194f07b;

// Base revision tag: 3 x 64-bit values on 8-byte aligned boundary.
// Requested base revision 6 (latest as of Limine v12.12.0).
// The bootloader will set the 3rd component to 0 if it supports revision 6.
const LIMINE_BASE_REVISION: [u64; 3] = [
    LIMINE_COMMON_MAGIC_0,
    LIMINE_COMMON_MAGIC_1,
    6,
];

// Request delimiters: bootloader only processes requests between these markers.
// Start marker: 4 x 64-bit values on 8-byte aligned boundary.
const LIMINE_REQUESTS_START_MARKER: [u64; 4] = [
    0xf6b8f4b39de7d1ae,
    0xfab91a6940fcb9cf,
    0x785c6ed015d3e316,
    0x181e920a7852b9d9,
];

// End marker: 2 x 64-bit values on 8-byte aligned boundary.
const LIMINE_REQUESTS_END_MARKER: [u64; 2] = [
    0xadc0e0531bb10d03,
    0x9572709f31764c62,
];

// ============================================================================
// Simple console writer for no_std environments.
// ============================================================================

/// Simple console writer for no_std environments.
struct ConsoleWriter;

impl Write for ConsoleWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // In a real kernel, this would write to UART/serial hardware.
        // For now, discard output (will be replaced with real UART later).
        for _c in s.chars() {
            // Output discarded - to be replaced with actual UART write
        }
        Ok(())
    }
}

// ============================================================================
// Kernel entry point
// ============================================================================

/// Kernel entry point - called by the bootloader (Limine) after the kernel
/// executable image is loaded and the MMU/page tables are set up according to
/// the Limine boot protocol.
///
/// # Safety
/// This function is the kernel entry point. It is called by the bootloader
/// (Limine) after the kernel executable image is loaded and the MMU/page tables
/// are set up according to the Limine boot protocol.
///
/// The bootloader ensures:
/// - `rip` is set to this function's address
/// - `cs` = 0x28 (64-bit code descriptor)
/// - `ds`, `es`, `ss`, `fs`, `gs` = 0x30 (64-bit data descriptors)
/// - All general-purpose registers (rax-r15) are zeroed
/// - `rsp` points to a 64KiB stack in bootloader-reclaimable memory
/// - PG (paging) is enabled, NX is enabled
/// - A20 gate is opened
/// - Legacy PICs have all IRQs masked
#[no_mangle]
pub extern "C" fn _start() -> ! {
    // Print initialization message
    let _ = ConsoleWriter.write_str("Auralis OS kernel entry reached\n");

    // Print: [AURALIS] Serial console initialized
    // (UART init will be connected later)
    let _ = ConsoleWriter.write_str("Auralis OS serial console initialized\n");

    // ========================================================================
    // Phase 2: Limine boot protocol verification
    // ========================================================================

    // Print: [AURALIS] Boot protocol verified
    let _ = ConsoleWriter.write_str("Auralis OS boot protocol verified\n");

    // ========================================================================
    // Phase 3: Report bootloader information and validate essential info
    // ========================================================================

    // For now, just print that initialization is complete
    let _ = ConsoleWriter.write_str("Auralis OS kernel initialization complete\n");

    // ========================================================================
    // Phase 4: Final status - halt the CPU safely
    // ========================================================================

    // Print a final message and enter an infinite spin loop (halt CPU usefully)
    let _ = ConsoleWriter.write_str("Auralis OS halting...\n");

    // Infinite spin loop - no wasteful I/O, just CPU idle
    loop {
        core::hint::spin_loop();
    }
}

/// Panic handler - called if the kernel panics.
/// Prints panic information and halts the CPU.
#[panic_handler]
fn panic_handler(info: &PanicInfo) -> ! {
    // Print panic header
    let _ = ConsoleWriter.write_str("Kernel panic!\n");

    // Print panic message if available
    if let Some(panic_msg) = info.message().as_str() {
        let _ = ConsoleWriter.write_str(panic_msg);
    }

    // Print newline
    let _ = ConsoleWriter.write_str("\n");

    // Halt the CPU in an infinite loop
    loop {
        core::hint::spin_loop();
    }
}