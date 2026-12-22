//! Core kernel library for Auralis OS
//! Provides fundamental types and macros used across the kernel

/// Architecture-specific types
pub mod arch;
pub mod memory;
pub mod interrupts;
pub mod scheduler;
pub mod process;
pub mod syscall;
pub mod drivers;
pub mod filesystem;

/// Global allocator marker
/// The kernel must provide a custom allocator; this module declares the interface.
/// Implementation is in `kernel/memory/allocator.rs` (not yet created).
#[allow(unused)]
mod allocator_interface;

/// Logging support (when log feature is enabled)
#[cfg(feature = "logging")]
pub mod logging {
    use core::fmt;
    use log::{Logger, Level, Level};

    /// Simple kernel logger (stub; replaces with real UART output later)
    pub struct KernelLogger;

    impl Logger for KernelLogger {
        fn enabled(&, _: &log::Metadata) -> bool { true }

        fn log(&self, record: &log::Record<'_>) {
            // Write to serial port or debug output
            use core::fmt::Write;
            let _ = write!(super::serial::Serial::write, "{}", record.args());
        }
    }
}

/// Panic handler trait
pub trait PanicInfoExt {
    fn message(&self) -> &str;
    fn file(&self) -> &str;
    fn line(&self) -> u32;
}

impl PanicInfoExt for core::panic::PanicInfo<'_> {
    fn message(&self) -> &str {
        self.message()
    }

    fn file(&self) -> &str {
        self.file()
    }

    fn line(&self) -> u32 {
        self.line()
    }
}

// Convenience re-exports
pub use arch::*;
pub use memory::*;
pub use interrupts::*;
pub use scheduler::*;
pub use process::*;
pub use syscall::*;
pub use drivers::*;
pub use filesystem::*;
