//! Physical and virtual address types, page constants, and canonical-address helpers.

/// Size of a physical page / frame in bytes (4 KiB).
pub const PAGE_SIZE: usize = 4096;

/// Number of bits in the page offset.
pub const PAGE_SHIFT: usize = 12;

/// Mask for the offset within a 4 KiB page.
pub const PAGE_MASK: usize = PAGE_SIZE - 1;

/// Maximum supported physical address (exclusive), 52 bits (4 PiB).
pub const MAX_PHYS_ADDR: usize = 1usize << 52;

/// Backwards-compatible alias for [`MAX_PHYS_ADDR`].
pub const MAX_PHYS_ADDR_CONST: usize = MAX_PHYS_ADDR;

/// A physical memory address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PhysAddr(pub usize);

/// A virtual memory address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct VirtAddr(pub usize);

impl PhysAddr {
    /// Construct a physical address.
    pub const fn new(addr: usize) -> Self {
        Self(addr)
    }

    /// Return the raw numeric address.
    pub const fn as_usize(self) -> usize {
        self.0
    }

    /// Return the frame index for an aligned physical address.
    pub const fn frame_index(self) -> usize {
        self.0 >> PAGE_SHIFT
    }
}

impl VirtAddr {
    /// Construct a virtual address.
    pub const fn new(addr: usize) -> Self {
        Self(addr)
    }

    /// Return the raw numeric address.
    pub const fn as_usize(self) -> usize {
        self.0
    }
}

impl From<usize> for PhysAddr {
    fn from(value: usize) -> Self {
        Self(value)
    }
}

impl From<usize> for VirtAddr {
    fn from(value: usize) -> Self {
        Self(value)
    }
}

/// Return true when a 64-bit x86_64 virtual address is canonical for 4-level paging.
///
/// For 48-bit canonical addresses, bits 63..48 must all equal bit 47.
pub const fn is_canonical_vaddr(addr: usize) -> bool {
    let sign = (addr >> 47) & 1;
    let upper = addr >> 48;
    if sign == 0 {
        upper == 0
    } else {
        upper == 0xFFFF
    }
}

/// Return true when `addr` is 4 KiB aligned and below the 52-bit physical limit.
pub const fn is_valid_phys_frame(addr: PhysAddr) -> bool {
    addr.0 < MAX_PHYS_ADDR && (addr.0 & PAGE_MASK) == 0
}

/// Convert a physical address to a frame index by shifting off the page offset.
pub const fn phys_to_frame(addr: PhysAddr) -> usize {
    addr.0 >> PAGE_SHIFT
}

/// Convert a frame index to a physical address.
pub const fn frame_to_phys(frame: usize) -> PhysAddr {
    PhysAddr(frame << PAGE_SHIFT)
}

/// Checked conversion from frame index to a valid physical frame address.
pub const fn checked_frame_to_phys(frame: usize) -> Option<PhysAddr> {
    let Some(addr) = frame.checked_mul(PAGE_SIZE) else {
        return None;
    };
    if addr >= MAX_PHYS_ADDR {
        return None;
    }
    Some(PhysAddr(addr))
}

/// Return true when a physical address is aligned to a 4 KiB page boundary.
pub const fn is_phys_aligned(addr: PhysAddr) -> bool {
    (addr.0 & PAGE_MASK) == 0
}
