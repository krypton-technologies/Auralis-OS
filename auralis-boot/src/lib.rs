//! Shared `no_std` boot diagnostics, report verification, Limine
//! configuration validation, and boot-log classification for Auralis OS.
//!
//! This crate contains no heap allocation and no port I/O. The kernel supplies
//! a serial-backed [`DiagnosticSink`] and host tests supply byte buffers, so
//! the exact production marker/formatting, verification, and classification
//! logic is exercised by the host test suite.

#![no_std]
#![forbid(unsafe_code)]

pub mod classify;
pub mod config;
pub mod diagnostics;
pub mod report;

pub use classify::{classify_boot_observation, log_contains_marker, BootClassification};
pub use config::{
    validate_limine_config, ConfigError, AURALIS_CONFIG_TEXT, BOOTX64_FILE_NAME, KERNEL_FILE_NAME,
    KERNEL_PATH, LIMINE_BIOS_SYS_FILE, LIMINE_CONFIG_FILE, UEFI_BOOT_PATH,
};
pub use diagnostics::{
    category_for_alloc_error, category_for_bootstrap_error, emit_boot_failed, emit_boot_statistics,
    emit_kernel_panic, emit_marker, DiagnosticSink, CATEGORY_CAPACITY_EXCEEDED,
    MARKER_ALLOCATOR_INITIALIZED, MARKER_BOOT_ENTRY, MARKER_KERNEL_PANIC, MARKER_LIMINE_VALIDATED,
    MARKER_MEMORY_MAP_RECEIVED, MARKER_MEMORY_VERIFICATION_PASSED, PREFIX_BOOT_FAILED,
    PREFIX_MEMORY_STATS,
};
pub use report::{
    compute_usable_bytes, parse_memory_stats_line, verify_boot_statistics, verify_bootstrap_report,
    verify_bootstrap_with_allocator, BootStatistics, StatsParseError, VerificationError,
};
