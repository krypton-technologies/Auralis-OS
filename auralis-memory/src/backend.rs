//! Backend abstraction for physical-memory access.
//!
//! The paging algorithms are generic over [`PhysicalMemory`]. The production
//! crate contains no host `Vec`-backed backend; the host test crate implements
//! this trait for its own test memory so the exact same paging algorithms run
//! on both host and kernel targets.

use crate::address::{is_phys_aligned, PhysAddr};
use crate::pte::Pte;

/// Errors that a physical-memory backend may return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryAccessError {
    /// The physical address is not aligned for the requested width.
    Unaligned,
    /// The physical address is outside the backend's mapped range.
    OutOfBounds,
    /// Address arithmetic overflowed.
    Overflow,
}

impl core::fmt::Display for MemoryAccessError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let text = match self {
            Self::Unaligned => "unaligned physical memory access",
            Self::OutOfBounds => "physical memory access out of bounds",
            Self::Overflow => "physical address overflow",
        };
        f.write_str(text)
    }
}

/// Read/write access to physical memory containing page tables.
///
/// Implementations are responsible for bounds and alignment validation and
/// must return errors rather than panicking. All paging algorithms in
/// [`crate::page_table`] operate exclusively through this trait.
pub trait PhysicalMemory {
    /// Read a 64-bit value from an 8-byte-aligned physical address.
    fn read_u64_phys(&self, addr: PhysAddr) -> Result<u64, MemoryAccessError>;

    /// Write a 64-bit value to an 8-byte-aligned physical address.
    fn write_u64_phys(&mut self, addr: PhysAddr, value: u64) -> Result<(), MemoryAccessError>;

    /// Read one page-table entry from an aligned 4 KiB page and index.
    fn read_pte(&self, table: PhysAddr, index: usize) -> Result<Pte, MemoryAccessError> {
        read_pte_checked(self, table, index)
    }

    /// Write one page-table entry to an aligned 4 KiB page and index.
    fn write_pte(
        &mut self,
        table: PhysAddr,
        index: usize,
        entry: Pte,
    ) -> Result<(), MemoryAccessError> {
        write_pte_checked(self, table, index, entry)
    }

    /// Zero an entire 4 KiB physical frame.
    fn zero_frame(&mut self, frame: PhysAddr) -> Result<(), MemoryAccessError> {
        if !is_phys_aligned(frame) {
            return Err(MemoryAccessError::Unaligned);
        }
        for index in 0..512usize {
            let offset = index.checked_mul(8).ok_or(MemoryAccessError::Overflow)?;
            let addr = frame
                .0
                .checked_add(offset)
                .map(PhysAddr)
                .ok_or(MemoryAccessError::Overflow)?;
            self.write_u64_phys(addr, 0)?;
        }
        Ok(())
    }
}

/// Read a page-table entry with checked table alignment, index, and address math.
pub fn read_pte_checked<M: PhysicalMemory + ?Sized>(
    memory: &M,
    table: PhysAddr,
    index: usize,
) -> Result<Pte, MemoryAccessError> {
    let addr = pte_address(table, index)?;
    let raw = memory.read_u64_phys(addr)?;
    Ok(Pte::from_raw(raw as usize))
}

/// Write a page-table entry with checked table alignment, index, and address math.
pub fn write_pte_checked<M: PhysicalMemory + ?Sized>(
    memory: &mut M,
    table: PhysAddr,
    index: usize,
    entry: Pte,
) -> Result<(), MemoryAccessError> {
    let addr = pte_address(table, index)?;
    memory.write_u64_phys(addr, entry.raw as u64)
}

fn pte_address(table: PhysAddr, index: usize) -> Result<PhysAddr, MemoryAccessError> {
    if !is_phys_aligned(table) {
        return Err(MemoryAccessError::Unaligned);
    }
    if index >= 512 {
        return Err(MemoryAccessError::OutOfBounds);
    }
    let offset = index.checked_mul(8).ok_or(MemoryAccessError::Overflow)?;
    let addr = table
        .0
        .checked_add(offset)
        .ok_or(MemoryAccessError::Overflow)?;
    Ok(PhysAddr(addr))
}
