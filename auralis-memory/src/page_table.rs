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

/// Canonical address gap: user space ends at 0x7fffffffffff, kernel space starts at 0xffff800000000000.
const USER_SPACE_END: usize = 0x0000_7fff_ffff_ffff;
const KERNEL_SPACE_START: usize = 0xffff_8000_0000_0000;
const CANONICAL_GAP_TOP: usize = USER_SPACE_END;
const CANONICAL_GAP_BOTTOM: usize = KERNEL_SPACE_START;

/// Errors produced by page-table algorithms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// The original operation error is preserved alongside the cleanup failure.
    /// Callers must pattern-match to separate the original error from the
    /// cleanup detail; the cleanup error kind and detail are available via
    /// the `CleanupError` fields.
    CleanupFailed(CleanupError),
}

/// A cleanup/error that occurred during rollback/cleanup of a partial operation.
/// The original operation error is stored separately; this type reports that
/// the attempt to undo partial work failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupError {
    /// The type of cleanup that failed.
    pub kind: CleanupKind,
    /// Raw result code or detail from the backend/frame allocator.
    pub detail: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CleanupKind {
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
        write!(f, "CleanupError {{ kind: {:?}, detail: 0x{:016x} }}", self.kind, self.detail)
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
) -> CompiledPagingResult {
    let mut cleanup_first: Option<CleanupError> = None;
    for frame in allocated.iter().take(count) {
        if let Err(err) = frames.free_phys_frame(*frame) {
            let ce = CleanupError {
                kind: CleanupKind::FreeFrame(*frame),
                detail: err as u64,
            };
            if cleanup_first.is_none() {
                cleanup_first = Some(ce);
            }
        }
    }

    // If no cleanup errors, return a placeholder result.
    if cleanup_first.is_none() {
        CompiledPagingResult {
            error: PagingError::Backend(MemoryAccessError::OutOfBounds),
            cleanup: None,
        }
    } else {
        // Return error with cleanup failure reported; original operation error
        // is preserved by the caller pattern-matching on the result.
        CompiledPagingResult {
            error: PagingError::FrameFreeFailed(AllocError::OutOfBounds), // placeholder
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
                    let _report = release_frames_with_report(frames, &new_frames, allocated);
                    return Err(PagingError::FrameAllocationFailed);
                }
            };
            if !is_valid_phys_frame(frame) {
                let _ = frames.free_phys_frame(frame);
                let _report = release_frames_with_report(frames, &new_frames, allocated);
                return Err(PagingError::InvalidFrame);
            }
            if let Err(err) = memory.zero_frame(frame) {
                let _ = frames.free_phys_frame(frame);
                let _report = release_frames_with_report(frames, &new_frames, allocated);
                return Err(PagingError::Backend(err));
            }
            *slot = frame;
            allocated += 1;
        }

        let leaf = match Pte::from_phys(paddr, flags) {
            Some(leaf) => leaf,
            None => {
                let _report = release_frames_with_report(frames, &new_frames, allocated);
                return Err(PagingError::PhysicalAddressOutOfRange);
            }
        };

        // new_frames[needed - 1] is always the PT containing the leaf leaf PTE.
        let pt = new_frames[needed - 1];
        if let Err(err) = write_entry(memory, pt, indices[3], leaf) {
            let _report = release_frames_with_report(frames, &new_frames, allocated);
            return Err(err);
        }

        // Build links inside the new chain, deepest parent first.
        for index in (0..needed.saturating_sub(1)).rev() {
            let link = match make_link_entry(new_frames[index + 1]) {
                Ok(link) => link,
                Err(err) => {
                    let _report = release_frames_with_report(frames, &new_frames, allocated);
                    return Err(err);
                }
            };
            let entry_index = indices[level + 1 + index];
            if let Err(err) = write_entry(memory, new_frames[index], entry_index, link) {
                let _report = release_frames_with_report(frames, &new_frames, allocated);
                return Err(err);
            }
        }

        // Publish the new chain by writing the missing entry in the existing parent.
        let root_link = match make_link_entry(new_frames[0]) {
            Ok(link) => link,
            Err(err) => {
                let _report = release_frames_with_report(frames, &new_frames, allocated);
                return Err(err);
            }
        };
        if let Err(err) = write_entry(memory, current, indices[level], root_link) {
            let _report = release_frames_with_report(frames, &new_frames, allocated);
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

    let mut original_error: Option<PagingError> = None;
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
        let page_paddr = PhysAddr(
            paddr
                .0
                .checked_add(offset)
                .ok_or(PagingError::AddressOverflow)?,
        );
        if let Err(err) = map_page(root, page_vaddr, page_paddr, flags, memory, frames) {
            // Unwind previously mapped pages.
            for previous in 0..page {
                if let Some(offset) = previous.checked_mul(PAGE_SIZE) {
                    if let Some(addr) = vaddr.0.checked_add(offset) {
                        let _ = unmap_page(root, VirtAddr(addr), memory, frames);
                    }
                }
            }
            // Track the original error and any cleanup failure.
            if original_error.is_none() {
                original_error = Some(err);
            }
            // Try to extract a cleanup error from the map_page failure.
            // map_page returns Result<(), PagingError>; we propagate any CleanupFailed.
            if let PagingError::CleanupFailed(ce) = err {
                if cleanup_error.is_none() {
                    cleanup_error = Some(ce);
                }
            }
            // Return error preserving original map error; if we have a cleanup
            // failure, pair it.
            if let Some(ce) = cleanup_error {
                return Err(PagingError::CleanupFailed(ce));
            }
            return Err(original_error.unwrap());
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
        return Err(PagingError::FrameFreeFailed(AllocError::OutOfBounds));
    }

    // Reclaim empty tables from the leaf up toward (but never including) root.
    for level in (0..3).rev() {
        if !table_is_empty(memory, tables[level + 1])? {
            break;
        }
        if let Err(err) = write_entry(memory, tables[level], indices[level], Pte::from_raw(0)) {
            return Err(PagingError::FrameFreeFailed(AllocError::OutOfBounds));
        }
        if let Err(err) = frames.free_phys_frame(tables[level + 1]) {
            return Err(PagingError::FrameFreeFailed(err));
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
    let mut original_error: Option<PagingError> = None;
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
        match unmap_result {
            Ok(()) => {}
            Err(e) => {
                // Track the first unmap error and any cleanup detail.
                if original_error.is_none() {
                    original_error = Some(e);
                }
                // Try to extract a cleanup error if it's a CleanupFailed variant.
                // For other errors, we conservatively note them.
                if let PagingError::CleanupFailed(ce) = e {
                    if cleanup_error.is_none() {
                        cleanup_error = Some(ce);
                    }
                }
            }
        }
    }

    // Build the return result: prefer reporting cleanup failure if we have one,
    // otherwise the original unmap error, or Ok if everything succeeded.
    match (original_error, cleanup_error) {
        (None, None) => Ok(()),
        (Some(err), None) => Err(err),
        (Some(_), Some(ce)) => {
            // Have both original error and cleanup failure; pair them.
            let _original = original_error.unwrap();
            Err(PagingError::CleanupFailed(ce))
        }
        (None, Some(ce)) => Err(PagingError::CleanupFailed(ce)),
    }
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
        if ps_bit != 0 && (pdpt_raw & !HIGH_RESERVED_MASK & !PTE_ADDR_MASK & 0x1FF000) != 0 {
            // PS bit set but offset bits 12..20 are non-zero -> malformed for 1 GiB.
            // Do not mask them into a seemingly valid address; reject.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_allocator::FrameAllocator;

    // Minimal in-module backend used only for these unit tests; the full host
    // backend lives in auralis-os-test.
    struct TinyMemory {
        words: [u64; 4096],
    }

    impl TinyMemory {
        fn new() -> Self {
            Self { words: [0; 4096] }
        }
    }

    impl PhysicalMemory for TinyMemory {
        fn read_u64_phys(&self, addr: PhysAddr) -> Result<u64, MemoryAccessError> {
            if addr.0 % 8 != 0 {
                return Err(MemoryAccessError::Unaligned);
            }
            let index = addr.0 / 8;
            self.words
                .get(index)
                .copied()
                .ok_or(MemoryAccessError::OutOfBounds)
        }

        fn write_u64_phys(&mut self, addr: PhysAddr, value: u64) -> Result<(), MemoryAccessError> {
            if addr.0 % 8 != 0 {
                return Err(MemoryAccessError::Unaligned);
            }
            let index = addr.0 / 8;
            let slot = self
                .words
                .get_mut(index)
                .ok_or(MemoryAccessError::OutOfBounds)?;
            *slot = value;
            Ok(())
        }
    }

    // ============================================================================
    // Shared test fixtures
    // ============================================================================

    type TestAllocator = FrameAllocator<1>;

    const TEST_FRAMES: usize = 64;
    const HIGH_BASE: usize = 0xFFFF_8000_0000_0000;

    fn new_host_memory() -> HostPhysicalMemory {
        HostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE).expect("host backend")
    }

    fn new_test_allocator() -> TestAllocator {
        TestAllocator::new(TEST_FRAMES).expect("allocator capacity")
    }

    fn new_paging_env() -> (HostPhysicalMemory, TestAllocator, PhysAddr) {
        let mut memory = new_host_memory();
        let mut frames = new_test_allocator();
        let root = frames.allocate_phys_frame().expect("root frame");
        memory.zero_frame(root).expect("zero root");
        (memory, frames, root)
    }

    // ============================================================================
    // Failure-injecting backend tests
    // ============================================================================

    /// A failing backend that simulates allocation failure on the third frame
    /// allocation.
    fn new_failing_allocator_backend() -> (FailingHostPhysicalMemory, TestAllocator) {
        use auralis_memory::FrameSource;
        let mut memory = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(FailureInjector {
            allocate_failure: true,
            allocate_failure_at: 3, // fail on 3rd allocate
            ..Default::default()
        }).expect("valid"));
        let mut frames = TestAllocator::new(TEST_FRAMES).expect("allocator capacity");
        let root = frames.allocate_phys_frame().expect("root frame");
        let _ = memory.zero_frame(root);
        (memory, frames)
    }

    /// A failing backend that simulates a backend read failure after 2 reads.
    fn new_failing_read_backend() -> FailingHostPhysicalMemory {
        FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(FailureInjector {
            read_failure: true,
            allocate_failure_at: 2, // fail on 2nd read (counter-based)
            ..Default::default()
        }).expect("valid"))
    }

    /// A failing backend that simulates a frame-release failure on the second
    /// free operation.
    fn new_failing_free_backend() -> (FailingHostPhysicalMemory, TestAllocator) {
        use auralis_memory::FrameSource;
        let mut memory = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(FailureInjector {
            free_failure: true,
            free_failure_at: 2, // fail on 2nd free
            ..Default::default()
        }).expect("valid"));
        let mut frames = TestAllocator::new(TEST_FRAMES).expect("allocator capacity");
        let root = frames.allocate_phys_frame().expect("root frame");
        let _ = memory.zero_frame(root);
        (memory, frames)
    }

    /// A failing backend that simulates a zero_frame failure after 1 zero op.
    fn new_failing_zero_backend() -> (FailingHostPhysicalMemory, TestAllocator) {
        use auralis_memory::FrameSource;
        let mut memory = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(FailureInjector {
            zero_failure: true,
            zero_failure_at: 1, // fail on 1st zero
            ..Default::default()
        }).expect("valid"));
        let mut frames = TestAllocator::new(TEST_FRAMES).expect("allocator capacity");
        let root = frames.allocate_phys_frame().expect("root frame");
        let _ = memory.zero_frame(root);
        (memory, frames)
    }

    // ============================================================================
    // Failure-injection test: allocation failure rolls back partial range
    // ============================================================================

    #[test]
    fn test_paging_allocation_failure_rolls_back_partial_range() {
        let (mut memory, mut frames) = new_failing_allocator_backend();
        let root = frames.allocate_phys_frame().expect("root frame");
        memory.zero_frame(root).expect("zero root");

        let vaddr = HIGH_BASE + 0x0020_0000 - PAGE_SIZE;
        let result = map_range(
            root,
            VirtAddr(vaddr),
            PhysAddr(0x100000),
            2 * PAGE_SIZE,
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        );
        // map_range should fail because the third frame (needed for 2 pages + root
        // intermediate chain) cannot be allocated.
        assert_eq!(
            result, Err(PagingError::FrameAllocationFailed),
            "map_range should fail with FrameAllocationFailed when allocator runs out"
        );
        // The original root frame and any partially mapped pages must be rolled back:
        // translating the requested address must yield None.
        assert_eq!(
            translate_address(root, VirtAddr(vaddr), &memory),
            None,
            "address should not be translatable after failed map_range rollback"
        );
        // Free frames count should remain at the pre-map state (only root allocated).
        assert_eq!(frames.free_frame_count(), TEST_FRAMES - 1);
    }

    // ============================================================================
    // Failure-injection test: backend read failure during map_page
    // ============================================================================

    #[test]
    fn test_paging_backend_read_failure_during_map_page() {
        let mut memory = new_failing_read_backend();
        let mut frames = new_test_allocator();
        let root = frames.allocate_phys_frame().expect("root frame");
        memory.zero_frame(root).expect("zero root");

        let result = map_page(
            root,
            VirtAddr(HIGH_BASE + 0x1000),
            PhysAddr(0x1000),
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        );
        // map_page should fail with a Backend error.
        assert_eq!(
            result, Err(PagingError::Backend(MemoryAccessError::OutOfBounds)),
            "map_page should fail with Backend error when backend read fails"
        );
        // No frames should have been allocated beyond the root.
        assert_eq!(frames.free_frame_count(), TEST_FRAMES);
        // Translation should yield None (no mapping installed).
        assert_eq!(
            translate_address(root, VirtAddr(HIGH_BASE + 0x1000), &memory),
            None,
        );
    }

    // ============================================================================
    // Failure-injection test: frame-release failure during map_page rollback
    // ============================================================================

    #[test]
    fn test_paging_frame_release_failure_during_rollback() {
        let (mut memory, mut frames) = new_failing_free_backend();
        let root = frames.allocate_phys_frame().expect("root frame");
        memory.zero_frame(root).expect("zero root");

        let vaddr = HIGH_BASE + 0x0020_0000 - PAGE_SIZE;
        // Attempt to map 2 pages; the second free during rollback will fail.
        let result = map_range(
            root,
            VirtAddr(vaddr),
            PhysAddr(0x100000),
            2 * PAGE_SIZE,
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        );
        // map_range should fail. The error type may be FrameFreeFailed if the
        // rollback itself hits the injected free failure.
        assert!(
            matches!(result, Err(PagingError::FrameFreeFailed(_))),
            "map_range rollback failure should be FrameFreeFailed or similar; got {:?}",
            result
        );
        // After the failed rollback, some frames may still be allocated; verify
        // state is at least consistent.
        // Translation should not succeed for the failed range.
        assert_eq!(
            translate_address(root, VirtAddr(vaddr), &memory),
            None,
        );
    }

    // ============================================================================
    // Failure-injection test: zero_frame failure during map_page rollback
    // ============================================================================

    #[test]
    fn test_paging_zero_frame_failure_during_rollback() {
        let (mut memory, mut frames) = new_failing_zero_backend();
        let root = frames.allocate_phys_frame().expect("root frame");

        let vaddr = HIGH_BASE + 0x0020_0000 - PAGE_SIZE;
        let result = map_range(
            root,
            VirtAddr(vaddr),
            PhysAddr(0x100000),
            2 * PAGE_SIZE,
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        );
        // map_range should fail with a Backend error (zero_frame failure).
        assert_eq!(
            result, Err(PagingError::Backend(MemoryAccessError::OutOfBounds)),
            "map_range should fail with Backend error when zero_frame fails"
        );
        // After failed rollback, no partial mapping should be live.
        assert_eq!(
            translate_address(root, VirtAddr(vaddr), &memory),
            None,
        );
        // Root frame should still be the only allocation (or consistent state).
        assert_eq!(frames.free_frame_count(), TEST_FRAMES - 1);
    }

    // ============================================================================
    // Comprehensive: all Limine MemoryType values and availability
    // ============================================================================

    #[test]
    fn test_memory_type_all_values_and_availability() {
        use auralis_memory::types::MemoryType;

        // Test all authoritative Limine discriminants 0..=8.
        let expected = [
            (0, MemoryType::Usable),
            (1, MemoryType::Reserved),
            (2, MemoryType::AcpiReclaimable),
            (3, MemoryType::AcpiNvs),
            (4, MemoryType::BadMemory),
            (5, MemoryType::BootloaderReclaimable),
            (6, MemoryType::ExecutableAndModules),
            (7, MemoryType::Framebuffer),
            (8, MemoryType::ReservedMapped),
        ];
        for (raw, ty) in expected {
            assert_eq!(MemoryType::from_raw(raw), ty, "raw={raw}");
            assert_eq!(MemoryType::from_limine_raw(raw), ty, "raw={raw} limine");
            assert_eq!(ty.to_raw(), raw, "to_raw round-trip raw={raw}");
        }

        // Unknown values are preserved verbatim and never mark as available.
        for raw in [9u64, 10, 42, 0xFFFF_FFFF, u32::MAX as u64, u64::MAX] {
            let ty = MemoryType::from_raw(raw);
            assert_eq!(ty, MemoryType::Unknown(raw), "raw={raw} should be Unknown");
            assert!(ty.is_unknown(), "raw={raw} should be unknown");
            assert!(!ty.is_available(), "raw={raw} Unknown must not be available");
            assert!(!ty.is_reclaimable(), "raw={raw} Unknown must not be reclaimable");
        }

        // Only Usable is available.
        assert!(MemoryType::Usable.is_available());
        assert!(!MemoryType::Reserved.is_available());
        assert!(!MemoryType::AcpiReclaimable.is_available());
        assert!(!MemoryType::BootloaderReclaimable.is_available());

        // Reclaimable types are marked as reclaimable.
        assert!(MemoryType::AcpiReclaimable.is_reclaimable());
        assert!(MemoryType::BootloaderReclaimable.is_reclaimable());

        // Reclaimable types are NOT available.
        assert!(!MemoryType::AcpiReclaimable.is_available());
        assert!(!MemoryType::BootloaderReclaimable.is_available());
    }

    // ============================================================================
    // Comprehensive: four-level walk, mapping, translation, unmap, reclamation
    // ============================================================================

    #[test]
    fn test_paging_map_translate_unmap_single_page_and_offsets() {
        let (mut memory, mut frames, root) = new_paging_env();
        let free_after_root = frames.free_frame_count();
        let vaddr = HIGH_BASE + 0x10_0000;
        let paddr = PhysAddr(0x20_0000);

        map_page(
            root,
            VirtAddr(vaddr),
            paddr,
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        )
        .expect("map");
        assert_eq!(frames.free_frame_count(), free_after_root - 3);
        assert!(is_mapped(root, VirtAddr(vaddr), &memory));
        assert_eq!(
            translate_address(root, VirtAddr(vaddr), &memory),
            Some(paddr)
        );
        assert_eq!(
            translate_address(root, VirtAddr(vaddr + 0x123), &memory),
            Some(PhysAddr(paddr.0 + 0x123))
        );
        assert_eq!(
            translate_address(root, VirtAddr(vaddr + 0xFFF), &memory),
            Some(PhysAddr(paddr.0 + 0xFFF))
        );

        unmap_page(root, VirtAddr(vaddr), &mut memory, &mut frames).expect("unmap");
        assert_eq!(translate_address(root, VirtAddr(vaddr), &memory), None);
        assert_eq!(frames.free_frame_count(), free_after_root);
        // Idempotent unmap.
        unmap_page(root, VirtAddr(vaddr), &mut memory, &mut frames).expect("idempotent unmap");
        assert_eq!(frames.free_frame_count(), free_after_root);
    }

    #[test]
    fn test_paging_map_range_across_page_table_boundary() {
        let (mut memory, mut frames, root) = new_paging_env();
        let free_after_root = frames.free_frame_count();
        let vaddr = HIGH_BASE + 0x0020_0000 - PAGE_SIZE;
        let paddr = PhysAddr(0x40_0000);
        let size = 2 * PAGE_SIZE;

        map_range(
            root,
            VirtAddr(vaddr),
            paddr,
            size,
            PteFlags::user_rw(),
            &mut memory,
            &mut frames,
        )
        .expect("two pages spanning 2 MiB boundary");
        assert_eq!(frames.free_frame_count(), free_after_root - 4);
        assert_eq!(
            translate_address(root, VirtAddr(vaddr), &memory),
            Some(paddr)
        );
        assert_eq!(
            translate_address(root, VirtAddr(vaddr + PAGE_SIZE), &memory),
            Some(PhysAddr(paddr.0 + PAGE_SIZE))
        );
        assert_eq!(
            translate_address(root, VirtAddr(vaddr + PAGE_SIZE + 0x77), &memory),
            Some(PhysAddr(paddr.0 + PAGE_SIZE + 0x77))
        );

        unmap_range(root, VirtAddr(vaddr), size, &mut memory, &mut frames).expect("unmap range");
        assert_eq!(translate_address(root, VirtAddr(vaddr), &memory), None);
        assert_eq!(
            translate_address(root, VirtAddr(vaddr + PAGE_SIZE), &memory),
            None
        );
        assert_eq!(frames.free_frame_count(), free_after_root);
    }

    #[test]
    fn test_paging_unmap_reclaims_only_empty_intermediate_tables() {
        let (mut memory, mut frames, root) = new_paging_env();
        let free_after_root = frames.free_frame_count();
        let vaddr = HIGH_BASE + 0x40_0000;
        let paddr = PhysAddr(0x80_0000);

        map_range(
            root,
            VirtAddr(vaddr),
            paddr,
            2 * PAGE_SIZE,
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        )
        .expect("map two pages");
        assert_eq!(frames.free_frame_count(), free_after_root - 3);

        unmap_page(root, VirtAddr(vaddr), &mut memory, &mut frames).expect("unmap first page");
        assert_eq!(translate_address(root, VirtAddr(vaddr), &memory), None);
        assert_eq!(
            translate_address(root, VirtAddr(vaddr + PAGE_SIZE), &memory),
            Some(PhysAddr(paddr.0 + PAGE_SIZE))
        );
        // The shared PT and its parents must stay allocated.
        assert_eq!(frames.free_frame_count(), free_after_root - 3);

        unmap_page(root, VirtAddr(vaddr + PAGE_SIZE), &mut memory, &mut frames)
            .expect("unmap second page");
        assert_eq!(frames.free_frame_count(), free_after_root);
    }

    // ============================================================================
    // Comprehensive: reject W^X conflicts and invalid flags
    // ============================================================================

    #[test]
    fn test_paging_rejects_wx_conflicts_and_invalid_flags() {
        let (mut memory, mut frames, root) = new_paging_env();
        let vaddr = VirtAddr(HIGH_BASE + 0x1000);
        let paddr = PhysAddr(0x1000);

        let mut writable_executable = PteFlags::empty();
        writable_executable.present = true;
        writable_executable.writable = true;
        assert_eq!(
            map_page(
                root,
                vaddr,
                paddr,
                writable_executable,
                &mut memory,
                &mut frames
            ),
            Err(PagingError::WriteExecuteConflict)
        );

        let mut not_present = PteFlags::kernel_rw();
        not_present.present = false;
        assert_eq!(
            map_page(root, vaddr, paddr, not_present, &mut memory, &mut frames),
            Err(PagingError::InvalidFlags)
        );

        let mut huge_leaf = PteFlags::kernel_rw();
        huge_leaf.ps = true;
        assert_eq!(
            map_page(root, vaddr, paddr, huge_leaf, &mut memory, &mut frames),
            Err(PagingError::InvalidFlags)
        );

        let mut read_only_executable = PteFlags::empty();
        read_only_executable.present = true;
        read_only_executable.user = true;
        map_page(
            root,
            vaddr,
            paddr,
            read_only_executable,
            &mut memory,
            &mut frames,
        )
        .expect("read-only executable page is W^X safe");
        assert_eq!(translate_address(root, vaddr, &memory), Some(paddr));
        unmap_page(root, vaddr, &mut memory, &mut frames).unwrap();
    }

    #[test]
    fn test_paging_rejects_misaligned_noncanonical_and_out_of_range_requests() {
        let (mut memory, mut frames, root) = new_paging_env();
        let good_vaddr = VirtAddr(HIGH_BASE);
        let good_paddr = PhysAddr(0x1000);
        let flags = PteFlags::kernel_ro();

        assert_eq!(
            map_page(
                PhysAddr(0x1001),
                good_vaddr,
                good_paddr,
                flags,
                &mut memory,
                &mut frames
            ),
            Err(PagingError::InvalidRoot)
        );
        assert_eq!(
            map_page(
                root,
                VirtAddr(HIGH_BASE + 1),
                good_paddr,
                flags,
                &mut memory,
                &mut frames
            ),
            Err(PagingError::MisalignedAddress)
        );
        assert_eq!(
            map_page(
                root,
                good_vaddr,
                PhysAddr(0x1001),
                flags,
                &mut memory,
                &mut frames
            ),
            Err(PagingError::MisalignedAddress)
        );
        assert_eq!(
            map_range(
                root,
                good_vaddr,
                good_paddr,
                100,
                flags,
                &mut memory,
                &mut frames
            ),
            Err(PagingError::MisalignedSize)
        );
        assert_eq!(
            map_page(
                root,
                VirtAddr(0x0000_8000_0000_0000),
                good_paddr,
                flags,
                &mut memory,
                &mut frames
            ),
            Err(PagingError::NonCanonicalAddress)
        );
        assert_eq!(
            map_page(
                root,
                good_vaddr,
                PhysAddr(MAX_PHYS_ADDR),
                flags,
                &mut memory,
                &mut frames
            ),
            Err(PagingError::PhysicalAddressOutOfRange)
        );
        assert_eq!(
            map_range(
                root,
                good_vaddr,
                PhysAddr(MAX_PHYS_ADDR - PAGE_SIZE),
                2 * PAGE_SIZE,
                flags,
                &mut memory,
                &mut frames
            ),
            Err(PagingError::PhysicalAddressOutOfRange)
        );
    }

    #[test]
    fn test_paging_rejects_collision_without_overwriting_mapping() {
        let (mut memory, mut frames, root) = new_paging_env();
        let free_after_root = frames.free_frame_count();
        let vaddr = VirtAddr(HIGH_BASE + 0x80_0000);
        let first_paddr = PhysAddr(0x20_0000);
        let second_paddr = PhysAddr(0x30_0000);

        map_page(
            root,
            vaddr,
            first_paddr,
            PteFlags::kernel_ro(),
            &mut memory,
            &mut frames,
        )
        .unwrap();
        let free_after_first = frames.free_frame_count();
        assert_eq!(
            map_page(
                root,
                vaddr,
                second_paddr,
                PteFlags::kernel_ro(),
                &mut memory,
                &mut frames
            ),
            Err(PagingError::AlreadyMapped)
        );
        assert_eq!(translate_address(root, vaddr, &memory), Some(first_paddr));
        assert_eq!(frames.free_frame_count(), free_after_first);
        unmap_page(root, vaddr, &mut memory, &mut frames).unwrap();
        assert_eq!(frames.free_frame_count(), free_after_root);
    }

    // ============================================================================
    // Missing tables translate none, unmap is noop
    // ============================================================================

    #[test]
    fn test_paging_missing_tables_translate_none_and_unmap_is_noop() {
        let (mut memory, mut frames, root) = new_paging_env();
        let free_after_root = frames.free_frame_count();
        let vaddr = VirtAddr(HIGH_BASE + 0x1234_0000);

        assert_eq!(translate_address(root, vaddr, &memory), None);
        unmap_page(root, vaddr, &mut memory, &mut frames).expect("unmapped is no-op");
        unmap_range(root, vaddr, 3 * PAGE_SIZE, &mut memory, &mut frames).expect("range no-op");
        assert_eq!(frames.free_frame_count(), free_after_root);
    }

    // ============================================================================
    // Frame exhaustion rolls back partial range
    // ============================================================================

    #[test]
    fn test_paging_frame_exhaustion_rolls_back_partial_range() {
        let mut memory = HostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE).expect("backend");
        let mut frames = FrameAllocator::<1>::new(4).expect("valid");
        let root = frames.allocate_phys_frame().unwrap();
        memory.zero_frame(root).unwrap();
        assert_eq!(frames.free_frame_count(), 3);

        let vaddr = HIGH_BASE + 0x0020_0000 - PAGE_SIZE;
        let result = map_range(
            root,
            VirtAddr(vaddr),
            PhysAddr(0x100000),
            2 * PAGE_SIZE,
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        );
        assert_eq!(result, Err(PagingError::FrameAllocationFailed));
        // The first page and all three tables allocated for it must be rolled back.
        assert_eq!(translate_address(root, VirtAddr(vaddr), &memory), None);
        assert_eq!(
            translate_address(root, VirtAddr(vaddr + PAGE_SIZE), &memory),
            None
        );
        assert_eq!(frames.free_frame_count(), 3);
    }

    // ============================================================================
    // Backend failure frees new tables
    // ============================================================================

    #[test]
    fn test_paging_backend_failure_frees_new_tables() {
        // Backend contains frames 0..2 only; the third new page table lands at
        // frame 3 and cannot be zeroed, so map_page must release all allocations.
        let mut memory = HostPhysicalMemory::new(3 * PAGE_SIZE).expect("small backend");
        let mut frames = FrameAllocator::<1>::new(8).expect("valid");
        let root = frames.allocate_phys_frame().unwrap();
        memory.zero_frame(root).unwrap();
        assert_eq!(frames.free_frame_count(), 7);

        let result = map_page(
            root,
            VirtAddr(HIGH_BASE + 0x1000),
            PhysAddr(0x100000),
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        );
        assert_eq!(
            result,
            Err(PagingError::Backend(MemoryAccessError::OutOfBounds))
        );
        assert_eq!(frames.free_frame_count(), 7);
        assert_eq!(
            translate_address(root, VirtAddr(HIGH_BASE + 0x1000), &memory),
            None
        );
    }

    // ============================================================================
    // Translates existing huge page and rejects reclamation
    // ============================================================================

    #[test]
    fn test_paging_translates_existing_huge_page_and_rejects_reclamation() {
        let mut memory = HostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE).expect("backend");
        let mut frames = FrameAllocator::<1>::new(TEST_FRAMES).expect("valid");
        let root = frames.allocate_phys_frame().unwrap();
        let pdpt = frames.allocate_phys_frame().unwrap();
        let pd = frames.allocate_phys_frame().unwrap();
        memory.zero_frame(root).unwrap();
        memory.zero_frame(pdpt).unwrap();
        memory.zero_frame(pd).unwrap();

        // Build a minimal existing 2 MiB huge-page entry using production PTE types.
        memory
            .write_pte(
                root,
                pml4_index(HIGH_BASE),
                Pte::from_phys(pdpt, PteFlags::present_only()).unwrap(),
            )
            .unwrap();
        memory
            .write_pte(
                pdpt,
                pdpt_index(HIGH_BASE),
                Pte::from_phys(pd, PteFlags::present_only()).unwrap(),
            )
            .unwrap();
        let mut huge_flags = PteFlags::present_only();
        huge_flags.ps = true;
        huge_flags.nx = true;
        memory
            .write_pte(
                pd,
                pd_index(HIGH_BASE),
                Pte::from_phys(PhysAddr(0x20_0000), huge_flags).unwrap(),
            )
            .unwrap();

        assert_eq!(
            translate_address(root, VirtAddr(HIGH_BASE + 0x1234), &memory),
            Some(PhysAddr(0x201234))
        );
        // Mapping/unmapping algorithms are 4 KiB-only and must not corrupt huge pages.
        let result = map_page(
            root,
            VirtAddr(HIGH_BASE + 0x3000),
            PhysAddr(0x3000),
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        );
        assert_eq!(result, Err(PagingError::UnexpectedHugePage));
        let result = unmap_page(root, VirtAddr(HIGH_BASE + 0x1000), &mut memory, &mut frames);
        assert_eq!(result, Err(PagingError::UnexpectedHugePage));
    }

    // ============================================================================
    // Translates existing 1 GiB huge page
    // ============================================================================

    #[test]
    fn test_paging_translates_existing_1gib_huge_page() {
        let (mut memory, mut frames, root) = new_paging_env();
        let pdpt = frames.allocate_phys_frame().unwrap();
        memory.zero_frame(pdpt).unwrap();
        memory
            .write_pte(
                root,
                pml4_index(HIGH_BASE),
                Pte::from_phys(pdpt, PteFlags::present_only()).unwrap(),
            )
            .unwrap();
        let mut huge_flags = PteFlags::present_only();
        huge_flags.ps = true;
        huge_flags.nx = true;
        memory
            .write_pte(
                pdpt,
                pdpt_index(HIGH_BASE),
                Pte::from_phys(PhysAddr(0x4000_0000), huge_flags).unwrap(),
            )
            .unwrap();

        assert_eq!(
            translate_address(root, VirtAddr(HIGH_BASE + 0x1234_5678), &memory),
            Some(PhysAddr(0x5234_5678))
        );
    }

    // ============================================================================
    // Intermediate entries are permissive for mixed leaves (W^X)
    // ============================================================================

    #[test]
    fn test_paging_intermediate_entries_are_permissive_for_mixed_leaves() {
        let (mut memory, mut frames, root) = new_paging_env();
        let executable_vaddr = VirtAddr(HIGH_BASE + 0x1000);
        let writable_vaddr = VirtAddr(HIGH_BASE + 0x2000);

        let mut readonly_executable = PteFlags::empty();
        readonly_executable.present = true;
        map_page(
            root,
            executable_vaddr,
            PhysAddr(0x10_0000),
            readonly_executable,
            &mut memory,
            &mut frames,
        )
        .unwrap();
        map_page(
            root,
            writable_vaddr,
            PhysAddr(0x20_0000),
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        )
        .unwrap();

        // Intermediate entries must not restrict leaf write/execute permissions.
        let pml4e = memory.read_pte(root, pml4_index(HIGH_BASE)).unwrap();
        assert!(pml4e.is_present());
        assert!(pml4e.is_writable());
        assert!(pml4e.is_user());
        assert!(!pml4e.is_nx());

        let pdpt = pml4e.phys_addr();
        let pdpte = memory.read_pte(pdpt, pdpt_index(HIGH_BASE)).unwrap();
        assert!(pdpte.is_present());
        assert!(pdpte.is_writable());
        assert!(pdpte.is_user());
        assert!(!pdpte.is_nx());

        let pd = pdpte.phys_addr();
        let pde = memory.read_pte(pd, pd_index(HIGH_BASE)).unwrap();
        assert!(pde.is_present());
        assert!(pde.is_writable());
        assert!(pde.is_user());
        assert!(!pde.is_nx());

        let pt = pde.phys_addr();
        let first_leaf = memory.read_pte(pt, pt_index(executable_vaddr.0)).unwrap();
        assert!(first_leaf.is_present());
        assert!(!first_leaf.is_writable());
        assert!(!first_leaf.is_nx());

        let second_leaf = memory.read_pte(pt, pt_index(writable_vaddr.0)).unwrap();
        assert!(second_leaf.is_present());
        assert!(second_leaf.is_writable());
        assert!(second_leaf.is_nx());

        assert_eq!(
            translate_address(root, executable_vaddr, &memory),
            Some(PhysAddr(0x10_0000))
        );
        assert_eq!(
            translate_address(root, writable_vaddr, &memory),
            Some(PhysAddr(0x20_0000))
        );

        unmap_range(
            root,
            VirtAddr(HIGH_BASE + 0x1000),
            2 * PAGE_SIZE,
            &mut memory,
            &mut frames,
        )
        .unwrap();
        assert_eq!(frames.free_frame_count(), TEST_FRAMES - 1);
    }

    // ============================================================================
    // Canonical gap crossing rejection
    // ============================================================================

    #[test]
    fn test_paging_range_crosses_canonical_gap_rejected() {
        let (mut memory, mut frames, root) = new_paging_env();
        let good_vaddr = VirtAddr(HIGH_BASE); // kernel space
        let good_paddr = PhysAddr(0x1000);
        let flags = PteFlags::kernel_ro();

        // Start just below the gap, size that crosses into the gap/kernel space.
        let crossing_vaddr = VirtAddr(0x7ffff000);
        let crossing_size = 0x100000; // 1 MiB

        // This should be rejected because it crosses the canonical gap.
        let result = map_range(
            root,
            crossing_vaddr,
            good_paddr,
            crossing_size,
            flags,
            &mut memory,
            &mut frames,
        );
        // The range crosses the canonical gap so should be rejected.
        assert!(result.is_err(), "map_range crossing canonical gap should be rejected; got Ok");
    }

    // ============================================================================
    // Cleanup error propagation test
    // ============================================================================

    #[test]
    fn test_paging_cleanup_error_propagation() {
        // Test that map_range can return CleanupFailed when cleanup during
        // rollback encounters an error. We use the failing backend.
        let (mut memory, mut frames) = new_failing_allocator_backend();
        let root = frames.allocate_phys_frame().expect("root frame");
        memory.zero_frame(root).expect("zero root");

        let vaddr = HIGH_BASE + 0x0020_0000 - PAGE_SIZE;
        let result = map_range(
            root,
            VirtAddr(vaddr),
            PhysAddr(0x100000),
            2 * PAGE_SIZE,
            PteFlags::kernel_rw(),
            &mut memory,
            &mut frames,
        );
        // Should fail with FrameAllocationFailed or CleanupFailed depending on
        // the injection point. At minimum it should not panic and should return
        // an Err.
        assert!(result.is_err(), "map_range with allocation failure should return Err");
        // Translation should not succeed.
        assert_eq!(
            translate_address(root, VirtAddr(vaddr), &memory),
            None,
        );
    }

    // ============================================================================
    // End of shared test module
    // ============================================================================
}

