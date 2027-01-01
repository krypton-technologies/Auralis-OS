//! Heap-free consistency verification for production bootstrap reports and
//! captured statistics records.

use crate::diagnostics::PREFIX_MEMORY_STATS;
use auralis_memory::address::PAGE_SIZE;
use auralis_memory::frame_allocator::FrameAllocator;
use auralis_memory::limine::{BootstrapReport, LimineMemmapEntry};
use auralis_memory::types::MemoryType;

/// Statistics derived from the production bootstrap report and raw Limine map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootStatistics {
    /// Number of validated memory-map entries.
    pub entry_count: usize,
    /// Number of entries whose converted type is available.
    pub usable_region_count: usize,
    /// Number of entries whose converted type is not available.
    pub reserved_region_count: usize,
    /// Sum of raw lengths of Limine entries whose type is available, before
    /// frame alignment.
    pub usable_bytes: u64,
    /// First tracked physical byte (always zero).
    pub tracked_start: u64,
    /// Exclusive end of the tracked physical span.
    pub tracked_end: u64,
    /// Number of frames tracked by the allocator.
    pub total_tracked_frames: usize,
    /// Frames covered by usable map regions before kernel/reserved reservations.
    pub available_frames: usize,
    /// Permanently reserved frames within the tracked span.
    pub reserved_frames: usize,
    /// Free frames currently available for allocation.
    pub allocatable_frames: usize,
    /// Outward-aligned kernel physical start.
    pub kernel_start: u64,
    /// Outward-aligned kernel physical end (exclusive).
    pub kernel_end: u64,
    /// Allocator capacity in frames.
    pub capacity_frames: usize,
    /// Allocator capacity in bytes.
    pub capacity_bytes: u64,
}

impl BootStatistics {
    /// Build the statistics record from the production allocator report and
    /// the raw usable byte count computed from the actual Limine entries.
    pub fn from_bootstrap_report(report: &BootstrapReport, usable_bytes: u64) -> Self {
        let tracked_end = (report.total_tracked_frames as u64).saturating_mul(PAGE_SIZE as u64);
        let capacity_bytes = (report.capacity_frames as u64).saturating_mul(PAGE_SIZE as u64);
        Self {
            entry_count: report.entry_count,
            usable_region_count: report.usable_region_count,
            reserved_region_count: report.reserved_region_count,
            usable_bytes,
            tracked_start: 0,
            tracked_end,
            total_tracked_frames: report.total_tracked_frames,
            available_frames: report.available_frames,
            reserved_frames: report.reserved_frames,
            allocatable_frames: report.allocatable_frames,
            kernel_start: report.kernel_start.0 as u64,
            kernel_end: report.kernel_end.0 as u64,
            capacity_frames: report.capacity_frames,
            capacity_bytes,
        }
    }
}

/// Compute the total usable memory reported by Limine as the sum of raw
/// available-entry lengths. Entries are expected to come from a validated
/// `BootMemoryMap`.
pub fn compute_usable_bytes(entries: &[LimineMemmapEntry]) -> u64 {
    let mut total = 0u64;
    for entry in entries {
        if MemoryType::from_limine_raw(entry.entry_type).is_available() {
            total = total.saturating_add(entry.length);
        }
    }
    total
}

/// Reason a bootstrap report or statistics record failed consistency
/// verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationError {
    /// The validated map reported zero entries.
    EmptyMemoryMap,
    /// Usable and reserved region counts do not sum to the entry count.
    RegionCountMismatch,
    /// Capacity is zero or overflows byte arithmetic.
    InvalidCapacity,
    /// The bytes field does not match the frame capacity.
    CapacityBytesMismatch,
    /// The tracked span is empty, starts above zero, or does not match frames.
    TrackedSpanMismatch,
    /// Tracked frames exceed allocator capacity.
    TrackedExceedsCapacity,
    /// Reserved and allocatable frames do not account for tracked frames.
    FrameAccountingMismatch,
    /// Available frames exceed the tracked span.
    AvailableExceedsTracked,
    /// Allocatable frames exceed the frames covered by usable regions.
    AllocatableExceedsAvailable,
    /// The raw usable byte total is smaller than the aligned available frames.
    UsableBytesInconsistent,
    /// Kernel range is empty or reversed.
    InvalidKernelRange,
    /// Kernel range endpoints are not page aligned.
    KernelMisaligned,
    /// Kernel range lies outside the tracked span.
    KernelOutsideTrackedSpan,
    /// Allocator capacity does not match the report capacity.
    AllocatorCapacityMismatch,
    /// Allocator state does not match the report or kernel reservation.
    AllocatorStateMismatch,
}

impl VerificationError {
    /// Stable diagnostic category for a verification failure.
    pub const fn category(self) -> &'static str {
        match self {
            Self::EmptyMemoryMap => "VERIFICATION_EMPTY_MEMORY_MAP",
            Self::RegionCountMismatch => "VERIFICATION_REGION_COUNT_MISMATCH",
            Self::InvalidCapacity => "VERIFICATION_INVALID_CAPACITY",
            Self::CapacityBytesMismatch => "VERIFICATION_CAPACITY_BYTES_MISMATCH",
            Self::TrackedSpanMismatch => "VERIFICATION_TRACKED_SPAN_MISMATCH",
            Self::TrackedExceedsCapacity => "VERIFICATION_TRACKED_EXCEEDS_CAPACITY",
            Self::FrameAccountingMismatch => "VERIFICATION_FRAME_ACCOUNTING_MISMATCH",
            Self::AvailableExceedsTracked => "VERIFICATION_AVAILABLE_EXCEEDS_TRACKED",
            Self::AllocatableExceedsAvailable => "VERIFICATION_ALLOCATABLE_EXCEEDS_AVAILABLE",
            Self::UsableBytesInconsistent => "VERIFICATION_USABLE_BYTES_INCONSISTENT",
            Self::InvalidKernelRange => "VERIFICATION_INVALID_KERNEL_RANGE",
            Self::KernelMisaligned => "VERIFICATION_KERNEL_MISALIGNED",
            Self::KernelOutsideTrackedSpan => "VERIFICATION_KERNEL_OUTSIDE_TRACKED_SPAN",
            Self::AllocatorCapacityMismatch => "VERIFICATION_ALLOCATOR_CAPACITY_MISMATCH",
            Self::AllocatorStateMismatch => "VERIFICATION_ALLOCATOR_STATE_MISMATCH",
        }
    }
}

fn verify_common(
    entry_count: usize,
    usable_region_count: usize,
    reserved_region_count: usize,
    available_frames: usize,
    reserved_frames: usize,
    allocatable_frames: usize,
    total_tracked_frames: usize,
    capacity_frames: usize,
    kernel_start: u64,
    kernel_end: u64,
) -> Result<(), VerificationError> {
    if entry_count == 0 {
        return Err(VerificationError::EmptyMemoryMap);
    }
    if usable_region_count.checked_add(reserved_region_count) != Some(entry_count) {
        return Err(VerificationError::RegionCountMismatch);
    }
    if capacity_frames == 0 {
        return Err(VerificationError::InvalidCapacity);
    }
    let capacity_bytes = (capacity_frames as u64)
        .checked_mul(PAGE_SIZE as u64)
        .ok_or(VerificationError::InvalidCapacity)?;
    if total_tracked_frames == 0 {
        return Err(VerificationError::TrackedSpanMismatch);
    }
    if total_tracked_frames > capacity_frames {
        return Err(VerificationError::TrackedExceedsCapacity);
    }
    if reserved_frames > total_tracked_frames
        || allocatable_frames > total_tracked_frames
        || reserved_frames.checked_add(allocatable_frames) != Some(total_tracked_frames)
    {
        return Err(VerificationError::FrameAccountingMismatch);
    }
    if available_frames > total_tracked_frames {
        return Err(VerificationError::AvailableExceedsTracked);
    }
    if allocatable_frames > available_frames {
        return Err(VerificationError::AllocatableExceedsAvailable);
    }
    let tracked_bytes = (total_tracked_frames as u64)
        .checked_mul(PAGE_SIZE as u64)
        .ok_or(VerificationError::InvalidCapacity)?;
    if kernel_end <= kernel_start {
        return Err(VerificationError::InvalidKernelRange);
    }
    if kernel_start % PAGE_SIZE as u64 != 0 || kernel_end % PAGE_SIZE as u64 != 0 {
        return Err(VerificationError::KernelMisaligned);
    }
    if kernel_start >= capacity_bytes || kernel_end > capacity_bytes || kernel_end > tracked_bytes {
        return Err(VerificationError::KernelOutsideTrackedSpan);
    }
    Ok(())
}

/// Verify internal consistency of a production bootstrap report.
pub fn verify_bootstrap_report(report: &BootstrapReport) -> Result<(), VerificationError> {
    verify_common(
        report.entry_count,
        report.usable_region_count,
        report.reserved_region_count,
        report.available_frames,
        report.reserved_frames,
        report.allocatable_frames,
        report.total_tracked_frames,
        report.capacity_frames,
        report.kernel_start.0 as u64,
        report.kernel_end.0 as u64,
    )
}

/// Verify internal consistency of the final boot statistics record emitted on
/// the serial diagnostic channel.
pub fn verify_boot_statistics(stats: &BootStatistics) -> Result<(), VerificationError> {
    verify_common(
        stats.entry_count,
        stats.usable_region_count,
        stats.reserved_region_count,
        stats.available_frames,
        stats.reserved_frames,
        stats.allocatable_frames,
        stats.total_tracked_frames,
        stats.capacity_frames,
        stats.kernel_start,
        stats.kernel_end,
    )?;
    let expected_capacity_bytes = (stats.capacity_frames as u64)
        .checked_mul(PAGE_SIZE as u64)
        .ok_or(VerificationError::InvalidCapacity)?;
    if stats.capacity_bytes != expected_capacity_bytes {
        return Err(VerificationError::CapacityBytesMismatch);
    }
    let expected_tracked_end = (stats.total_tracked_frames as u64)
        .checked_mul(PAGE_SIZE as u64)
        .ok_or(VerificationError::InvalidCapacity)?;
    if stats.tracked_start != 0 || stats.tracked_end != expected_tracked_end {
        return Err(VerificationError::TrackedSpanMismatch);
    }
    let minimum_usable_bytes = (stats.available_frames as u64)
        .checked_mul(PAGE_SIZE as u64)
        .ok_or(VerificationError::InvalidCapacity)?;
    if stats.usable_bytes < minimum_usable_bytes {
        return Err(VerificationError::UsableBytesInconsistent);
    }
    Ok(())
}

/// Reason a captured `AURALIS_MEMORY_STATS` line failed validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsParseError {
    /// No statistics line was present in the log.
    Missing,
    /// A token on the statistics line was not `key=value`.
    MalformedField,
    /// A field key is not part of the statistics schema.
    UnknownField,
    /// A field key appeared more than once.
    DuplicateField,
    /// A required field was absent.
    MissingField,
    /// A value was not a valid number for its field.
    InvalidNumber,
    /// The parsed record failed internal consistency verification.
    Inconsistent(VerificationError),
}

const STATS_FIELDS: [&str; 14] = [
    "entries",
    "usable_regions",
    "reserved_regions",
    "usable_bytes",
    "tracked_start",
    "tracked_end",
    "tracked_frames",
    "available_frames",
    "reserved_frames",
    "allocatable_frames",
    "kernel_start",
    "kernel_end",
    "capacity_frames",
    "capacity_bytes",
];

fn parse_decimal(text: &str) -> Result<u64, StatsParseError> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(StatsParseError::InvalidNumber);
    }
    text.parse::<u64>()
        .map_err(|_| StatsParseError::InvalidNumber)
}

fn parse_hex(text: &str) -> Result<u64, StatsParseError> {
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .ok_or(StatsParseError::InvalidNumber)?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(StatsParseError::InvalidNumber);
    }
    u64::from_str_radix(digits, 16).map_err(|_| StatsParseError::InvalidNumber)
}

fn parse_usize_field(value: u64) -> Result<usize, StatsParseError> {
    usize::try_from(value).map_err(|_| StatsParseError::InvalidNumber)
}

/// Parse and validate the `AURALIS_MEMORY_STATS` line from a captured serial
/// boot log. The returned values are verified against all statistics
/// invariants, including frame accounting and kernel reservation bounds.
pub fn parse_memory_stats_line(log: &str) -> Result<BootStatistics, StatsParseError> {
    let line = log
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .find(|line| line.trim_start().starts_with(PREFIX_MEMORY_STATS))
        .ok_or(StatsParseError::Missing)?;
    let mut tokens = line.split_whitespace();
    let prefix = tokens.next().ok_or(StatsParseError::Missing)?;
    if prefix != PREFIX_MEMORY_STATS {
        return Err(StatsParseError::Missing);
    }
    let mut fields: [Option<u64>; 14] = [None; 14];
    for token in tokens {
        let (key, value) = token
            .split_once('=')
            .ok_or(StatsParseError::MalformedField)?;
        let index = STATS_FIELDS
            .iter()
            .position(|name| *name == key)
            .ok_or(StatsParseError::UnknownField)?;
        if fields[index].is_some() {
            return Err(StatsParseError::DuplicateField);
        }
        let parsed = match key {
            "tracked_start" | "tracked_end" | "kernel_start" | "kernel_end" | "capacity_bytes" => {
                parse_hex(value)?
            }
            _ => parse_decimal(value)?,
        };
        fields[index] = Some(parsed);
    }
    for field in fields {
        if field.is_none() {
            return Err(StatsParseError::MissingField);
        }
    }
    let value = |index: usize| fields[index].unwrap_or(0);
    let stats = BootStatistics {
        entry_count: parse_usize_field(value(0))?,
        usable_region_count: parse_usize_field(value(1))?,
        reserved_region_count: parse_usize_field(value(2))?,
        usable_bytes: value(3),
        tracked_start: value(4),
        tracked_end: value(5),
        total_tracked_frames: parse_usize_field(value(6))?,
        available_frames: parse_usize_field(value(7))?,
        reserved_frames: parse_usize_field(value(8))?,
        allocatable_frames: parse_usize_field(value(9))?,
        kernel_start: value(10),
        kernel_end: value(11),
        capacity_frames: parse_usize_field(value(12))?,
        capacity_bytes: value(13),
    };
    verify_boot_statistics(&stats).map_err(StatsParseError::Inconsistent)?;
    Ok(stats)
}

/// Verify both the report invariants and the live allocator state, including
/// that every frame in the outward-aligned kernel range is permanently
/// reserved and allocated.
pub fn verify_bootstrap_with_allocator<const BITMAP_WORDS: usize>(
    report: &BootstrapReport,
    allocator: &FrameAllocator<BITMAP_WORDS>,
) -> Result<(), VerificationError> {
    verify_bootstrap_report(report)?;
    if report.capacity_frames != FrameAllocator::<BITMAP_WORDS>::capacity_frames() {
        return Err(VerificationError::AllocatorCapacityMismatch);
    }
    if report.total_tracked_frames != allocator.total_frame_count()
        || report.reserved_frames != allocator.reserved_frame_count()
        || report.allocatable_frames != allocator.free_frame_count()
    {
        return Err(VerificationError::AllocatorStateMismatch);
    }
    let start_frame = report.kernel_start.0 / PAGE_SIZE;
    let end_frame = report.kernel_end.0 / PAGE_SIZE;
    for frame in start_frame..end_frame {
        if !allocator.is_frame_reserved(frame) || !allocator.is_frame_allocated(frame) {
            return Err(VerificationError::AllocatorStateMismatch);
        }
    }
    Ok(())
}
