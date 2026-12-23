//! Auralis Universal Runtime (AUR) — userspace compatibility foundation.
//!
//! This crate currently implements two foundation layers:
//!
//! * [`detect`]: content-based application/package format detection using
//!   magic bytes plus structural validation.
//! * [`registry`]: a runtime registry that reports runtime availability
//!   honestly and never plans execution without an available sandboxed runtime.
//!
//! Execution is **not** implemented. No code in this crate launches processes
//! or loads binaries, and a successful detection never implies that an
//! application can be executed on Auralis OS.
//!
//! The core modules are `no_std` compatible. The optional `std` feature (on by
//! default for host tooling and tests) adds [`file::detect_file`].

#![cfg_attr(not(test), no_std)]

#[cfg(feature = "std")]
extern crate std;

pub mod detect;
pub mod registry;

#[cfg(feature = "std")]
pub mod file;

pub use detect::{
    detect, Architecture, BinaryKind, DetectionOutcome, DetectionResult, Ecosystem, EntryPoint,
    EntryPointKind, FormatFamily, FormatId, Malformed, MalformedReason,
};
pub use registry::{
    Availability, Capability, ExecutionError, ExecutionPlan, RegistryError, RuntimeEntry,
    RuntimeRegistry, UnavailableReason, MAX_RUNTIMES,
};

#[cfg(feature = "std")]
pub use file::{detect_file, MAX_DETECTION_FILE_SIZE};
