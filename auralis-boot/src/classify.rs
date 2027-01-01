//! Classification of captured QEMU serial boot logs.

use crate::diagnostics::{
    CATEGORY_CAPACITY_EXCEEDED, MARKER_ALLOCATOR_INITIALIZED, MARKER_BOOT_ENTRY,
    MARKER_KERNEL_PANIC, MARKER_LIMINE_VALIDATED, MARKER_MEMORY_MAP_RECEIVED,
    MARKER_MEMORY_VERIFICATION_PASSED, PREFIX_BOOT_FAILED, PREFIX_MEMORY_STATS,
};

/// Classification of a captured serial boot log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootClassification<'a> {
    /// All required markers were observed in order with no failure.
    Success,
    /// The kernel rejected the map explicitly because it exceeds capacity.
    ExpectedCapacityRejection,
    /// Kernel memory initialization failed with a parsed category.
    InitializationFailure {
        /// Category token from the `AURALIS_BOOT_FAILED` line.
        category: &'a str,
    },
    /// The kernel panic handler emitted its marker.
    KernelPanic,
    /// Bootloader/firmware output exists but kernel entry was never observed.
    BootloaderFailure,
    /// No serial diagnostic output was captured.
    MissingDiagnosticOutput,
    /// Kernel entry was reached, but initialization did not complete in time.
    Timeout,
    /// Kernel entry was reached but the sequence ended unexpectedly.
    IncompleteBoot,
    /// Mutually contradictory markers were observed.
    ConflictingMarkers,
    /// The test harness could not execute QEMU or required inputs were missing.
    InfrastructureFailure,
}

impl BootClassification<'_> {
    /// Short stable label for harness output.
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Success => "SUCCESS",
            Self::ExpectedCapacityRejection => "EXPECTED_CAPACITY_REJECTION",
            Self::InitializationFailure { .. } => "INITIALIZATION_FAILURE",
            Self::KernelPanic => "KERNEL_PANIC",
            Self::BootloaderFailure => "BOOTLOADER_FAILURE",
            Self::MissingDiagnosticOutput => "MISSING_DIAGNOSTIC_OUTPUT",
            Self::Timeout => "TIMEOUT",
            Self::IncompleteBoot => "INCOMPLETE_BOOT",
            Self::ConflictingMarkers => "CONFLICTING_MARKERS",
            Self::InfrastructureFailure => "INFRASTRUCTURE_FAILURE",
        }
    }
}

fn line_texts(log: &str) -> impl Iterator<Item = &str> {
    log.lines().map(|line| line.trim_end_matches('\r'))
}

/// True when a log line ends with `marker`.
///
/// UEFI firmware and Limine terminal output on COM1 may prepend ANSI cursor
/// controls or bootloader text to the kernel's first marker without inserting
/// a newline. Kernel markers are always CRLF-terminated, so matching the end
/// of a line recognizes that marker while still requiring the complete token.
fn line_ends_with_marker(line: &str, marker: &str) -> bool {
    line.trim_end().ends_with(marker)
}

/// True when any captured log line ends with the given kernel marker.
pub fn log_contains_marker(log: &str, marker: &str) -> bool {
    line_texts(log).any(|line| line_ends_with_marker(line, marker))
}

fn marker_line_index(log: &str, marker: &str) -> Option<usize> {
    line_texts(log).position(|line| line_ends_with_marker(line, marker))
}

fn failure_category(log: &str) -> Option<&str> {
    for line in line_texts(log) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(PREFIX_BOOT_FAILED) {
            if rest.starts_with(char::is_whitespace) || rest.is_empty() {
                return Some(rest.split_whitespace().next().unwrap_or("UNKNOWN"));
            }
        }
    }
    None
}

fn stats_line_index(log: &str) -> Option<usize> {
    line_texts(log).position(|line| line.trim().starts_with(PREFIX_MEMORY_STATS))
}

fn ordered_marker_positions(log: &str) -> Option<[usize; 5]> {
    let entry = marker_line_index(log, MARKER_BOOT_ENTRY)?;
    let validated = marker_line_index(log, MARKER_LIMINE_VALIDATED)?;
    let map = marker_line_index(log, MARKER_MEMORY_MAP_RECEIVED)?;
    let allocator = marker_line_index(log, MARKER_ALLOCATOR_INITIALIZED)?;
    let passed = marker_line_index(log, MARKER_MEMORY_VERIFICATION_PASSED)?;
    if entry < validated && validated < map && map < allocator && allocator < passed {
        Some([entry, validated, map, allocator, passed])
    } else {
        None
    }
}

/// Classify a captured serial boot log.
///
/// `timed_out` should be true when the harness stopped QEMU at its deadline
/// without seeing a complete result. `infrastructure_failure` takes precedence
/// when the harness could not launch QEMU or required inputs were missing.
pub fn classify_boot_observation<'a>(
    log: &'a str,
    timed_out: bool,
    infrastructure_failure: bool,
) -> BootClassification<'a> {
    if infrastructure_failure {
        return BootClassification::InfrastructureFailure;
    }
    if marker_line_index(log, MARKER_KERNEL_PANIC).is_some() {
        return BootClassification::KernelPanic;
    }

    let has_success_marker = marker_line_index(log, MARKER_MEMORY_VERIFICATION_PASSED).is_some();
    if let Some(category) = failure_category(log) {
        if has_success_marker {
            return BootClassification::ConflictingMarkers;
        }
        if category == CATEGORY_CAPACITY_EXCEEDED {
            let entry = marker_line_index(log, MARKER_BOOT_ENTRY);
            let validated = marker_line_index(log, MARKER_LIMINE_VALIDATED);
            let map = marker_line_index(log, MARKER_MEMORY_MAP_RECEIVED);
            let allocator = marker_line_index(log, MARKER_ALLOCATOR_INITIALIZED);
            if let (Some(entry), Some(validated), Some(map)) = (entry, validated, map) {
                if entry < validated && validated < map && allocator.is_none() {
                    return BootClassification::ExpectedCapacityRejection;
                }
            }
        }
        return BootClassification::InitializationFailure { category };
    }

    let stats_position = stats_line_index(log);
    if let Some([entry, validated, map, allocator, passed]) = ordered_marker_positions(log) {
        match stats_position {
            Some(stats) if allocator < stats && stats < passed && !timed_out => {
                let _ = (entry, validated, map);
                return BootClassification::Success;
            }
            _ => {
                return if timed_out {
                    BootClassification::Timeout
                } else {
                    BootClassification::IncompleteBoot
                };
            }
        }
    }

    // A success marker without the complete ordered sequence is never treated
    // as success; it is a contradictory/incomplete log.
    if has_success_marker {
        return BootClassification::ConflictingMarkers;
    }

    let entry_reached = marker_line_index(log, MARKER_BOOT_ENTRY).is_some();
    if entry_reached {
        return if timed_out {
            BootClassification::Timeout
        } else {
            BootClassification::IncompleteBoot
        };
    }

    if log.trim().is_empty() {
        return BootClassification::MissingDiagnosticOutput;
    }
    BootClassification::BootloaderFailure
}
