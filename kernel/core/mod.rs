// Core kernel module for Auralis OS
// Uses core types from the no_std crate

/// A simple console writer for no_std environments.
/// Writes to a static buffer that can be read by the bootloader or
/// output via UART in a real implementation.
struct ConsoleWriter;

impl core::fmt::Write for ConsoleWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // In a real kernel, this would write to UART/serial hardware.
        // For now, we accumulate or discard output.
        // The bootloader may read this from a shared buffer.
        core::print!("{}", s);
        Ok(())
    }
}

/// Initialize memory management with a default memory range.
/// Without a bootloader-provided memory map, the kernel uses a minimal
/// default configuration based on available RAM.
/// 
/// # Arguments
/// - `total_memory`: Total RAM size in bytes (as reported by firmware/bootloader)
pub fn init_memory(total_memory: usize) {
    // Use a conservative range based on available memory
    // The kernel will only manage memory within this range
    let _range = MemoryRange {
        start: 0,
        end: total_memory,
    };
    // TODO: Full memory initialization requires bootloader memory map
}

/// Initialize interrupts
pub fn init_interrupts() {
    // TODO: Implement interrupt initialization
}

/// Initialize scheduler
pub fn init_scheduler() {
    // TODO: Implement scheduler initialization
}

/// Print a message to the console
pub fn print(s: &str) {
    let _ = ConsoleWriter.write_str(s);
}
