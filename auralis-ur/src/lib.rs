//! Auralis Universal Runtime (AUR) — userspace compatibility foundation.
//!
//! This crate currently implements these foundation layers:
//!
//! * [`detect`]: content-based application/package format detection using
//!   magic bytes plus structural validation.
//! * [`registry`]: a runtime registry that reports runtime availability
//!   honestly and never plans execution without an available sandboxed runtime.
//! * [`elf`]: a `no_std` static x86_64 ELF64 loader foundation that parses,
//!   validates, plans, and maps segments through a caller-supplied
//!   [`elf::MemoryMapper`], prepares an initial user stack, and defines an
//!   [`elf::ExecutionHandoff`] boundary.
//!
//! Execution is **not** implemented. No code in this crate launches processes
//! or switches to user mode, no real [`elf::MemoryMapper`] or
//! [`elf::ExecutionHandoff`] backend exists, and a successful detection or load
//! plan never implies that an application can be executed on Auralis OS.
//!
//! The core modules are `no_std` compatible. The optional `std` feature (on by
//! default for host tooling and tests) adds [`file::detect_file`].

#![cfg_attr(not(test), no_std)]

#[cfg(feature = "std")]
extern crate std;

pub mod detect;
pub mod elf;
pub mod registry;

#[cfg(feature = "std")]
pub mod file;

pub use detect::{
    detect, Architecture, BinaryKind, DetectionOutcome, DetectionResult, Ecosystem, EntryPoint,
    EntryPointKind, FormatFamily, FormatId, Malformed, MalformedReason,
};
pub use elf::{
    Elf64Loader, ElfError, EntryState, ExecutionHandoff, LoadError, LoadPlan, LoaderConfig,
    MappedElf, MemoryMapper, Permissions, PreparedProcess,
};
pub use registry::{
    Availability, Capability, ExecutionError, ExecutionPlan, RegistryError, RuntimeEntry,
    RuntimeRegistry, UnavailableReason, MAX_RUNTIMES,
};

#[cfg(feature = "std")]
pub use file::{detect_file, MAX_DETECTION_FILE_SIZE};
