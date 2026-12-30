//! Four-level x86_64 page-table algorithms (4 KiB leaves).
//!
//! All page-table memory access is performed through the
//! [`PhysicalMemory`] trait and all page-table frames come from a
//! [`FrameSource`]. No CR3 writes, TLB invalidation instructions, or other
//! privileged hardware operations are performed here; those remain isolated
//! from the mapping algorithms and are out of scope for this phase.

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
        PagingError::Backend(value)
    }
}

/// Number of entries in each x86_64 page table.
pub const PAGE_TABLE_ENTRIES: usize = 512;
/// Size of one entry in bytes.
pub const PAGE_TABLE_ENTRY_SIZE: usize = 8;

/// Bits 52..62 are reserved in every architectural page-table entry.
/// Bit 63 is NX and is allowed on leaves/non-leaf entries.
const HIGH_RESERVED_MASK: usize = ((1usize << 63) - 1) & !((1usize << 52) - 1);

/// Offset masks for the three supported page sizes.
const OFFSET_2M_MASK: usize = (1usize << 21) - 1;
const OFFSET_1G_MASK: usize = (1usize << 30) - 1;

// PAT placement differs by page size (Intel SDM):
// - 4 KiB PTE: bit 7 is PAT (not PS) and is therefore allowed on a 4 KiB leaf.
// - 2 MiB PDE (PS=1): bit 12 is PAT; bits 13..20 are reserved alignment bits.
// - 1 GiB PDPTE (PS=1): bit 12 is PAT; bits 13..29 are reserved alignment bits.
const TWO_MIB_RESERVED_MASK: usize = HIGH_RESERVED_MASK | ((1usize << 21) - (1usize << 13));
const ONE_GIB_RESERVED_MASK: usize = HIGH_RESERVED_MASK | ((1usize << 30) - (1usize << 13));

/// Canonical address gap: user space ends at 0x7fffffffffff, kernel space starts at 0xffff800000000000.
const USER_SPACE_END: usize = 0x0000_7fff_ffff_ffff;
const KERNEL_SPACE_START: usize = 0xffff_8000_0000_0000;

/// Simple operation errors that can be stored inside cleanup/rollback reports.
///
/// Keeping this payload separate from [`PagingError`] avoids recursive error
/// types while still preserving the exact original operation failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagingErrorKind {
    /// A virtual or physical address was not 4 KiB aligned.
    MisalignedAddress,
    /// A range size was not a multiple of 4 KiB.
    MisalignedSize,
    /// A zero-length mapping/unmapping range was requested.
    ZeroSize,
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
}

impl From<PagingErrorKind> for PagingError {
    fn from(kind: PagingErrorKind) -> Self {
        match kind {
            PagingErrorKind::MisalignedAddress => PagingError::MisalignedAddress,
            PagingErrorKind::MisalignedSize => PagingError::MisalignedSize,
            PagingErrorKind::ZeroSize => PagingError::ZeroSize,
            PagingErrorKind::NonCanonicalAddress => PagingError::NonCanonicalAddress,
            PagingErrorKind::AddressOverflow => PagingError::AddressOverflow,
            PagingErrorKind::PhysicalAddressOutOfRange => PagingError::PhysicalAddressOutOfRange,
            PagingErrorKind::InvalidRoot => PagingError::InvalidRoot,
            PagingErrorKind::InvalidFlags => PagingError::InvalidFlags,
            PagingErrorKind::WriteExecuteConflict => PagingError::WriteExecuteConflict,
            PagingErrorKind::AlreadyMapped => PagingError::AlreadyMapped,
            PagingErrorKind::UnexpectedHugePage => PagingError::UnexpectedHugePage,
            PagingErrorKind::FrameAllocationFailed => PagingError::FrameAllocationFailed,
            PagingErrorKind::InvalidFrame => PagingError::InvalidFrame,
            PagingErrorKind::FrameFreeFailed(err) => PagingError::FrameFreeFailed(err),
            PagingErrorKind::InvalidTableEntry => PagingError::InvalidTableEntry,
            PagingErrorKind::Backend(err) => PagingError::Backend(err),
        }
    }
}

/// Errors produced by page-table algorithms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PagingError {
    /// A virtual or physical address was not 4 KiB aligned.
    MisalignedAddress,
    /// A range size was not a multiple of 4 KiB.
    MisalignedSize,
    /// A zero-length mapping/unmapping range was requested.
    ZeroSize,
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
    /// The original operation error is preserved in [`CleanupError::original`]
    /// alongside the cleanup detail.
    CleanupFailed(CleanupError),
    /// Mapping failed and rolling back already-mapped pages also failed.
    /// Both independent failures (and their cleanup details, if any) are kept.
    RollbackFailed(CombinedFailure),
    /// More than one independent page operation failed during a range unmap.
    /// Both the first operation failure and the first cleanup failure are kept.
    RangeFailed(CombinedFailure),
}

/// A cleanup failure that occurred during rollback/cleanup of a partial
/// operation, together with the original operation failure that triggered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupError {
    /// The original operation failure that cleanup was attempting to undo.
    pub original: PagingErrorKind,
    /// The type of cleanup that failed.
    pub kind: CleanupKind,
    /// Raw result code or detail from the backend/frame allocator.
    pub detail: u64,
    /// The affected physical frame, where known.
    pub frame: Option<PhysAddr>,
}

/// Kind of cleanup operation that failed during rollback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupKind {
    /// Reading an entry while checking whether a table is empty failed.
    ReadEntry(PhysAddr, usize),
    /// Writing a cleared entry into a parent table failed.
    WriteEntry(PhysAddr, usize),
    /// Releasing an empty page-table frame failed.
    FreeFrame(PhysAddr),
    /// Rolling back a previously mapped range page failed.
    UnmapPage(VirtAddr),
}

/// Two independent failures preserved together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CombinedFailure {
    /// First failure (for `map_range`: the original mapping failure).
    pub first: PagingErrorKind,
    /// Cleanup that failed while restoring the first failure, if any.
    pub first_cleanup: Option<CleanupError>,
    /// Second failure (for `map_range`: the rollback failure).
    pub second: PagingErrorKind,
    /// Cleanup that failed while handling the second failure, if any.
    pub second_cleanup: Option<CleanupError>,
}

impl fmt::Display for PagingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

impl fmt::Display for CleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "CleanupError {{ original: {:?}, kind: {:?}, detail: 0x{:016x}, frame: {:?} }}",
            self.original, self.kind, self.detail, self.frame
        )
    }
}

/// Return true only for genuinely allocatable memory.
pub const fn is_available(memory_type: MemoryType) -> bool {
    matches!(memory_type, MemoryType::Usable | MemoryType::Available)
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

/// Validate that a leaf PTE flags are suitable for a 4 KiB mapping.
///
/// On a 4 KiB leaf the architectural bit 7 is PAT, not PS; the
/// [`PteFlags::ps`] representation is therefore accepted here as the PAT bit
/// and is not rejected as a huge-page flag.
fn validate_leaf_flags(flags: PteFlags) -> Result<(), PagingError> {
    if !flags.present {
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

pub fn write_entry<M: PhysicalMemory + ?Sized>(
    memory: &mut M,
    table: PhysAddr,
    index: usize,
    entry: Pte,
) -> Result<(), PagingError> {
    write_pte_checked(memory, table, index, entry)?;
    Ok(())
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

/// Validate that a virtual address range stays within one canonical region.
///
/// The canonical 48-bit address space has a non-canonical gap between
/// `0x0000_7fff_ffff_ffff` and `0xffff_8000_0000_0000`. This uses the
/// inclusive last byte (`vaddr + size - 1`) so a range ending exactly at the
/// first byte of the gap is still accepted (the last user page ends there
/// exclusively), while a range crossing into the gap is rejected.
fn validate_range_crossing_gap(vaddr: VirtAddr, size: usize) -> Result<(), PagingError> {
    let requested_last = size.checked_sub(1).ok_or(PagingError::ZeroSize)?;
    let last = vaddr
        .0
        .checked_add(requested_last)
        .ok_or(PagingError::AddressOverflow)?;

    if !is_canonical_vaddr(vaddr.0) || !is_canonical_vaddr(last) {
        return Err(PagingError::NonCanonicalAddress);
    }

    // A canonical start in user space must have its inclusive end in user
    // space. A canonical start in kernel space starts at >= KERNEL_SPACE_START,
    // and since size > 0 its inclusive end is also in kernel space (overflow
    // was already rejected above).
    if vaddr.0 <= USER_SPACE_END && last > USER_SPACE_END {
        return Err(PagingError::NonCanonicalAddress);
    }
    if vaddr.0 >= KERNEL_SPACE_START && last < KERNEL_SPACE_START {
        return Err(PagingError::NonCanonicalAddress);
    }
    Ok(())
}

/// Validate a virtual range for mapping/unmapping: non-zero size, 4 KiB
/// alignment, whole-page size, canonical start/end, and no canonical-gap
/// crossing. Physical bounds are validated separately for mapping.
fn validate_virtual_range(root: PhysAddr, vaddr: VirtAddr, size: usize) -> Result<(), PagingError> {
    validate_root(root)?;
    if size == 0 {
        return Err(PagingError::ZeroSize);
    }
    if (vaddr.0 & PAGE_MASK) != 0 {
        return Err(PagingError::MisalignedAddress);
    }
    if size % PAGE_SIZE != 0 {
        return Err(PagingError::MisalignedSize);
    }
    if !is_canonical_vaddr(vaddr.0) {
        return Err(PagingError::NonCanonicalAddress);
    }
    validate_range_crossing_gap(vaddr, size)?;
    Ok(())
}

/// Full range validation for mapping, including virtual-range checks and
/// 52-bit physical address bounds.
fn validate_full_range(
    root: PhysAddr,
    vaddr: VirtAddr,
    paddr: PhysAddr,
    size: usize,
) -> Result<(), PagingError> {
    validate_root(root)?;
    if size == 0 {
        return Err(PagingError::ZeroSize);
    }
    if (vaddr.0 & PAGE_MASK) != 0 || !is_phys_aligned(paddr) {
        return Err(PagingError::MisalignedAddress);
    }
    if size % PAGE_SIZE != 0 {
        return Err(PagingError::MisalignedSize);
    }
    if !is_canonical_vaddr(vaddr.0) {
        return Err(PagingError::NonCanonicalAddress);
    }
    validate_range_crossing_gap(vaddr, size)?;
    if paddr.0 >= MAX_PHYS_ADDR {
        return Err(PagingError::PhysicalAddressOutOfRange);
    }
    let end_phys = paddr
        .0
        .checked_add(size)
        .ok_or(PagingError::AddressOverflow)?;
    if end_phys > MAX_PHYS_ADDR {
        return Err(PagingError::PhysicalAddressOutOfRange);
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

fn record_cleanup_error(
    first: &mut Option<CleanupError>,
    original: PagingErrorKind,
    frame: PhysAddr,
    err: AllocError,
) {
    if first.is_none() {
        *first = Some(CleanupError {
            original,
            kind: CleanupKind::FreeFrame(frame),
            detail: err as u64,
            frame: Some(frame),
        });
    }
}

/// Attempt to release all `count` frames in `allocated`, continuing even if an
/// individual release fails. Records the first cleanup failure while preserving
/// `original` as the operation failure that required the rollback.
fn release_frames<F: FrameSource>(
    frames: &mut F,
    allocated: &[PhysAddr; 3],
    count: usize,
    original: PagingErrorKind,
    first_cleanup: &mut Option<CleanupError>,
) {
    for frame in allocated.iter().take(count) {
        if let Err(err) = frames.free_phys_frame(*frame) {
            record_cleanup_error(first_cleanup, original, *frame, err);
        }
    }
}

fn fail_with_cleanup(original: PagingErrorKind, cleanup: Option<CleanupError>) -> PagingError {
    match cleanup {
        Some(ce) => PagingError::CleanupFailed(ce),
        None => original.into(),
    }
}

/// Split an error into its simple operation kind and optional cleanup record.
/// Combined errors are flattened to their first failure; map_page/unmap_page
/// never produce combined errors, so this is only a defensive fallback.
fn split_failure(err: PagingError) -> (PagingErrorKind, Option<CleanupError>) {
    match err {
        PagingError::CleanupFailed(ce) => (ce.original, Some(ce)),
        PagingError::RollbackFailed(cf) | PagingError::RangeFailed(cf) => {
            (cf.first, cf.first_cleanup)
        }
        PagingError::MisalignedAddress => (PagingErrorKind::MisalignedAddress, None),
        PagingError::MisalignedSize => (PagingErrorKind::MisalignedSize, None),
        PagingError::ZeroSize => (PagingErrorKind::ZeroSize, None),
        PagingError::NonCanonicalAddress => (PagingErrorKind::NonCanonicalAddress, None),
        PagingError::AddressOverflow => (PagingErrorKind::AddressOverflow, None),
        PagingError::PhysicalAddressOutOfRange => {
            (PagingErrorKind::PhysicalAddressOutOfRange, None)
        }
        PagingError::InvalidRoot => (PagingErrorKind::InvalidRoot, None),
        PagingError::InvalidFlags => (PagingErrorKind::InvalidFlags, None),
        PagingError::WriteExecuteConflict => (PagingErrorKind::WriteExecuteConflict, None),
        PagingError::AlreadyMapped => (PagingErrorKind::AlreadyMapped, None),
        PagingError::UnexpectedHugePage => (PagingErrorKind::UnexpectedHugePage, None),
        PagingError::FrameAllocationFailed => (PagingErrorKind::FrameAllocationFailed, None),
        PagingError::InvalidFrame => (PagingErrorKind::InvalidFrame, None),
        PagingError::FrameFreeFailed(err) => (PagingErrorKind::FrameFreeFailed(err), None),
        PagingError::InvalidTableEntry => (PagingErrorKind::InvalidTableEntry, None),
        PagingError::Backend(err) => (PagingErrorKind::Backend(err), None),
    }
}

/// Map a single 4 KiB virtual page to a 4 KiB physical frame.
///
/// Missing intermediate page tables are allocated from `frames`, zeroed, and
/// linked. A failure before the leaf is committed releases every frame newly
/// allocated by this call and preserves both the original operation error and
/// any frame-release cleanup failure.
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
                    let original = PagingErrorKind::FrameAllocationFailed;
                    let mut cleanup = None;
                    release_frames(frames, &new_frames, allocated, original, &mut cleanup);
                    return Err(fail_with_cleanup(original, cleanup));
                }
            };
            if !is_valid_phys_frame(frame) {
                let original = PagingErrorKind::InvalidFrame;
                let mut cleanup = None;
                if let Err(err) = frames.free_phys_frame(frame) {
                    record_cleanup_error(&mut cleanup, original, frame, err);
                }
                release_frames(frames, &new_frames, allocated, original, &mut cleanup);
                return Err(fail_with_cleanup(original, cleanup));
            }
            if let Err(err) = memory.zero_frame(frame) {
                let original = PagingErrorKind::Backend(err);
                let mut cleanup = None;
                if let Err(free_err) = frames.free_phys_frame(frame) {
                    record_cleanup_error(&mut cleanup, original, frame, free_err);
                }
                release_frames(frames, &new_frames, allocated, original, &mut cleanup);
                return Err(fail_with_cleanup(original, cleanup));
            }
            *slot = frame;
            allocated += 1;
        }

        let leaf = match Pte::from_phys(paddr, flags) {
            Some(leaf) => leaf,
            None => {
                let original = PagingErrorKind::PhysicalAddressOutOfRange;
                let mut cleanup = None;
                release_frames(frames, &new_frames, allocated, original, &mut cleanup);
                return Err(fail_with_cleanup(original, cleanup));
            }
        };

        // Publish the leaf into the new PT. The new chain is not reachable from
        // `root` yet, so any failure can release every newly allocated frame.
        let pt = new_frames[needed - 1];
        if let Err(err) = write_entry(memory, pt, indices[3], leaf) {
            let (original, existing_cleanup) = split_failure(err);
            let mut cleanup = existing_cleanup;
            release_frames(frames, &new_frames, allocated, original, &mut cleanup);
            return Err(fail_with_cleanup(original, cleanup));
        }

        // Build links inside the new chain, deepest parent first.
        for index in (0..needed.saturating_sub(1)).rev() {
            let link = match make_link_entry(new_frames[index + 1]) {
                Ok(link) => link,
                Err(err) => {
                    let (original, existing_cleanup) = split_failure(err);
                    let mut cleanup = existing_cleanup;
                    release_frames(frames, &new_frames, allocated, original, &mut cleanup);
                    return Err(fail_with_cleanup(original, cleanup));
                }
            };
            let entry_index = indices[level + 1 + index];
            if let Err(err) = write_entry(memory, new_frames[index], entry_index, link) {
                let (original, existing_cleanup) = split_failure(err);
                let mut cleanup = existing_cleanup;
                release_frames(frames, &new_frames, allocated, original, &mut cleanup);
                return Err(fail_with_cleanup(original, cleanup));
            }
        }

        // Publish the new chain by writing the missing entry in the existing
        // parent only after all child entries are in place.
        let root_link = match make_link_entry(new_frames[0]) {
            Ok(link) => link,
            Err(err) => {
                let (original, existing_cleanup) = split_failure(err);
                let mut cleanup = existing_cleanup;
                release_frames(frames, &new_frames, allocated, original, &mut cleanup);
                return Err(fail_with_cleanup(original, cleanup));
            }
        };
        if let Err(err) = write_entry(memory, current, indices[level], root_link) {
            let (original, existing_cleanup) = split_failure(err);
            let mut cleanup = existing_cleanup;
            release_frames(frames, &new_frames, allocated, original, &mut cleanup);
            return Err(fail_with_cleanup(original, cleanup));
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
/// On failure, pages mapped earlier in this call are unmapped. If rollback also
/// fails, [`PagingError::RollbackFailed`] preserves both the original mapping
/// failure and the rollback failure (including cleanup details).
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

        if let Err(map_error) = map_page(root, page_vaddr, page_paddr, flags, memory, frames) {
            let mut rollback_error: Option<PagingError> = None;
            for previous in 0..page {
                let previous_offset = match previous.checked_mul(PAGE_SIZE) {
                    Some(offset) => offset,
                    None => {
                        if rollback_error.is_none() {
                            rollback_error = Some(PagingError::AddressOverflow);
                        }
                        continue;
                    }
                };
                let previous_vaddr = match vaddr.0.checked_add(previous_offset) {
                    Some(addr) => VirtAddr(addr),
                    None => {
                        if rollback_error.is_none() {
                            rollback_error = Some(PagingError::AddressOverflow);
                        }
                        continue;
                    }
                };
                if let Err(err) = unmap_page(root, previous_vaddr, memory, frames) {
                    if rollback_error.is_none() {
                        rollback_error = Some(err);
                    }
                }
            }

            if let Some(rollback_error) = rollback_error {
                let (first, first_cleanup) = split_failure(map_error);
                let (second, second_cleanup) = split_failure(rollback_error);
                return Err(PagingError::RollbackFailed(CombinedFailure {
                    first,
                    first_cleanup,
                    second,
                    second_cleanup,
                }));
            }
            return Err(map_error);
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
    write_entry(memory, tables[3], indices[3], Pte::from_raw(0))?;

    // Reclaim empty tables from the leaf up toward (but never including) root.
    // Entries are cleared before releasing their child frame. If releasing a
    // frame fails, the frame is unreachable from root but remains allocated by
    // the frame source; cleanup continues upward so empty ancestors are still
    // reclaimed, and the first cleanup failure is preserved and returned.
    let mut first_cleanup: Option<CleanupError> = None;
    let mut record = |cleanup: CleanupError| {
        if first_cleanup.is_none() {
            first_cleanup = Some(cleanup);
        }
    };
    for level in (0..3).rev() {
        let child = tables[level + 1];
        match table_is_empty(memory, child) {
            Ok(true) => {}
            Ok(false) => break,
            Err((index, err)) => {
                record(CleanupError {
                    original: PagingErrorKind::Backend(err),
                    kind: CleanupKind::ReadEntry(child, index),
                    detail: err as u64,
                    frame: Some(child),
                });
                break;
            }
        }
        if let Err(err) = write_entry(memory, tables[level], indices[level], Pte::from_raw(0)) {
            let (original, detail) = match err {
                PagingError::Backend(backend_err) => {
                    (PagingErrorKind::Backend(backend_err), backend_err as u64)
                }
                other => {
                    let (kind, _) = split_failure(other);
                    (kind, 0)
                }
            };
            record(CleanupError {
                original,
                kind: CleanupKind::WriteEntry(tables[level], indices[level]),
                detail,
                frame: Some(child),
            });
            break;
        }
        if let Err(err) = frames.free_phys_frame(child) {
            record(CleanupError {
                original: PagingErrorKind::FrameFreeFailed(err),
                kind: CleanupKind::FreeFrame(child),
                detail: err as u64,
                frame: Some(child),
            });
        }
    }
    match first_cleanup {
        Some(cleanup) => Err(PagingError::CleanupFailed(cleanup)),
        None => Ok(()),
    }
}

/// Check if a page table is empty (all entries zero).
fn table_is_empty<M: PhysicalMemory + ?Sized>(
    memory: &M,
    table: PhysAddr,
) -> Result<bool, (usize, MemoryAccessError)> {
    for index in 0..PAGE_TABLE_ENTRIES {
        let pte = read_pte_checked(memory, table, index).map_err(|err| (index, err))?;
        if pte.raw != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Unmap a virtual range, reclaiming empty page-table frames.
///
/// Full range prevalidation is performed before any mutation. Every page in
/// the range is attempted even if an earlier page fails. If both a regular
/// operation error and a cleanup failure occur, [`PagingError::RangeFailed`]
/// preserves both.
pub fn unmap_range<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    size: usize,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    validate_virtual_range(root, vaddr, size)?;

    let pages = size / PAGE_SIZE;
    let mut first_failure: Option<PagingError> = None;
    let mut cleanup_failure: Option<PagingError> = None;

    for page in 0..pages {
        let offset = match page.checked_mul(PAGE_SIZE) {
            Some(offset) => offset,
            None => {
                if first_failure.is_none() {
                    first_failure = Some(PagingError::AddressOverflow);
                }
                continue;
            }
        };
        let page_vaddr = match vaddr.0.checked_add(offset) {
            Some(addr) => VirtAddr(addr),
            None => {
                if first_failure.is_none() {
                    first_failure = Some(PagingError::AddressOverflow);
                }
                continue;
            }
        };
        if let Err(err) = unmap_page(root, page_vaddr, memory, frames) {
            match err {
                PagingError::CleanupFailed(_)
                | PagingError::RollbackFailed(_)
                | PagingError::RangeFailed(_) => {
                    if cleanup_failure.is_none() {
                        cleanup_failure = Some(err);
                    }
                }
                other => {
                    if first_failure.is_none() {
                        first_failure = Some(other);
                    }
                }
            }
        }
    }

    match (first_failure, cleanup_failure) {
        (None, None) => Ok(()),
        (Some(err), None) => Err(err),
        (None, Some(err)) => Err(err),
        (Some(first_err), Some(cleanup_err)) => {
            let (first, first_cleanup) = split_failure(first_err);
            let (second, second_cleanup) = split_failure(cleanup_err);
            Err(PagingError::RangeFailed(CombinedFailure {
                first,
                first_cleanup,
                second,
                second_cleanup,
            }))
        }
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
    if pdpt_entry.is_huge() {
        // 1 GiB PDPTE: bit 7 is PS, bit 12 is PAT. Bits 13..29 and 52..62 are
        // reserved; bit 63 (NX) is allowed.
        if pdpt_raw & ONE_GIB_RESERVED_MASK != 0 {
            return None;
        }
        let base = pdpt_raw & PTE_ADDR_MASK & !OFFSET_1G_MASK;
        if base >= MAX_PHYS_ADDR {
            return None;
        }
        let offset = vaddr.0 & OFFSET_1G_MASK;
        let phys = base.checked_add(offset)?;
        if phys >= MAX_PHYS_ADDR {
            return None;
        }
        return Some(PhysAddr(phys));
    }
    let pd = entry_table_address(pdpt_raw).ok()?;

    let pd_raw = read_entry(memory, pd, pd_index(vaddr.0)).ok()?;
    let pd_entry = Pte::from_raw(pd_raw);
    if pd_raw == 0 || !pd_entry.is_present() {
        return None;
    }
    if pd_entry.is_huge() {
        // 2 MiB PDE: bit 7 is PS, bit 12 is PAT. Bits 13..20 and 52..62 are
        // reserved; bit 63 (NX) is allowed.
        if pd_raw & TWO_MIB_RESERVED_MASK != 0 {
            return None;
        }
        let base = pd_raw & PTE_ADDR_MASK & !OFFSET_2M_MASK;
        if base >= MAX_PHYS_ADDR {
            return None;
        }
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
    if pt_raw == 0 || !pt_entry.is_present() {
        return None;
    }
    // On a 4 KiB leaf bit 7 is PAT, not PS, so it must not be rejected as a
    // huge-page entry. Bits 52..62 are validated in leaf_physical_address.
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
