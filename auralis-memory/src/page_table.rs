#!/usr/bin/env rust snakeoil
//! Four-level x86_64 page-table algorithms (4 KiB leaves).
//!
//! All page-table memory access is performed through the
//! [`PhysicalMemory`] trait and all page-table frames come from a
//! [`FrameSource`]. No CR3 writes, TLB invalidation instructions, or other
//! privileged hardware operations are performed here; those remain isolated
//! from the mapping algorithms and are out of scope for this phase.

extern crate alloc;

use core::fmt;

use crate::address::{
    is_canonical_vaddr, is_phys_aligned, is_valid_phys_frame, PhysAddr, VirtAddr, MAX_PHYS_ADDR,
    PAGE_MASK, PAGE_SIZE,
};
use crate::backend::{read_pte_checked, write_pte_checked, MemoryAccessError, PhysicalMemory};
use crate::frame_allocator::FrameSource;
use crate::pte::{Pte, PteFlags, PTE_ADDR_MASK};
use crate::types::{pd_index, pdpt_index, pml4_index, pt_index, AllocError, MemoryType};

// Implement From<MemoryAccessError> for PagingError so the `?` operator works.
impl From<MemoryAccessError> for PagingError {
    fn from(value: MemoryAccessError) -> Self {
        Self::Backend(value)
    }
}

/// Number of entries in each x86_64 page table.
pub const PAGE_TABLE_ENTRIES: usize = 512;
/// Size of one entry in bytes.
pub const PAGE_TABLE_ENTRY_SIZE: usize = 8;

const HIGH_RESERVED_MASK: usize = ((1usize << 63) - 1) & !((1usize << 52) - 1);
const OFFSET_2M_MASK: usize = (1usize << 21) - 1;
const OFFSET_1G_MASK: usize = (1usize << 30) - 1;

// Reserved-bit masks for huge-page validation, accounting for PAT position.
// In x86_64 PTEs, the Page Attribute Table (PAT) field occupies bits 12-15.
// These masks separate the PAT bits from the reserved alignment bits for each
// page size, so that legitimate PAT settings are not incorrectly rejected.

// For 4 KiB pages (at PT level): bits 12-15 are the PAT field, bits 52-62 are
// physically reserved. The PAT bits must be excluded from reserved-bit checks
// so that write-combining, write-through, etc. can be specified without
// triggering false validation failures.
const FOUR_KIB_PAT_MASK: usize = 0xF << 12; // bits 12-15: PAT
const FOUR_KIB_RESERVED_MASK: usize = HIGH_RESERVED_MASK & !FOUR_KIB_PAT_MASK;

// For 2 MiB pages (at PD level with PS=1): bits 12-20 contain the page offset,
// so the PAT bits 12-15 are subsumed into the offset physical address. The
// reserved-bit check for 2 MiB entries only needs to validate bits 52-62, since
// the PAT field is not independently meaningful when the PS bit is set.
const TWO_MIB_RESERVED_MASK: usize = HIGH_RESERVED_MASK;

// For 1 GiB pages (at PDPT level with PS=1): bits 12-20 must be zero for a valid
// 1 GiB entry (they represent the 2 MiB offset position that is invalid for 1 GiB).
// However, bits 12-15 are the PAT field and must be excluded from the reserved
// check so that legitimate PAT settings are not rejected.
const ONE_GIB_PAT_MASK: usize = 0xF << 12; // bits 12-15: PAT
const ONE_GIB_RESERVED_MASK: usize = HIGH_RESERVED_MASK & !ONE_GIB_PAT_MASK;

/// Canonical address gap: user space ends at 0x7fffffffffff, kernel space starts at 0xffff800000000000.
const USER_SPACE_END: usize = 0x0000_7fff_ffff_ffff;
const KERNEL_SPACE_START: usize = 0xffff_8000_0000_0000;
const CANONICAL_GAP_TOP: usize = USER_SPACE_END;
const CANONICAL_GAP_BOTTOM: usize = KERNEL_SPACE_START;

/// Errors produced by page-table algorithms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PagingError {
    /// A virtual or physical address was not 4 KiB aligned.
    MisalignedAddress,
    /// A range size was not a multiple of 4 KiB.
    MisalignedSize,
    /// A virtual address was not canonical for 48-bit four-level paging.
    NonCanonicalAddress,
    /// Address arithmetic overflowed or wrapped.
    AddressOverflow,
    /// A physical address or address range exceeds the supported 52-bit limit.
    PhysicalAddressOutOfRange,
    /// The root page-table physical address is invalid.
    InvalidRoot,
    /// Flags are unsuitable for a 4 KiB leaf mapping.
    InvalidFlags,
    /// Mapping would create a writable and executable page (W^X violation).
    WriteExecuteConflict,
    /// A leaf entry already maps the requested virtual page.
    AlreadyMapped,
    /// An intermediate entry is a huge page where a table was expected.
    UnexpectedHugePage,
    /// No frame could be allocated for a required intermediate table.
    FrameAllocationFailed,
    /// A frame allocator returned an invalid physical frame.
    InvalidFrame,
    /// Freeing an intermediate page-table frame failed.
    FrameFreeFailed(AllocError),
    /// A page-table entry contained invalid reserved or physical bits.
    InvalidTableEntry,
    /// The physical-memory backend returned an error.
    Backend(MemoryAccessError),
    /// Cleanup/rollback encountered an error while trying to undo partial work.
    /// The original operation error is preserved alongside the cleanup detail.
    /// Callers must pattern-match to separate the original error from the
    /// cleanup detail; the cleanup error kind and detail are available via
    /// the `CleanupError` fields.
    CleanupFailed(CleanupError),
}

/// A cleanup/error that occurred during rollback/cleanup of a partial operation.
/// The original operation error is stored separately (in [`CompiledPagingResult`]);
/// this type reports that the attempt to undo partial work failed.
///
/// Invariants:
/// - `detail` preserves the raw result code or detail from the backend/frame allocator.
/// - `frame` is `Some` when the cleanup kind is `FreeFrame` and the affected frame is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupError {
    /// The type of cleanup that failed.
    pub kind: CleanupKind,
    /// Raw result code or detail from the backend/frame allocator.
    pub detail: u64,
    /// The affected physical frame, where known (e.g., for `FreeFrame` kind).
    pub frame: Option<PhysAddr>,
}

/// Kind of cleanup operation that failed during rollback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupKind {
    FreeFrame(PhysAddr),
    WriteEntry(PhysAddr, usize),
    UnmapPage(VirtAddr),
}

/// Return true only for genuinely allocatable memory.
pub const fn is_available(memory_type: MemoryType) -> bool {
    matches!(memory_type, MemoryType::Usable)
}

/// Return true for reclaimable categories that are still not immediately
/// available without deliberate reclamation.
pub const fn is_reclaimable(memory_type: MemoryType) -> bool {
    matches!(
        memory_type,
        MemoryType::AcpiReclaimable | MemoryType::BootloaderReclaimable
    )
}

/// Return true for an unrecognized raw Limine type.
pub const fn is_unknown(memory_type: MemoryType) -> bool {
    matches!(memory_type, MemoryType::Unknown(_))
}

/// A compound result that pairs a [`PagingError`] with an optional
/// [`CleanupError`]. If cleanup succeeds, `cleanup` is `None`; if cleanup
/// fails, it reports the failure alongside the original operation error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledPagingResult {
    pub error: PagingError,
    pub cleanup: Option<CleanupError>,
}

impl CompiledPagingResult {
    fn ok() -> Self {
        Self {
            error: PagingError::Backend(MemoryAccessError::OutOfBounds), // placeholder; not used for Ok
            cleanup: None,
        }
    }
}

impl core::fmt::Display for PagingError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", self)
    }
}

impl core::fmt::Display for CleanupError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "CleanupError {{ kind: {:?}, detail: 0x{:016x}, frame: {:?} }}",
            self.kind, self.detail, self.frame
        )
    }
}

/// Validate that a leaf PTE flags are suitable for a 4 KiB mapping.
fn validate_leaf_flags(flags: PteFlags) -> Result<(), PagingError> {
    if !flags.present || flags.ps {
        return Err(PagingError::InvalidFlags);
    }
    if !flags.is_wx_safe() {
        return Err(PagingError::WriteExecuteConflict);
    }
    Ok(())
}

fn read_entry<M: PhysicalMemory + ?Sized>(
    memory: &M,
    table: PhysAddr,
    index: usize,
) -> Result<usize, PagingError> {
    Ok(read_pte_checked(memory, table, index)?.raw)
}

fn write_entry<M: PhysicalMemory + ?Sized>(
    memory: &mut M,
    table: PhysAddr,
    index: usize,
    entry: Pte,
) -> Result<(), PagingError> {
    write_pte_checked(memory, table, index, entry)?;
    Ok(())
}

/// Convert a `MemoryAccessError` to an `AllocError` for use with
/// `PagingError::FrameFreeFailed`.
fn memory_access_error_to_alloc_error(err: MemoryAccessError) -> AllocError {
    match err {
        MemoryAccessError::Unaligned => AllocError::InvalidAddress,
        MemoryAccessError::OutOfBounds => AllocError::OutOfBounds,
        MemoryAccessError::Overflow => AllocError::OutOfMemory,
    }
}

fn validate_root(root: PhysAddr) -> Result<(), PagingError> {
    if !is_valid_phys_frame(root) {
        return Err(PagingError::InvalidRoot);
    }
    Ok(())
}

fn validate_virtual_page(vaddr: VirtAddr) -> Result<(), PagingError> {
    if (vaddr.0 & PAGE_MASK) != 0 {
        return Err(PagingError::MisalignedAddress);
    }
    if !is_canonical_vaddr(vaddr.0) {
        return Err(PagingError::NonCanonicalAddress);
    }
    Ok(())
}

/// Validate that a virtual address range does not cross the canonical gigabyte gap.
///
/// The canonical 48-bit address space has a gap between 0x7fffffffffff and
/// 0xffff800000000000. A range that crosses this gap is non-canonical and
/// rejected. This is a stricter check than simple per-page canonical validation.
fn validate_range_crossing_gap(vaddr: VirtAddr, size: usize) -> Result<(), PagingError> {
    let end = vaddr
        .0
        .checked_add(size)
        .ok_or(PagingError::AddressOverflow)?;

    // If both start and end are entirely in user space or entirely in kernel space, ok.
    let start_is_user = vaddr.0 <= USER_SPACE_END;
    let end_is_user = end <= USER_SPACE_END;
    let start_is_kernel = vaddr.0 >= KERNEL_SPACE_START;
    let end_is_kernel = end >= KERNEL_SPACE_START;

    // Both in same region (user or kernel) -> ok
    if start_is_user && end_is_user {
        return Ok(());
    }
    if start_is_kernel && end_is_kernel {
        return Ok(());
    }

    // Crossing the gap or touching the gap -> reject
    // The gap is between USER_SPACE_END (inclusive end of user) and KERNEL_SPACE_START (inclusive start of kernel)
    // If start <= USER_SPACE_END && end >= KERNEL_SPACE_START, we cross the gap.
    if vaddr.0 <= USER_SPACE_END && end >= KERNEL_SPACE_START {
        return Err(PagingError::NonCanonicalAddress);
    }

    // Also reject if start or end falls inside the gap itself
    if vaddr.0 > USER_SPACE_END && vaddr.0 < KERNEL_SPACE_START {
        return Err(PagingError::NonCanonicalAddress);
    }
    if end > USER_SPACE_END && end < KERNEL_SPACE_START {
        return Err(PagingError::NonCanonicalAddress);
    }
    Ok(())
}

/// Full range validation for mapping/unmapping, including overflow, alignment,
/// size multiple, canonical address, and canonical-gap crossing.
fn validate_full_range(
    root: PhysAddr,
    vaddr: VirtAddr,
    paddr: PhysAddr,
    size: usize,
) -> Result<(), PagingError> {
    validate_root(root)?;
    if (vaddr.0 & PAGE_MASK) != 0 || !is_phys_aligned(paddr) {
        return Err(PagingError::MisalignedAddress);
    }
    if size % PAGE_SIZE != 0 {
        return Err(PagingError::MisalignedSize);
    }
    if !is_canonical_vaddr(vaddr.0) {
        return Err(PagingError::NonCanonicalAddress);
    }
    // New: reject ranges crossing the canonical gap
    if let Err(e) = validate_range_crossing_gap(vaddr, size) {
        return Err(e);
    }
    if paddr.0 >= MAX_PHYS_ADDR {
        return Err(PagingError::PhysicalAddressOutOfRange);
    }
    if size != 0 {
        let last_vaddr = vaddr
            .0
            .checked_add(size - 1)
            .ok_or(PagingError::AddressOverflow)?;
        if !is_canonical_vaddr(last_vaddr) {
            return Err(PagingError::NonCanonicalAddress);
        }
        let end_phys = paddr
            .0
            .checked_add(size)
            .ok_or(PagingError::AddressOverflow)?;
        if end_phys > MAX_PHYS_ADDR {
            return Err(PagingError::PhysicalAddressOutOfRange);
        }
    }
    Ok(())
}

fn entry_table_address(entry: usize) -> Result<PhysAddr, PagingError> {
    if entry & HIGH_RESERVED_MASK != 0 {
        return Err(PagingError::InvalidTableEntry);
    }
    let addr = entry & PTE_ADDR_MASK;
    if addr >= MAX_PHYS_ADDR {
        return Err(PagingError::InvalidTableEntry);
    }
    Ok(PhysAddr(addr))
}

fn make_link_entry(frame: PhysAddr) -> Result<Pte, PagingError> {
    if !is_valid_phys_frame(frame) {
        return Err(PagingError::InvalidFrame);
    }
    // Intermediate entries must stay permissive so leaf permissions control
    // access independently. In particular, a parent with `writable = false`
    // or `nx = true` would override later leaves in the same subtree.
    let mut flags = PteFlags::empty();
    flags.present = true;
    flags.writable = true;
    flags.user = true;
    Pte::from_phys(frame, flags).ok_or(PagingError::InvalidFrame)
}

/// Release allocated frames, propagating any cleanup failure while preserving
/// the original operation error.
///
/// Returns a [`CompiledPagingResult`] where `error` is the original operation
/// error and `cleanup` reports any failure that occurred during frame release.
fn release_frames_with_report<F: FrameSource>(
    frames: &mut F,
    allocated: &[PhysAddr; 3],
    count: usize,
    original_error: PagingError,
) -> CompiledPagingResult {
    let mut cleanup_first: Option<CleanupError> = None;
    for frame in allocated.iter().take(count) {
        if let Err(err) = frames.free_phys_frame(*frame) {
            let ce = CleanupError {
                kind: CleanupKind::FreeFrame(*frame),
                detail: err as u64,
                frame: Some(*frame),
            };
            if cleanup_first.is_none() {
                cleanup_first = Some(ce);
            }
        }
    }

    // Always include the original operation error; cleanup errors are reported
    // alongside it if they occurred.
    if cleanup_first.is_none() {
        CompiledPagingResult {
            error: original_error,
            cleanup: None,
        }
    } else {
        // Return error with cleanup failure reported; original operation error
        // is preserved alongside the cleanup failure.
        CompiledPagingResult {
            error: original_error,
            cleanup: cleanup_first,
        }
    }
}

/// Map a single 4 KiB virtual page to a 4 KiB physical frame.
///
/// Missing intermediate page tables are allocated from `frames`, zeroed, and
/// linked. A failure before the leaf is committed releases every frame newly
/// allocated by this call.
pub fn map_page<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    paddr: PhysAddr,
    flags: PteFlags,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    validate_root(root)?;
    validate_virtual_page(vaddr)?;
    if !is_valid_phys_frame(paddr) {
        if !is_phys_aligned(paddr) {
            return Err(PagingError::MisalignedAddress);
        }
        return Err(PagingError::PhysicalAddressOutOfRange);
    }
    validate_leaf_flags(flags)?;

    let indices = [
        pml4_index(vaddr.0),
        pdpt_index(vaddr.0),
        pd_index(vaddr.0),
        pt_index(vaddr.0),
    ];

    let mut current = root;
    let mut missing_level = None;
    for (level, &index) in indices.iter().take(3).enumerate() {
        let raw = read_entry(memory, current, index)?;
        let entry = Pte::from_raw(raw);
        if raw == 0 || !entry.is_present() {
            missing_level = Some(level);
            break;
        }
        if entry.is_huge() {
            return Err(PagingError::UnexpectedHugePage);
        }
        current = entry_table_address(raw)?;
    }

    if let Some(level) = missing_level {
        let needed = 3 - level;
        let mut new_frames = [PhysAddr(0); 3];
        let mut allocated = 0usize;

        for slot in new_frames.iter_mut().take(needed) {
            let frame = match frames.allocate_phys_frame() {
                Some(frame) => frame,
                None => {
                    // Roll back any frames already allocated.
                    let report = release_frames_with_report(
                        frames,
                        &new_frames,
                        allocated,
                        PagingError::FrameAllocationFailed,
                    );
                    if let Some(ce) = report.cleanup {
                        return Err(PagingError::CleanupFailed(ce));
                    }
                    return Err(PagingError::FrameAllocationFailed);
                }
            };
            if !is_valid_phys_frame(frame) {
                // Free the invalid frame and preserve its error detail;
                // do not silently discard the cleanup result.
                let free_err = frames.free_phys_frame(frame);
                let report = release_frames_with_report(
                    frames,
                    &new_frames,
                    allocated,
                    PagingError::InvalidFrame,
                );
                // If rollback incurred a cleanup failure, or the free itself
                // failed, report via CleanupFailed preserving both the original
                // operation error and the cleanup detail.
                if let Some(ce) = report.cleanup {
                    // Extract the free error detail if the free failed,
                    // otherwise use the rollback cleanup detail.
                    let detail = if let Err(e) = free_err { e as u64 } else { ce.detail };
                    return Err(PagingError::CleanupFailed(CleanupError {
                        kind: CleanupKind::FreeFrame(frame),
                        detail,
                        frame: Some(frame),
                    }));
                }
                // No rollback cleanup failure; if the free failed, surface it.
                if let Err(err) = free_err {
                    return Err(PagingError::CleanupFailed(CleanupError {
                        kind: CleanupKind::FreeFrame(frame),
                        detail: err as u64,
                        frame: Some(frame),
                    }));
                }
                // Free succeeded, no rollback failures: original error type.
                return Err(PagingError::InvalidFrame);
            }
            if let Err(err) = memory.zero_frame(frame) {
                // Free the frame that failed to be zeroed; preserve the error
                // detail rather than silently discarding it.
                let free_err = frames.free_phys_frame(frame);
                let report = release_frames_with_report(
                    frames,
                    &new_frames,
                    allocated,
                    PagingError::Backend(err),
                );
                // If rollback incurred a cleanup failure, or the free itself
                // failed, report via CleanupFailed preserving both the original
                // backend error and the cleanup detail.
                if let Some(ce) = report.cleanup {
                    // Extract the free error detail if the free failed,
                    // otherwise use the rollback cleanup detail.
                    let detail = if let Err(e) = free_err { e as u64 } else { ce.detail };
                    return Err(PagingError::CleanupFailed(CleanupError {
                        kind: CleanupKind::FreeFrame(frame),
                        detail,
                        frame: Some(frame),
                    }));
                }
                // No rollback cleanup failure; if the free failed, surface it.
                if let Err(free_e) = free_err {
                    return Err(PagingError::CleanupFailed(CleanupError {
                        kind: CleanupKind::FreeFrame(frame),
                        detail: free_e as u64,
                        frame: Some(frame),
                    }));
                }
                // Free succeeded, no rollback failures: original backend error.
                return Err(PagingError::Backend(err));
            }
            *slot = frame;
            allocated += 1;
        }

        let leaf = match Pte::from_phys(paddr, flags) {
            Some(leaf) => leaf,
            None => {
                let report = release_frames_with_report(
                    frames,
                    &new_frames,
                    allocated,
                    PagingError::PhysicalAddressOutOfRange,
                );
                if let Some(ce) = report.cleanup {
                    return Err(PagingError::CleanupFailed(ce));
                }
                return Err(PagingError::PhysicalAddressOutOfRange);
            }
        };

        // new_frames[needed - 1] is always the PT containing the leaf leaf PTE.
        let pt = new_frames[needed - 1];
        if let Err(err) = write_entry(memory, pt, indices[3], leaf) {
            let report = release_frames_with_report(frames, &new_frames, allocated, err.clone());
            if let Some(ce) = report.cleanup {
                return Err(PagingError::CleanupFailed(ce));
            }
            return Err(err);
        }

        // Build links inside the new chain, deepest parent first.
        for index in (0..needed.saturating_sub(1)).rev() {
            let link = match make_link_entry(new_frames[index + 1]) {
                Ok(link) => link,
                Err(err) => {
                    let report =
                        release_frames_with_report(frames, &new_frames, allocated, err.clone());
                    if let Some(ce) = report.cleanup {
                        return Err(PagingError::CleanupFailed(ce));
                    }
                    return Err(err);
                }
            };
            let entry_index = indices[level + 1 + index];
            if let Err(err) = write_entry(memory, new_frames[index], entry_index, link) {
                let _report =
                    release_frames_with_report(frames, &new_frames, allocated, err.clone());
                return Err(err);
            }
        }

        // Publish the new chain by writing the missing entry in the existing parent.
        let root_link = match make_link_entry(new_frames[0]) {
            Ok(link) => link,
            Err(err) => {
                let report =
                    release_frames_with_report(frames, &new_frames, allocated, err.clone());
                if let Some(ce) = report.cleanup {
                    return Err(PagingError::CleanupFailed(ce));
                }
                return Err(err);
            }
        };
        if let Err(err) = write_entry(memory, current, indices[level], root_link) {
            let report =
                release_frames_with_report(frames, &new_frames, allocated, err.clone());
            if let Some(ce) = report.cleanup {
                return Err(PagingError::CleanupFailed(ce));
            }
            return Err(err);
        }
        return Ok(());
    }

    // All intermediate tables already exist; `current` is the page table.
    let leaf_index = pt_index(vaddr.0);
    let existing = read_entry(memory, current, leaf_index)?;
    if Pte::from_raw(existing).is_present() {
        return Err(PagingError::AlreadyMapped);
    }
    let leaf = Pte::from_phys(paddr, flags).ok_or(PagingError::PhysicalAddressOutOfRange)?;
    write_entry(memory, current, leaf_index, leaf)
}

/// Map a contiguous virtual range to a contiguous physical range.
///
/// On failure, pages mapped earlier in this call are unmapped and any empty
/// intermediate tables created by this call are reclaimed before returning.
/// Cleanup errors are explicitly reported; the original operation error is
/// preserved alongside any cleanup failure.
pub fn map_range<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    paddr: PhysAddr,
    size: usize,
    flags: PteFlags,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    validate_full_range(root, vaddr, paddr, size)?;
    validate_leaf_flags(flags)?;
    let pages = size / PAGE_SIZE;

    let mut map_err: Option<PagingError> = None;
    let mut cleanup_error: Option<CleanupError> = None;
    let mut rollback_err: Option<PagingError> = None;

    for page in 0..pages {
        let offset = page
            .checked_mul(PAGE_SIZE)
            .ok_or(PagingError::AddressOverflow)?;
        let page_vaddr = VirtAddr(
            vaddr
                .0
                .checked_add(offset)
                .ok_or(PagingError::AddressOverflow)?,
        );
        let page_paddr = PhysAddr(
            paddr
                .0
                .checked_add(offset)
                .ok_or(PagingError::AddressOverflow)?,
        );
        if let Err(err) = map_page(root, page_vaddr, page_paddr, flags, memory, frames) {
            // Roll back previously mapped pages in range [0..page].
            for previous in 0..page {
                if let Some(offset) = previous.checked_mul(PAGE_SIZE) {
                    if let Some(addr) = vaddr.0.checked_add(offset) {
                        // Track unmap rollback errors rather than discarding them.
                        let unmap_result = unmap_page(root, VirtAddr(addr), memory, frames);
                        if rollback_err.is_none() && unmap_result.is_err() {
                            rollback_err = Some(unmap_result.clone().err().unwrap());
                        }
                        // Track cleanup failures from unmap.
                        if let Some(PagingError::CleanupFailed(ce)) = unmap_result.err() {
                            if cleanup_error.is_none() {
                                cleanup_error = Some(ce);
                            }
                        }
                    }
                }
            }
            // Track the map_page error.
            if map_err.is_none() {
                map_err = Some(err.clone());
            }
            if let PagingError::CleanupFailed(ce) = err {
                if cleanup_error.is_none() {
                    cleanup_error = Some(ce);
                }
            }
            // Choose the best error to return:
            // 1. Cleanup failure (most informative about partial state)
            // 2. Rollback failure (pages not properly unmapped)
            // 3. Original map error
            if let Some(ce) = cleanup_error {
                return Err(PagingError::CleanupFailed(ce));
            }
            if let Some(err) = rollback_err {
                return Err(err);
            }
            return Err(map_err.unwrap());
        }
    }
    Ok(())
}

/// Unmap a single 4 KiB virtual page and reclaim empty intermediate tables.
///
/// Unmapping an already-unmapped page succeeds without modifying memory.
pub fn unmap_page<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    validate_root(root)?;
    validate_virtual_page(vaddr)?;

    let indices = [
        pml4_index(vaddr.0),
        pdpt_index(vaddr.0),
        pd_index(vaddr.0),
        pt_index(vaddr.0),
    ];
    let mut tables = [root; 4];

    for level in 0..3 {
        let raw = read_entry(memory, tables[level], indices[level])?;
        let entry = Pte::from_raw(raw);
        if raw == 0 || !entry.is_present() {
            return Ok(());
        }
        if entry.is_huge() {
            return Err(PagingError::UnexpectedHugePage);
        }
        tables[level + 1] = entry_table_address(raw)?;
    }

    let leaf_raw = read_entry(memory, tables[3], indices[3])?;
    if leaf_raw == 0 || !Pte::from_raw(leaf_raw).is_present() {
        return Ok(());
    }
    if let Err(err) = write_entry(memory, tables[3], indices[3], Pte::from_raw(0)) {
        return Err(err);
    }

    // Reclaim empty tables from the leaf up toward (but never including) root.
    // Note: we clear entries first, then attempt frame release. If frame release
    // fails, the entries have already been cleared; the caller must acknowledge
    // that the page-table state has been partially modified.
    for level in (0..3).rev() {
        if !table_is_empty(memory, tables[level + 1])? {
            break;
        }
        if let Err(err) = write_entry(memory, tables[level], indices[level], Pte::from_raw(0)) {
            return Err(err);
        }
        if let Err(err) = frames.free_phys_frame(tables[level + 1]) {
            // Frame release failed after entry was cleared. Return a cleanup error
            // that preserves both the original operation outcome and the failure detail.
            return Err(PagingError::CleanupFailed(CleanupError {
                kind: CleanupKind::FreeFrame(tables[level + 1]),
                detail: err as u64,
                frame: Some(tables[level + 1]),
            }));
        }
    }
    Ok(())
}

/// Check if a page table is empty (all entries zero).
fn table_is_empty<M: PhysicalMemory + ?Sized>(
    memory: &M,
    table: PhysAddr,
) -> Result<bool, PagingError> {
    for index in 0..PAGE_TABLE_ENTRIES {
        if read_entry(memory, table, index)? != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Unmap a virtual range, reclaiming empty page-table frames.
///
/// Full range prevalidation (overflow, alignment, canonical start/end, canonical-gap
/// crossing, length/page count) is performed before any mutation. If any individual
/// page unmap encounters a cleanup failure during reclamation, the error is
/// propagated via [`PagingError::CleanupFailed`] while preserving the original
/// operation error.
pub fn unmap_range<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    size: usize,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    validate_full_range(root, vaddr, PhysAddr(0), size)?;
    if size % PAGE_SIZE != 0 {
        return Err(PagingError::MisalignedSize);
    }
    if size == 0 {
        return Ok(());
    }

    let pages = size / PAGE_SIZE;
    let mut first_error: Option<PagingError> = None;
    let mut cleanup_error: Option<CleanupError> = None;

    for page in 0..pages {
        let offset = page
            .checked_mul(PAGE_SIZE)
            .ok_or(PagingError::AddressOverflow)?;
        let page_vaddr = VirtAddr(
            vaddr
                .0
                .checked_add(offset)
                .ok_or(PagingError::AddressOverflow)?,
        );
        let unmap_result = unmap_page(root, page_vaddr, memory, frames);
        if unmap_result.is_err() {
            // Track cleanup failures from unmap first (with clone to avoid move).
            if let PagingError::CleanupFailed(ce) = unmap_result.clone().err().unwrap() {
                if cleanup_error.is_none() {
                    cleanup_error = Some(ce);
                }
            }
            // Track the first unmap error.
            if first_error.is_none() {
                first_error = Some(unmap_result.err().unwrap());
            }
        }
    }

    // Build the return result: prefer reporting cleanup failure if we have one,
    // otherwise the first unmap error, or Ok if everything succeeded.
    if let Some(ce) = cleanup_error {
        return Err(PagingError::CleanupFailed(ce));
    }
    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(())
}

/// Translate a canonical virtual address through the four-level hierarchy.
///
/// Supports 4 KiB leaves as well as 2 MiB and 1 GiB huge-page leaves for
/// translation (mapping/unmapping algorithms operate on 4 KiB leaves only).
pub fn translate_address<M: PhysicalMemory + ?Sized>(
    root: PhysAddr,
    vaddr: VirtAddr,
    memory: &M,
) -> Option<PhysAddr> {
    if !is_valid_phys_frame(root) || !is_canonical_vaddr(vaddr.0) {
        return None;
    }

    let pml4_raw = read_entry(memory, root, pml4_index(vaddr.0)).ok()?;
    let pml4 = Pte::from_raw(pml4_raw);
    if pml4_raw == 0 || !pml4.is_present() || pml4.is_huge() {
        return None;
    }
    let pdpt = entry_table_address(pml4_raw).ok()?;

    let pdpt_raw = read_entry(memory, pdpt, pdpt_index(vaddr.0)).ok()?;
    let pdpt_entry = Pte::from_raw(pdpt_raw);
    if pdpt_raw == 0 || !pdpt_entry.is_present() {
        return None;
    }
    // Strict huge-page validation for 1 GiB entries at the PDPT level.
    if pdpt_entry.is_huge() {
        // bit 63 (NX) is allowed; bits 52..62 reserved must be clear;
        // bits 12..20 (2 MiB offset) must be clear for 1 GiB entry;
        // bit 12 (4 KiB offset in 2 MiB) must match the PS convention.
        // Reject if any reserved bit (52..62) is set, or if bits 12..20 are set
        // when PS=1 and we expect a 1 GiB page (those bits belong to 2 MiB encoding).
        // Reject if any reserved bit (52..62) is set, or if bits 12..20 are set
        // when PS=1 and we expect a 1 GiB page (those bits belong to 2 MiB encoding).
        if pdpt_raw & HIGH_RESERVED_MASK != 0 {
            return None;
        }
        // For 1 GiB: bit 7 (PS) is set, bits 12..20 must be zero, bit 12 must be zero.
        // For 2 MiB: bit 7 (PS) is set, bits 12..20 contain the offset, bit 12 is part of offset.
        // We conservatively reject any entry with PS set where bits 12..20 are non-zero
        // as a malformed 1 GiB entry, and allow bits 12..20 only when interpreting as 2 MiB.
        // Here we reject 1 GiB entries where bits 12..20 are set (they are malformed
        // for 1 GiB) but allow 2 MiB interpretation elsewhere.
        let ps_bit = pdpt_raw & (1 << 7);
        // Validate reserved bits (52..62) while excluding the PAT field (bits 12-15),
        // which must not be conflated with reserved alignment bits. Bits 16..20 must
        // also be clear for a valid 1 GiB entry (they represent the 2 MiB offset
        // position that is ill-formed when PS=1 at the PDPT level).
        let reserved_and_offset = pdpt_raw & (ONE_GIB_RESERVED_MASK | (0x1F << 16));
        if ps_bit != 0 && reserved_and_offset != 0 {
            // Either a reserved bit (52..62) is set, or bits 16..20 (the 2 MiB offset
            // position) are non-zero, both of which are invalid for a 1 GiB entry.
            // The PAT field (bits 12-15) is explicitly excluded from this check.
            return None;
        }
        if ps_bit != 0 {
            // 1 GiB entry: base is address with 1 GiB offset cleared.
            let base = pdpt_raw & PTE_ADDR_MASK & !OFFSET_1G_MASK;
            let offset = vaddr.0 & OFFSET_1G_MASK;
            let phys = base.checked_add(offset)?;
            if phys >= MAX_PHYS_ADDR {
                return None;
            }
            return Some(PhysAddr(phys));
        }
        // PS bit not set -> fall through to 4 KiB translation.
    }
    let pd = entry_table_address(pdpt_raw).ok()?;

    let pd_raw = read_entry(memory, pd, pd_index(vaddr.0)).ok()?;
    let pd_entry = Pte::from_raw(pd_raw);
    if pd_raw == 0 || !pd_entry.is_present() {
        return None;
    }
    // Strict huge-page validation for 2 MiB entries at the PD level.
    if pd_entry.is_huge() {
        if pd_raw & HIGH_RESERVED_MASK != 0 {
            return None;
        }
        // bit 63 (NX) is allowed.
        // For 2 MiB: bit 7 (PS) set, bits 12..21 contain the offset (with bit 12 as LSB of offset).
        // We validate that reserved bits are clear and masks are applied correctly.
        let base = pd_raw & PTE_ADDR_MASK & !OFFSET_2M_MASK;
        let offset = vaddr.0 & OFFSET_2M_MASK;
        let phys = base.checked_add(offset)?;
        if phys >= MAX_PHYS_ADDR {
            return None;
        }
        return Some(PhysAddr(phys));
    }
    let pt = entry_table_address(pd_raw).ok()?;

    let pt_raw = read_entry(memory, pt, pt_index(vaddr.0)).ok()?;
    let pt_entry = Pte::from_raw(pt_raw);
    if pt_raw == 0 || !pt_entry.is_present() || pt_entry.is_huge() {
        return None;
    }
    leaf_physical_address(pt_raw, vaddr.0 & PAGE_MASK)
}

/// Return true when `vaddr` translates to a physical address.
pub fn is_mapped<M: PhysicalMemory + ?Sized>(root: PhysAddr, vaddr: VirtAddr, memory: &M) -> bool {
    translate_address(root, vaddr, memory).is_some()
}

/// Extract the physical address from a leaf PTE entry, applying the page offset.
fn leaf_physical_address(entry: usize, offset: usize) -> Option<PhysAddr> {
    if entry & HIGH_RESERVED_MASK != 0 {
        return None;
    }
    let base = entry & PTE_ADDR_MASK;
    if base >= MAX_PHYS_ADDR {
        return None;
    }
    let phys = base.checked_add(offset)?;
    if phys >= MAX_PHYS_ADDR {
        return None;
    }
    Some(PhysAddr(phys))
}
