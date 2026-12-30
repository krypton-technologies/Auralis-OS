//! # Auralis Memory
//!
//! Shared `no_std` physical memory types, frame allocator, and four-level
//! x86_64 paging algorithms used by both the `auralis-os` kernel and the
//! `auralis-os-test` host test suite.
//!
//! This crate is the single source of truth for production memory-management
//! logic. It contains no heap-allocated host backend and performs no CR3
//! switches, TLB invalidation, or other privileged hardware activation. The
//! host test crate supplies only a physical-memory backend implementation and
//! exercises the exact algorithms exported here.
//!
//! ## Components
//!
//! * [`address`], [`alignment`], [`types`], and [`memory_map`] provide checked
//!   address arithmetic, canonical-address validation, alignment helpers,
//!   page-table indexing, and memory-map region validation.
//! * [`pte`] defines x86_64 page-table entries and flags, including the W^X
//!   policy helper [`PteFlags::is_wx_safe`].
//! * [`frame_allocator`] implements [`FrameAllocator`], a fixed-capacity inline
//!   dual-bitmap allocator with const-generic capacity, out-of-memory handling,
//!   double-free detection, and permanent reserved-frame protection. It does
//!   not allocate heap memory.
//! * [`limine`] contains the Limine v12.12.0 ABI definitions and the safe,
//!   heap-free validation/conversion/initialization helpers used by the
//!   kernel's isolated boot-protocol boundary.
//! * [`backend`] defines the [`PhysicalMemory`] trait used by paging code to
//!   read and write page tables without assuming identity-mapped or host
//!   memory.
//! * [`page_table`] implements four-level x86_64 mapping, range mapping,
//!   unmapping with empty-table reclamation, and address translation over any
//!   [`PhysicalMemory`] and [`FrameSource`]. Intermediate entries are kept
//!   permissive so leaf permissions remain authoritative, W^X-violating leaf
//!   flags are rejected, and failures roll back newly allocated tables.
//!
//! ## Scope and limitations
//!
//! These algorithms manage page-table memory only. They do not load CR3,
//! invalidate TLB entries, handle interrupts, or enable hardware paging, and
//! host tests cannot replace hardware verification on real page tables.
//! Huge pages are detected during translation and rejected by the 4 KiB
//! mapping and unmapping paths rather than modified.

#![no_std]
#![forbid(unsafe_code)]

pub mod address;
pub mod alignment;
pub mod backend;
pub mod frame_allocator;
pub mod limine;
pub mod memory_map;
pub mod page_table;
pub mod pte;
pub mod types;

pub use address::{
    checked_frame_to_phys, frame_to_phys, is_canonical_vaddr, is_phys_aligned, is_valid_phys_frame,
    phys_to_frame, PhysAddr, VirtAddr, MAX_PHYS_ADDR, MAX_PHYS_ADDR_CONST, PAGE_MASK, PAGE_SHIFT,
    PAGE_SIZE,
};
pub use alignment::{
    align_down, align_phys_down, align_phys_up, align_up, checked_align_down, checked_align_up,
    checked_frames_to_len, checked_len_to_frames, frames_to_len, len_to_frames,
};
pub use backend::{read_pte_checked, write_pte_checked, MemoryAccessError, PhysicalMemory};
pub use frame_allocator::{deallocate_frame, FrameAllocator, FrameSource, DEFAULT_BITMAP_WORDS};
pub use memory_map::MemoryRegion;
pub use page_table::{
    is_mapped, map_page, map_range, translate_address, unmap_page, unmap_range, PagingError,
    PAGE_TABLE_ENTRIES, PAGE_TABLE_ENTRY_SIZE,
};
pub use pte::{
    Pte, PteFlags, PTE_ACCESSED, PTE_ADDR_MASK, PTE_CACHE_DISABLE, PTE_DIRTY, PTE_GLOBAL,
    PTE_NO_EXECUTE, PTE_PAGE_SIZE, PTE_PRESENT, PTE_USER, PTE_WRITABLE, PTE_WRITE_THROUGH,
};
pub use types::{
    pd_index, pdpt_index, pml4_index, pt_index, AllocError, MemoryType, PageLevel, PDPT_IDX_MASK,
    PDPT_SHIFT, PD_IDX_MASK, PD_SHIFT, PML4_IDX_MASK, PML4_SHIFT, PT_IDX_MASK, PT_SHIFT,
};

/// Authoritative Limine common magic (first 64-bit word of every request/response).
/// Per Limine v12.12.0 header (`limine-protocol/include/limine.h`).
pub const LIMINE_COMMON_MAGIC_0: u64 = 0xc7b1dd30df4c8b88;
/// Authoritative Limine common magic (second 64-bit word of every request/response).
pub const LIMINE_COMMON_MAGIC_1: u64 = 0x0a82e883a194f07b;

/// Requested Limine base revision (array of three 64-bit values).
/// Per Limine v12.12.0: {0xf9562b2d5c95a6c8, 0x6a7b384944536bdc, N}.
/// Base revision 6 is the latest revision specified by Limine v12.12.0;
/// the bootloader overwrites the third word with 0 when it is supported.
pub const LIMINE_BASE_REVISION: [u64; 3] = [0xf9562b2d5c95a6c8, 0x6a7b384944536bdc, 6];
/// Limine request start delimiter.
pub const LIMINE_REQUESTS_START_MARKER: [u64; 4] = [
    0xf6b8f4b39de7d1ae,
    0xfab91a6940fcb9cf,
    0x785c6ed015d3e316,
    0x181e920a7852b9d9,
];
/// Limine request end delimiter.
pub const LIMINE_REQUESTS_END_MARKER: [u64; 2] = [0xadc0e0531bb10d03, 0x9572709f31764c62];

/// Backwards-compatible alias for the 4 KiB page offset mask.
pub const PAGE_OFFSET_MASK_LOWER: usize = PAGE_MASK;
