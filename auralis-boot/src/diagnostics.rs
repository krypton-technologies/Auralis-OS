//! Heap-free early diagnostic markers and numeric formatting.

use auralis_memory::limine::BootstrapError;
use auralis_memory::types::AllocError;

use crate::report::BootStatistics;

/// Emitted as the first diagnostic line after `_start` initializes COM1.
pub const MARKER_BOOT_ENTRY: &str = "AURALIS_BOOT_ENTRY";
/// Emitted only after the Limine base revision, responses, and entry pointers
/// have passed validation.
pub const MARKER_LIMINE_VALIDATED: &str = "AURALIS_LIMINE_VALIDATED";
/// Emitted only after the copied Limine memory map has been converted and
/// validated by the production `BootMemoryMap`.
pub const MARKER_MEMORY_MAP_RECEIVED: &str = "AURALIS_MEMORY_MAP_RECEIVED";
/// Emitted only after `initialize_allocator` succeeds.
pub const MARKER_ALLOCATOR_INITIALIZED: &str = "AURALIS_ALLOCATOR_INITIALIZED";
/// Emitted only after allocator/report/statistics consistency verification
/// succeeds.
pub const MARKER_MEMORY_VERIFICATION_PASSED: &str = "AURALIS_MEMORY_VERIFICATION_PASSED";
/// Prefix for a line identifying an initialization failure and its category.
pub const PREFIX_BOOT_FAILED: &str = "AURALIS_BOOT_FAILED";
/// Prefix for the single-line statistics record emitted from real boot data.
pub const PREFIX_MEMORY_STATS: &str = "AURALIS_MEMORY_STATS";
/// Emitted by the kernel panic handler.
pub const MARKER_KERNEL_PANIC: &str = "AURALIS_KERNEL_PANIC";

/// Category token used for the allocator's explicit capacity rejection.
pub const CATEGORY_CAPACITY_EXCEEDED: &str = "CAPACITY_EXCEEDED";

/// Minimal byte sink used by early diagnostics.
///
/// Implementations must emit bytes in order and must not allocate. The kernel
/// implementation writes to COM1/debugcon; host tests append to a `Vec<u8>`.
pub trait DiagnosticSink {
    /// Emit all bytes in `bytes` without heap allocation or blocking on a
    /// runtime that does not exist yet.
    fn write_bytes(&mut self, bytes: &[u8]);
}

fn write_str<S: DiagnosticSink + ?Sized>(sink: &mut S, text: &str) {
    sink.write_bytes(text.as_bytes());
}

fn write_u64_dec<S: DiagnosticSink + ?Sized>(sink: &mut S, mut value: u64) {
    let mut digits = [0u8; 20];
    let mut index = digits.len();
    loop {
        index -= 1;
        digits[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    sink.write_bytes(&digits[index..]);
}

fn write_u64_hex<S: DiagnosticSink + ?Sized>(sink: &mut S, value: u64) {
    write_str(sink, "0x");
    let mut started = false;
    for shift in (0..64).step_by(4).rev() {
        let nibble = ((value >> shift) & 0xf) as u8;
        if nibble == 0 && !started && shift != 0 {
            continue;
        }
        let byte = if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + (nibble - 10)
        };
        sink.write_bytes(&[byte]);
        started = true;
    }
}

/// Emit one marker line terminated with CRLF.
pub fn emit_marker<S: DiagnosticSink + ?Sized>(sink: &mut S, marker: &str) {
    write_str(sink, marker);
    write_str(sink, "\r\n");
}

/// Emit an identifiable failure line carrying a stable error category.
pub fn emit_boot_failed<S: DiagnosticSink + ?Sized>(sink: &mut S, category: &str) {
    write_str(sink, PREFIX_BOOT_FAILED);
    write_str(sink, " ");
    write_str(sink, category);
    write_str(sink, "\r\n");
}

/// Emit the panic marker from the kernel panic handler.
pub fn emit_kernel_panic<S: DiagnosticSink + ?Sized>(sink: &mut S) {
    emit_marker(sink, MARKER_KERNEL_PANIC);
}

/// Emit the single-line machine-readable memory statistics record.
pub fn emit_boot_statistics<S: DiagnosticSink + ?Sized>(sink: &mut S, stats: &BootStatistics) {
    write_str(sink, PREFIX_MEMORY_STATS);
    write_str(sink, " entries=");
    write_u64_dec(sink, stats.entry_count as u64);
    write_str(sink, " usable_regions=");
    write_u64_dec(sink, stats.usable_region_count as u64);
    write_str(sink, " reserved_regions=");
    write_u64_dec(sink, stats.reserved_region_count as u64);
    write_str(sink, " usable_bytes=");
    write_u64_dec(sink, stats.usable_bytes);
    write_str(sink, " tracked_start=");
    write_u64_hex(sink, stats.tracked_start);
    write_str(sink, " tracked_end=");
    write_u64_hex(sink, stats.tracked_end);
    write_str(sink, " tracked_frames=");
    write_u64_dec(sink, stats.total_tracked_frames as u64);
    write_str(sink, " available_frames=");
    write_u64_dec(sink, stats.available_frames as u64);
    write_str(sink, " reserved_frames=");
    write_u64_dec(sink, stats.reserved_frames as u64);
    write_str(sink, " allocatable_frames=");
    write_u64_dec(sink, stats.allocatable_frames as u64);
    write_str(sink, " kernel_start=");
    write_u64_hex(sink, stats.kernel_start);
    write_str(sink, " kernel_end=");
    write_u64_hex(sink, stats.kernel_end);
    write_str(sink, " capacity_frames=");
    write_u64_dec(sink, stats.capacity_frames as u64);
    write_str(sink, " capacity_bytes=");
    write_u64_hex(sink, stats.capacity_bytes);
    write_str(sink, "\r\n");
}

/// Stable diagnostic category for a Limine/bootstrap error.
pub const fn category_for_bootstrap_error(error: BootstrapError) -> &'static str {
    match error {
        BootstrapError::UnsupportedBaseRevision => "UNSUPPORTED_BASE_REVISION",
        BootstrapError::NullPointer => "NULL_POINTER",
        BootstrapError::MisalignedPointer => "MISALIGNED_POINTER",
        BootstrapError::NonCanonicalPointer => "NON_CANONICAL_POINTER",
        BootstrapError::PointerOverflow => "POINTER_OVERFLOW",
        BootstrapError::EmptyMemoryMap => "EMPTY_MEMORY_MAP",
        BootstrapError::EntryCapacityExceeded => "ENTRY_CAPACITY_EXCEEDED",
        BootstrapError::InvalidEntryCount => "INVALID_ENTRY_COUNT",
        BootstrapError::ZeroLengthEntry => "ZERO_LENGTH_ENTRY",
        BootstrapError::AddressOverflow => "ADDRESS_OVERFLOW",
        BootstrapError::EntryOutOfRange => "ENTRY_OUT_OF_RANGE",
        BootstrapError::InvalidAlignment => "INVALID_ALIGNMENT",
        BootstrapError::OverlappingUsableRegions => "OVERLAPPING_USABLE_REGIONS",
        BootstrapError::ContradictoryMemoryMapOverlap => "CONTRADICTORY_MEMORY_MAP_OVERLAP",
        BootstrapError::InvalidExecutableAddress => "INVALID_EXECUTABLE_ADDRESS",
        BootstrapError::InvalidKernelRange => "INVALID_KERNEL_RANGE",
        BootstrapError::Allocator(error) => category_for_alloc_error(error),
    }
}

/// Stable diagnostic category for a frame-allocator error.
pub const fn category_for_alloc_error(error: AllocError) -> &'static str {
    match error {
        AllocError::OutOfBounds => "ALLOCATOR_OUT_OF_BOUNDS",
        AllocError::DoubleFree => "ALLOCATOR_DOUBLE_FREE",
        AllocError::ReservedFrame => "ALLOCATOR_RESERVED_FRAME",
        AllocError::InvalidAddress => "ALLOCATOR_INVALID_ADDRESS",
        AllocError::InvalidAlignment => "ALLOCATOR_INVALID_ALIGNMENT",
        AllocError::InvalidCapacity => "ALLOCATOR_INVALID_CAPACITY",
        AllocError::CapacityExceeded => CATEGORY_CAPACITY_EXCEEDED,
        AllocError::InvalidMemoryMap => "ALLOCATOR_INVALID_MEMORY_MAP",
        AllocError::OutOfMemory => "ALLOCATOR_OUT_OF_MEMORY",
    }
}
