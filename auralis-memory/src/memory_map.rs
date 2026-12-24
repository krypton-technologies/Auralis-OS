//! Physical memory-map region descriptions shared by boot and allocator code.

use crate::address::{PhysAddr, MAX_PHYS_ADDR, PAGE_SHIFT};
use crate::types::{AllocError, MemoryType};

/// A contiguous region of physical memory and its bootloader-provided type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryRegion {
    /// Base physical address. Must be 4 KiB aligned.
    pub base: PhysAddr,
    /// Length in bytes. Must be a multiple of 4 KiB.
    pub length: usize,
    /// Type of memory described by this region.
    pub memory_type: MemoryType,
}

impl MemoryRegion {
    /// Construct a memory-map region.
    pub const fn new(base: PhysAddr, length: usize, memory_type: MemoryType) -> Self {
        Self {
            base,
            length,
            memory_type,
        }
    }

    /// Return true when this region is genuinely available for allocation.
    pub const fn is_available(&self) -> bool {
        self.memory_type.is_available()
    }

    /// Validate alignment and bounds, returning the half-open frame range.
    ///
    /// The end frame is exclusive. An empty region with aligned base/length
    /// yields an empty frame range and is valid.
    pub fn frame_range(&self) -> Result<(usize, usize), AllocError> {
        if (self.base.0 & (crate::address::PAGE_SIZE - 1)) != 0
            || self.length % crate::address::PAGE_SIZE != 0
        {
            return Err(AllocError::InvalidAlignment);
        }
        let end = self
            .base
            .0
            .checked_add(self.length)
            .ok_or(AllocError::InvalidAddress)?;
        if end > MAX_PHYS_ADDR {
            return Err(AllocError::InvalidAddress);
        }
        Ok((self.base.0 >> PAGE_SHIFT, end >> PAGE_SHIFT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_frame_range_is_half_open() {
        let region = MemoryRegion::new(PhysAddr(0x2000), 3 * 4096, MemoryType::Available);
        assert_eq!(region.frame_range(), Ok((2, 5)));
    }

    #[test]
    fn region_rejects_unaligned_or_overflowing_bounds() {
        let unaligned = MemoryRegion::new(PhysAddr(0x1001), 4096, MemoryType::Available);
        assert_eq!(unaligned.frame_range(), Err(AllocError::InvalidAlignment));

        let bad_len = MemoryRegion::new(PhysAddr(0x1000), 4097, MemoryType::Available);
        assert_eq!(bad_len.frame_range(), Err(AllocError::InvalidAlignment));

        let overflow =
            MemoryRegion::new(PhysAddr(MAX_PHYS_ADDR - 4096), 8192, MemoryType::Available);
        assert_eq!(overflow.frame_range(), Err(AllocError::InvalidAddress));
    }
}
