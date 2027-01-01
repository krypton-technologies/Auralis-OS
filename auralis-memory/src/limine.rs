//! Safe Limine v12.12.0 boot-protocol memory bootstrap helpers.
//!
//! The ABI structures and identifiers in this module match the vendored
//! Limine v12.12.0 header
//! (`build/tools/limine-v12.12.0/limine-12.12.0/limine-protocol/include/limine.h`).
//!
//! This module is deliberately free of raw pointer dereferences and `unsafe`:
//! the kernel performs the small, isolated pointer-dereference boundary in
//! `auralis-os` only after calling the validation helpers below. Conversion
//! operates on copied `u64` entry values so host tests exercise the exact
//! production conversion and allocator-initialization logic.

use crate::address::{PhysAddr, MAX_PHYS_ADDR, PAGE_SIZE};
use crate::alignment::{checked_align_down, checked_align_up};
use crate::frame_allocator::FrameAllocator;
use crate::memory_map::MemoryRegion;
use crate::types::{AllocError, MemoryType};
use crate::{LIMINE_COMMON_MAGIC_0, LIMINE_COMMON_MAGIC_1};

/// Maximum number of memory-map entries a default bootstrap buffer accepts.
///
/// Larger maps are rejected explicitly with [`BootstrapError::EntryCapacityExceeded`]
/// instead of being silently truncated.
pub const DEFAULT_MAX_MEMMAP_ENTRIES: usize = 256;

/// `LIMINE_MEMMAP_REQUEST_ID` from Limine v12.12.0.
pub const LIMINE_MEMMAP_REQUEST_ID: [u64; 4] = [
    LIMINE_COMMON_MAGIC_0,
    LIMINE_COMMON_MAGIC_1,
    0x67cf3d9d378a806f,
    0xe304acdfc50c3c62,
];

/// `LIMINE_EXECUTABLE_ADDRESS_REQUEST_ID` from Limine v12.12.0.
pub const LIMINE_EXECUTABLE_ADDRESS_REQUEST_ID: [u64; 4] = [
    LIMINE_COMMON_MAGIC_0,
    LIMINE_COMMON_MAGIC_1,
    0x71ba76863cc55f63,
    0xb2644a48c516a487,
];

/// `LIMINE_STACK_SIZE_REQUEST_ID` from Limine v12.12.0.
pub const LIMINE_STACK_SIZE_REQUEST_ID: [u64; 4] = [
    LIMINE_COMMON_MAGIC_0,
    LIMINE_COMMON_MAGIC_1,
    0x224ef0460a8e8926,
    0xe1cb0fc25f46ea3d,
];

/// Common magic (first two words of every Limine request ID).
pub const LIMINE_COMMON_MAGIC: [u64; 2] = [LIMINE_COMMON_MAGIC_0, LIMINE_COMMON_MAGIC_1];

/// `LIMINE_BASE_REVISION_SUPPORTED` marker: the bootloader writes `0` to the
/// third tag word when the requested base revision is supported.
pub const LIMINE_BASE_REVISION_SUPPORTED_MARKER: u64 = 0;

/// Limine memory map entry (`struct limine_memmap_entry`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimineMemmapEntry {
    /// Physical base address.
    pub base: u64,
    /// Length in bytes.
    pub length: u64,
    /// Raw `LIMINE_MEMMAP_*` type value.
    pub entry_type: u64,
}

/// Limine memory map response (`struct limine_memmap_response`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LimineMemmapResponse {
    /// Response revision.
    pub revision: u64,
    /// Number of entries in `entries`.
    pub entry_count: u64,
    /// Pointer to an array of `entry_count` entry pointers.
    pub entries: *mut *mut LimineMemmapEntry,
}

/// Limine memory map request (`struct limine_memmap_request`).
#[repr(C)]
#[derive(Debug)]
pub struct LimineMemmapRequest {
    /// Four-word request identifier.
    pub id: [u64; 4],
    /// Request revision (0 for the Limine v12.12.0 memory map request).
    pub revision: u64,
    /// Bootloader-filled response pointer; left untouched if unsupported.
    pub response: *mut LimineMemmapResponse,
}

/// Limine executable address response (`struct limine_executable_address_response`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimineExecutableAddressResponse {
    /// Response revision.
    pub revision: u64,
    /// Physical base address of the loaded executable image.
    pub physical_base: u64,
    /// Virtual base address of the loaded executable image.
    pub virtual_base: u64,
}

/// Limine executable address request (`struct limine_executable_address_request`).
#[repr(C)]
#[derive(Debug)]
pub struct LimineExecutableAddressRequest {
    /// Four-word request identifier.
    pub id: [u64; 4],
    /// Request revision (0 for the Limine v12.12.0 request).
    pub revision: u64,
    /// Bootloader-filled response pointer; left untouched if unsupported.
    pub response: *mut LimineExecutableAddressResponse,
}

/// Limine stack size response (`struct limine_stack_size_response`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimineStackSizeResponse {
    /// Response revision.
    pub revision: u64,
}

/// Limine stack size request (`struct limine_stack_size_request`).
#[repr(C)]
#[derive(Debug)]
pub struct LimineStackSizeRequest {
    /// Four-word request identifier.
    pub id: [u64; 4],
    /// Request revision (0 for the Limine v12.12.0 stack size request).
    pub revision: u64,
    /// Bootloader-filled response pointer; left untouched if unsupported.
    pub response: *mut LimineStackSizeResponse,
    /// Requested minimum stack size in bytes (default Limine stack is 64 KiB).
    pub stack_size: u64,
}

/// Errors produced while validating or converting Limine boot information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootstrapError {
    /// The base revision tag reports that the requested revision is unsupported.
    UnsupportedBaseRevision,
    /// A required request response pointer is null.
    NullPointer,
    /// A response or entry pointer is not aligned to its ABI requirement.
    MisalignedPointer,
    /// A pointer is not a canonical x86_64 address.
    NonCanonicalPointer,
    /// Pointer arithmetic for a response or entry array overflowed.
    PointerOverflow,
    /// The memory map contains no entries.
    EmptyMemoryMap,
    /// The map or a buffer exceeded its fixed capacity.
    EntryCapacityExceeded,
    /// The entry count could not be represented or was otherwise invalid.
    InvalidEntryCount,
    /// A zero-length entry was supplied.
    ZeroLengthEntry,
    /// Entry base plus length overflowed `u64`.
    AddressOverflow,
    /// An entry lies outside the supported physical-address range.
    EntryOutOfRange,
    /// Alignment arithmetic failed or produced an invalid region.
    InvalidAlignment,
    /// Two usable entries overlap.
    OverlappingUsableRegions,
    /// A usable entry overlaps a non-usable entry.
    ContradictoryMemoryMapOverlap,
    /// The executable-address response is not usable.
    InvalidExecutableAddress,
    /// The computed kernel virtual/physical range is invalid.
    InvalidKernelRange,
    /// The production frame allocator rejected the map.
    Allocator(AllocError),
}

impl core::fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnsupportedBaseRevision => f.write_str("unsupported Limine base revision"),
            Self::NullPointer => f.write_str("null boot-protocol pointer"),
            Self::MisalignedPointer => f.write_str("misaligned boot-protocol pointer"),
            Self::NonCanonicalPointer => f.write_str("non-canonical boot-protocol pointer"),
            Self::PointerOverflow => f.write_str("boot-protocol pointer range overflow"),
            Self::EmptyMemoryMap => f.write_str("empty Limine memory map"),
            Self::EntryCapacityExceeded => f.write_str("memory map exceeds fixed buffer capacity"),
            Self::InvalidEntryCount => f.write_str("invalid memory map entry count"),
            Self::ZeroLengthEntry => f.write_str("zero-length memory map entry"),
            Self::AddressOverflow => f.write_str("memory map address arithmetic overflow"),
            Self::EntryOutOfRange => f.write_str("memory map entry outside physical range"),
            Self::InvalidAlignment => f.write_str("invalid memory map alignment"),
            Self::OverlappingUsableRegions => f.write_str("overlapping usable memory regions"),
            Self::ContradictoryMemoryMapOverlap => {
                f.write_str("usable and non-usable memory regions overlap")
            }
            Self::InvalidExecutableAddress => f.write_str("invalid executable address response"),
            Self::InvalidKernelRange => f.write_str("invalid kernel image range"),
            Self::Allocator(e) => write!(f, "frame allocator rejected map: {e}"),
        }
    }
}

impl From<AllocError> for BootstrapError {
    fn from(value: AllocError) -> Self {
        Self::Allocator(value)
    }
}

/// Validate the Limine base revision tag.
///
/// Before boot the tag is `[magic0, magic1, requested]`. When the requested
/// revision is supported, the bootloader overwrites `tag[2]` with `0` and
/// `tag[1]` with the base revision actually used (which must be the requested
/// revision here). Checking all three words rejects both unmodified/corrupt
/// tags and bootloaders that loaded a different base revision.
pub fn validate_base_revision_tag(tag: [u64; 3]) -> Result<(), BootstrapError> {
    if tag[0] != crate::LIMINE_BASE_REVISION[0]
        || tag[1] != crate::LIMINE_BASE_REVISION[2]
        || tag[2] != LIMINE_BASE_REVISION_SUPPORTED_MARKER
    {
        return Err(BootstrapError::UnsupportedBaseRevision);
    }
    Ok(())
}

fn is_canonical_pointer_u64(addr: u64) -> bool {
    // x86_64 4-level canonical form: bits 63..48 must all equal bit 47.
    let sign = (addr >> 47) & 1;
    if sign == 0 {
        (addr >> 48) == 0
    } else {
        (addr >> 48) == 0xffff
    }
}

fn validate_pointer_shape(addr: u64, size: usize, align: usize) -> Result<(), BootstrapError> {
    if addr == 0 {
        return Err(BootstrapError::NullPointer);
    }
    if !is_canonical_pointer_u64(addr) {
        return Err(BootstrapError::NonCanonicalPointer);
    }
    if align == 0 || (align & (align - 1)) != 0 || (addr as usize) % align != 0 {
        return Err(BootstrapError::MisalignedPointer);
    }
    let size_u64 = u64::try_from(size).map_err(|_| BootstrapError::PointerOverflow)?;
    let end = addr
        .checked_add(size_u64)
        .ok_or(BootstrapError::PointerOverflow)?;
    if end != 0 && !is_canonical_pointer_u64(end - 1) {
        return Err(BootstrapError::NonCanonicalPointer);
    }
    Ok(())
}

/// Validate a bootloader-filled response pointer before dereferencing it.
///
/// Checks non-nullness, canonicality, 8-byte alignment (the minimum alignment
/// of every Limine response structure), and non-overflowing byte-range
/// arithmetic. This does not and cannot prove that the pointer is mapped; the
/// kernel's isolated unsafe boundary performs the actual read only after these
/// checks succeed.
pub fn validate_response_pointer(addr: u64, response_size: usize) -> Result<(), BootstrapError> {
    validate_pointer_shape(addr, response_size, 8)
}

/// Validate and bounds-check a memory-map entry count against a fixed buffer.
pub fn validate_entry_count(entry_count: u64, max_entries: usize) -> Result<usize, BootstrapError> {
    if entry_count == 0 {
        return Err(BootstrapError::EmptyMemoryMap);
    }
    let count = usize::try_from(entry_count).map_err(|_| BootstrapError::InvalidEntryCount)?;
    if count > max_entries {
        return Err(BootstrapError::EntryCapacityExceeded);
    }
    Ok(count)
}

/// Validate the entry-pointer array address and count before reading it.
///
/// Returns the validated entry count. Rejects null/misaligned/non-canonical
/// pointers, zero counts, counts over `max_entries`, and array byte ranges
/// that overflow.
pub fn validate_entry_array(
    entries_addr: u64,
    entry_count: u64,
    max_entries: usize,
) -> Result<usize, BootstrapError> {
    let count = validate_entry_count(entry_count, max_entries)?;
    let bytes = count
        .checked_mul(core::mem::size_of::<*mut LimineMemmapEntry>())
        .ok_or(BootstrapError::PointerOverflow)?;
    validate_pointer_shape(entries_addr, bytes, 8)?;
    Ok(count)
}

/// Validate one memory-map entry pointer before dereferencing it.
pub fn validate_entry_pointer(entry_addr: u64) -> Result<(), BootstrapError> {
    validate_pointer_shape(entry_addr, core::mem::size_of::<LimineMemmapEntry>(), 8)
}

/// Convert raw base/length/type values into a production [`MemoryRegion`].
///
/// Available types are rounded *inward* so a partially usable frame is never
/// exposed for allocation; unavailable types are rounded *outward* so every
/// frame touched by reserved/bootloader/device/framebuffer/unknown memory is
/// covered. Zero-length input entries, address overflow, and entries beyond
/// the 52-bit physical address limit are rejected.
pub fn convert_region(
    base: u64,
    length: u64,
    memory_type: MemoryType,
) -> Result<MemoryRegion, BootstrapError> {
    if length == 0 {
        return Err(BootstrapError::ZeroLengthEntry);
    }
    let end = base
        .checked_add(length)
        .ok_or(BootstrapError::AddressOverflow)?;
    let max_phys = MAX_PHYS_ADDR as u64;
    if base >= max_phys || end > max_phys {
        return Err(BootstrapError::EntryOutOfRange);
    }
    let base_usize = usize::try_from(base).map_err(|_| BootstrapError::EntryOutOfRange)?;
    let end_usize = usize::try_from(end).map_err(|_| BootstrapError::EntryOutOfRange)?;

    let (aligned_start, aligned_end) = if memory_type.is_available() {
        let start =
            checked_align_up(base_usize, PAGE_SIZE).ok_or(BootstrapError::AddressOverflow)?;
        let end =
            checked_align_down(end_usize, PAGE_SIZE).ok_or(BootstrapError::InvalidAlignment)?;
        if start >= end {
            let empty = checked_align_down(base_usize, PAGE_SIZE)
                .ok_or(BootstrapError::InvalidAlignment)?;
            (empty, empty)
        } else {
            (start, end)
        }
    } else {
        let start =
            checked_align_down(base_usize, PAGE_SIZE).ok_or(BootstrapError::InvalidAlignment)?;
        let end = checked_align_up(end_usize, PAGE_SIZE).ok_or(BootstrapError::AddressOverflow)?;
        (start, end)
    };

    if aligned_start > MAX_PHYS_ADDR || aligned_end > MAX_PHYS_ADDR || aligned_end < aligned_start {
        return Err(BootstrapError::EntryOutOfRange);
    }
    Ok(MemoryRegion::new(
        PhysAddr(aligned_start),
        aligned_end - aligned_start,
        memory_type,
    ))
}

/// Decode and convert one raw Limine memory-map entry.
pub fn convert_limine_entry(entry: &LimineMemmapEntry) -> Result<MemoryRegion, BootstrapError> {
    convert_region(
        entry.base,
        entry.length,
        MemoryType::from_limine_raw(entry.entry_type),
    )
}

/// Fixed-capacity, heap-free validated view of a Limine memory map.
///
/// Both the original raw entries (for diagnostics) and the converted
/// production [`MemoryRegion`] list are retained. Conversion rejects
/// overlapping usable regions and usable/non-usable contradictions, while
/// allowing non-usable entries to overlap each other as permitted by the
/// Limine specification.
pub struct BootMemoryMap<const MAX_ENTRIES: usize> {
    raw: [LimineMemmapEntry; MAX_ENTRIES],
    regions: [MemoryRegion; MAX_ENTRIES],
    len: usize,
}

impl<const MAX_ENTRIES: usize> BootMemoryMap<MAX_ENTRIES> {
    /// Validate raw entries and build a converted memory map.
    ///
    /// No sorting assumption is made and all entry pairs are checked for
    /// contradictions. Failure leaves the caller's allocator untouched.
    pub fn from_raw_entries(entries: &[LimineMemmapEntry]) -> Result<Self, BootstrapError> {
        if entries.is_empty() {
            return Err(BootstrapError::EmptyMemoryMap);
        }
        if entries.len() > MAX_ENTRIES {
            return Err(BootstrapError::EntryCapacityExceeded);
        }

        let empty_entry = LimineMemmapEntry {
            base: 0,
            length: 0,
            entry_type: 0,
        };
        let empty_region = MemoryRegion::new(PhysAddr(0), 0, MemoryType::Usable);
        let mut map = Self {
            raw: [empty_entry; MAX_ENTRIES],
            regions: [empty_region; MAX_ENTRIES],
            len: entries.len(),
        };

        for (index, entry) in entries.iter().enumerate() {
            map.raw[index] = *entry;
            map.regions[index] = convert_limine_entry(entry)?;
        }

        // Pairwise (order-independent) overlap validation. Non-usable entries
        // are allowed to overlap each other, matching the protocol.
        for i in 0..map.len {
            let left = map.regions[i];
            let (left_start, left_end) = left.frame_range()?;
            for j in (i + 1)..map.len {
                let right = map.regions[j];
                let (right_start, right_end) = right.frame_range()?;
                let overlaps = left_start < right_end && right_start < left_end;
                if overlaps {
                    if left.is_available() && right.is_available() {
                        return Err(BootstrapError::OverlappingUsableRegions);
                    }
                    if left.is_available() != right.is_available() {
                        return Err(BootstrapError::ContradictoryMemoryMapOverlap);
                    }
                }
            }
        }

        Ok(map)
    }

    /// Number of entries in the map.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// True when no entries are present (never true for a validated map).
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Converted production regions passed to the frame allocator.
    pub fn regions(&self) -> &[MemoryRegion] {
        &self.regions[..self.len]
    }

    /// Original raw Limine entries preserved for diagnostics.
    pub fn raw_entries(&self) -> &[LimineMemmapEntry] {
        &self.raw[..self.len]
    }

    /// Count entries whose production type is available for allocation.
    pub fn usable_region_count(&self) -> usize {
        self.regions()[..self.len]
            .iter()
            .filter(|region| region.is_available())
            .count()
    }

    /// Count entries whose production type is not available.
    pub fn reserved_region_count(&self) -> usize {
        self.len - self.usable_region_count()
    }

    /// Total frames covered by available regions after inward alignment.
    pub fn available_frames(&self) -> usize {
        let mut total = 0usize;
        for region in self.regions() {
            if region.is_available() {
                if let Ok((start, end)) = region.frame_range() {
                    total = total.saturating_add(end.saturating_sub(start));
                }
            }
        }
        total
    }
}

/// Report from a successful physical-memory bootstrap initialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootstrapReport {
    /// Number of validated memory-map entries.
    pub entry_count: usize,
    /// Number of entries whose type is available for allocation.
    pub usable_region_count: usize,
    /// Number of entries whose type is not available.
    pub reserved_region_count: usize,
    /// Allocator bitmap capacity in frames for this specialization.
    pub capacity_frames: usize,
    /// Number of frames tracked by the allocator.
    pub total_tracked_frames: usize,
    /// Frames covered by available regions before kernel/reserved reservations.
    pub available_frames: usize,
    /// Permanently reserved frames within the tracked span.
    pub reserved_frames: usize,
    /// Free frames currently available for allocation.
    pub allocatable_frames: usize,
    /// Outward-aligned kernel physical image start.
    pub kernel_start: PhysAddr,
    /// Outward-aligned kernel physical image end (exclusive).
    pub kernel_end: PhysAddr,
}

/// Compute the physical kernel image range from a validated Limine executable
/// address response and linker virtual symbols.
///
/// Never assumes identity mapping or a fixed HHDM offset; the virtual-to-
/// physical slide comes solely from the bootloader response.
pub fn compute_kernel_physical_range(
    kernel_start_vaddr: u64,
    kernel_end_vaddr: u64,
    executable: &LimineExecutableAddressResponse,
) -> Result<(PhysAddr, PhysAddr), BootstrapError> {
    if executable.physical_base > MAX_PHYS_ADDR as u64 {
        return Err(BootstrapError::InvalidExecutableAddress);
    }
    if kernel_end_vaddr <= kernel_start_vaddr {
        return Err(BootstrapError::InvalidKernelRange);
    }
    if kernel_start_vaddr < executable.virtual_base {
        return Err(BootstrapError::InvalidKernelRange);
    }
    let start_offset = kernel_start_vaddr
        .checked_sub(executable.virtual_base)
        .ok_or(BootstrapError::InvalidKernelRange)?;
    let end_offset = kernel_end_vaddr
        .checked_sub(executable.virtual_base)
        .ok_or(BootstrapError::InvalidKernelRange)?;
    let phys_start = executable
        .physical_base
        .checked_add(start_offset)
        .ok_or(BootstrapError::AddressOverflow)?;
    let phys_end = executable
        .physical_base
        .checked_add(end_offset)
        .ok_or(BootstrapError::AddressOverflow)?;
    if phys_start >= phys_end || phys_end > MAX_PHYS_ADDR as u64 {
        return Err(BootstrapError::InvalidKernelRange);
    }
    let start = usize::try_from(phys_start).map_err(|_| BootstrapError::InvalidKernelRange)?;
    let end = usize::try_from(phys_end).map_err(|_| BootstrapError::InvalidKernelRange)?;
    Ok((PhysAddr(start), PhysAddr(end)))
}

/// Initialize the production [`FrameAllocator`] from a validated boot map.
///
/// The allocator itself remains the single source of truth for reservations,
/// capacity checks, availability, and accounting. All map/kernel validation
/// happens before mutating the allocator, so failure leaves a previously
/// initialized allocator unchanged.
pub fn initialize_allocator<const BITMAP_WORDS: usize, const MAX_ENTRIES: usize>(
    allocator: &mut FrameAllocator<BITMAP_WORDS>,
    map: &BootMemoryMap<MAX_ENTRIES>,
    kernel_start: PhysAddr,
    kernel_end: PhysAddr,
) -> Result<BootstrapReport, BootstrapError> {
    let (rounded_kernel_start, rounded_kernel_end) =
        kernel_reservation_bounds(kernel_start, kernel_end)?;

    // Validate the complete map and rounded kernel reservation before the
    // allocator mutates any of its state.
    allocator.init_from_map(map.regions(), rounded_kernel_start, rounded_kernel_end)?;

    Ok(BootstrapReport {
        entry_count: map.len(),
        usable_region_count: map.usable_region_count(),
        reserved_region_count: map.reserved_region_count(),
        capacity_frames: FrameAllocator::<BITMAP_WORDS>::capacity_frames(),
        total_tracked_frames: allocator.total_frame_count(),
        available_frames: map.available_frames(),
        reserved_frames: allocator.reserved_frame_count(),
        allocatable_frames: allocator.free_frame_count(),
        kernel_start: rounded_kernel_start,
        kernel_end: rounded_kernel_end,
    })
}

fn kernel_reservation_bounds(
    kernel_start: PhysAddr,
    kernel_end: PhysAddr,
) -> Result<(PhysAddr, PhysAddr), BootstrapError> {
    if kernel_end.0 < kernel_start.0
        || kernel_start.0 > MAX_PHYS_ADDR
        || kernel_end.0 > MAX_PHYS_ADDR
    {
        return Err(BootstrapError::InvalidKernelRange);
    }
    if kernel_end.0 == kernel_start.0 {
        return Ok((kernel_start, kernel_end));
    }
    let aligned_start =
        checked_align_down(kernel_start.0, PAGE_SIZE).ok_or(BootstrapError::InvalidAlignment)?;
    let aligned_end =
        checked_align_up(kernel_end.0, PAGE_SIZE).ok_or(BootstrapError::InvalidAlignment)?;
    if aligned_start > MAX_PHYS_ADDR || aligned_end > MAX_PHYS_ADDR {
        return Err(BootstrapError::InvalidKernelRange);
    }
    Ok((PhysAddr(aligned_start), PhysAddr(aligned_end)))
}
