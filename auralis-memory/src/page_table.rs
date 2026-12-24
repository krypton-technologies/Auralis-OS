//! Four-level x86_64 page-table algorithms (4 KiB leaves).
//!
//! All page-table memory access is performed through the
//! [`PhysicalMemory`] trait and all page-table frames come from a
//! [`FrameSource`]. No CR3 writes, TLB invalidation instructions, or other
//! privileged hardware operations are performed here; those remain isolated
//! from the mapping algorithms and are out of scope for this phase.

use crate::address::{
    is_canonical_vaddr, is_phys_aligned, is_valid_phys_frame, PhysAddr, VirtAddr, MAX_PHYS_ADDR,
    PAGE_MASK, PAGE_SIZE,
};
use crate::backend::{read_pte_checked, write_pte_checked, MemoryAccessError, PhysicalMemory};
use crate::frame_allocator::FrameSource;
use crate::pte::{Pte, PteFlags, PTE_ADDR_MASK};
use crate::types::{pd_index, pdpt_index, pml4_index, pt_index, AllocError};

/// Number of entries in each x86_64 page table.
pub const PAGE_TABLE_ENTRIES: usize = 512;
/// Size of one entry in bytes.
pub const PAGE_TABLE_ENTRY_SIZE: usize = 8;

const HIGH_RESERVED_MASK: usize = ((1usize << 63) - 1) & !((1usize << 52) - 1);
const OFFSET_2M_MASK: usize = (1usize << 21) - 1;
const OFFSET_1G_MASK: usize = (1usize << 30) - 1;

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
}

impl From<MemoryAccessError> for PagingError {
    fn from(value: MemoryAccessError) -> Self {
        Self::Backend(value)
    }
}

impl core::fmt::Display for PagingError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", self)
    }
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

fn validate_leaf_flags(flags: PteFlags) -> Result<(), PagingError> {
    if !flags.present || flags.ps {
        return Err(PagingError::InvalidFlags);
    }
    if !flags.is_wx_safe() {
        return Err(PagingError::WriteExecuteConflict);
    }
    Ok(())
}

fn validate_range(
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

fn release_frames<F: FrameSource>(frames: &mut F, allocated: &[PhysAddr; 3], count: usize) {
    for frame in allocated.iter().take(count) {
        let _ = frames.free_phys_frame(*frame);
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
                    release_frames(frames, &new_frames, allocated);
                    return Err(PagingError::FrameAllocationFailed);
                }
            };
            if !is_valid_phys_frame(frame) {
                let _ = frames.free_phys_frame(frame);
                release_frames(frames, &new_frames, allocated);
                return Err(PagingError::InvalidFrame);
            }
            if let Err(err) = memory.zero_frame(frame) {
                let _ = frames.free_phys_frame(frame);
                release_frames(frames, &new_frames, allocated);
                return Err(PagingError::Backend(err));
            }
            *slot = frame;
            allocated += 1;
        }

        let leaf = match Pte::from_phys(paddr, flags) {
            Some(leaf) => leaf,
            None => {
                release_frames(frames, &new_frames, allocated);
                return Err(PagingError::PhysicalAddressOutOfRange);
            }
        };

        // new_frames[needed - 1] is always the PT containing the leaf leaf PTE.
        let pt = new_frames[needed - 1];
        if let Err(err) = write_entry(memory, pt, indices[3], leaf) {
            release_frames(frames, &new_frames, allocated);
            return Err(err);
        }

        // Build links inside the new chain, deepest parent first.
        for index in (0..needed.saturating_sub(1)).rev() {
            let link = match make_link_entry(new_frames[index + 1]) {
                Ok(link) => link,
                Err(err) => {
                    release_frames(frames, &new_frames, allocated);
                    return Err(err);
                }
            };
            let entry_index = indices[level + 1 + index];
            if let Err(err) = write_entry(memory, new_frames[index], entry_index, link) {
                release_frames(frames, &new_frames, allocated);
                return Err(err);
            }
        }

        // Publish the new chain by writing the missing entry in the existing parent.
        let root_link = match make_link_entry(new_frames[0]) {
            Ok(link) => link,
            Err(err) => {
                release_frames(frames, &new_frames, allocated);
                return Err(err);
            }
        };
        if let Err(err) = write_entry(memory, current, indices[level], root_link) {
            release_frames(frames, &new_frames, allocated);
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
pub fn map_range<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    paddr: PhysAddr,
    size: usize,
    flags: PteFlags,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    validate_range(root, vaddr, paddr, size)?;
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
        if let Err(err) = map_page(root, page_vaddr, page_paddr, flags, memory, frames) {
            for previous in 0..page {
                if let Some(offset) = previous.checked_mul(PAGE_SIZE) {
                    if let Some(addr) = vaddr.0.checked_add(offset) {
                        let _ = unmap_page(root, VirtAddr(addr), memory, frames);
                    }
                }
            }
            return Err(err);
        }
    }
    Ok(())
}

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
    for level in (0..3).rev() {
        if !table_is_empty(memory, tables[level + 1])? {
            break;
        }
        write_entry(memory, tables[level], indices[level], Pte::from_raw(0))?;
        if let Err(err) = frames.free_phys_frame(tables[level + 1]) {
            return Err(PagingError::FrameFreeFailed(err));
        }
    }
    Ok(())
}

/// Unmap a virtual range, reclaiming empty page-table frames.
pub fn unmap_range<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    size: usize,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    validate_root(root)?;
    if (vaddr.0 & PAGE_MASK) != 0 {
        return Err(PagingError::MisalignedAddress);
    }
    if size % PAGE_SIZE != 0 {
        return Err(PagingError::MisalignedSize);
    }
    if !is_canonical_vaddr(vaddr.0) {
        return Err(PagingError::NonCanonicalAddress);
    }
    if size != 0 {
        let last = vaddr
            .0
            .checked_add(size - 1)
            .ok_or(PagingError::AddressOverflow)?;
        if !is_canonical_vaddr(last) {
            return Err(PagingError::NonCanonicalAddress);
        }
    }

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
        unmap_page(root, page_vaddr, memory, frames)?;
    }
    Ok(())
}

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
        if pdpt_raw & HIGH_RESERVED_MASK != 0 {
            return None;
        }
        let base = pdpt_raw & PTE_ADDR_MASK & !OFFSET_1G_MASK;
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
        if pd_raw & HIGH_RESERVED_MASK != 0 {
            return None;
        }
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

    #[test]
    fn map_translate_unmap_single_page() {
        let mut memory = TinyMemory::new();
        let mut frames = FrameAllocator::<1>::new(64).expect("valid");
        let root = frame_to_phys_for_test(0);
        frames.mark_range_reserved(0, 1).unwrap();
        let flags = PteFlags::kernel_rw();
        map_page(
            root,
            VirtAddr(0xFFFF_8000_0010_0000),
            PhysAddr(0x20_0000),
            flags,
            &mut memory,
            &mut frames,
        )
        .expect("map");
        assert_eq!(
            translate_address(root, VirtAddr(0xFFFF_8000_0010_0123), &memory),
            Some(PhysAddr(0x20_0123))
        );
        unmap_page(
            root,
            VirtAddr(0xFFFF_8000_0010_0000),
            &mut memory,
            &mut frames,
        )
        .expect("unmap");
        assert_eq!(
            translate_address(root, VirtAddr(0xFFFF_8000_0010_0000), &memory),
            None
        );
    }

    fn frame_to_phys_for_test(frame: usize) -> PhysAddr {
        PhysAddr(frame * PAGE_SIZE)
    }
}
