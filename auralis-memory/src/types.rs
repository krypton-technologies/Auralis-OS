//! Core memory-management types shared by the kernel and host tests.

/// Page-table levels in the x86_64 four-level hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageLevel {
    /// Level 4: Page Map Level 4.
    PML4,
    /// Level 3: Page Directory Pointer Table.
    PDPT,
    /// Level 2: Page Directory.
    PD,
    /// Level 1: Page Table.
    PT,
}

/// Shift for the PML4 index (bits 47..39).
pub const PML4_SHIFT: usize = 39;
/// Shift for the PDPT index (bits 38..30).
pub const PDPT_SHIFT: usize = 30;
/// Shift for the PD index (bits 29..21).
pub const PD_SHIFT: usize = 21;
/// Shift for the PT index (bits 20..12).
pub const PT_SHIFT: usize = 12;

/// Mask for a 9-bit page-table index.
pub const PML4_IDX_MASK: usize = 0x1FF;
/// Mask for a 9-bit page-table index.
pub const PDPT_IDX_MASK: usize = 0x1FF;
/// Mask for a 9-bit page-table index.
pub const PD_IDX_MASK: usize = 0x1FF;
/// Mask for a 9-bit page-table index.
pub const PT_IDX_MASK: usize = 0x1FF;

impl PageLevel {
    /// Return the shift amount for this level.
    pub const fn shift(self) -> usize {
        match self {
            Self::PML4 => PML4_SHIFT,
            Self::PDPT => PDPT_SHIFT,
            Self::PD => PD_SHIFT,
            Self::PT => PT_SHIFT,
        }
    }

    /// Return the 9-bit index mask for this level.
    pub const fn mask(self) -> usize {
        match self {
            Self::PML4 => PML4_IDX_MASK,
            Self::PDPT => PDPT_IDX_MASK,
            Self::PD => PD_IDX_MASK,
            Self::PT => PT_IDX_MASK,
        }
    }

    /// Extract this level's index from a virtual address.
    pub const fn index(self, virt: usize) -> usize {
        (virt >> self.shift()) & self.mask()
    }
}

/// Build a PML4 table index from a virtual address.
pub const fn pml4_index(virt: usize) -> usize {
    PageLevel::PML4.index(virt)
}

/// Build a PDPT table index from a virtual address.
pub const fn pdpt_index(virt: usize) -> usize {
    PageLevel::PDPT.index(virt)
}

/// Build a PD table index from a virtual address.
pub const fn pd_index(virt: usize) -> usize {
    PageLevel::PD.index(virt)
}

/// Build a PT table index from a virtual address.
pub const fn pt_index(virt: usize) -> usize {
    PageLevel::PT.index(virt)
}

/// Errors returned by frame allocation and memory-map initialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocError {
    /// Frame index or memory range lies outside allocator bounds.
    OutOfBounds,
    /// An attempt was made to free a frame that is already free.
    DoubleFree,
    /// An attempt was made to free a permanently reserved frame.
    ReservedFrame,
    /// An address is not valid for this operation.
    InvalidAddress,
    /// An address, length, or table is not aligned correctly.
    InvalidAlignment,
    /// The requested allocator capacity is invalid.
    InvalidCapacity,
    /// The memory map requires more frames than the allocator can track.
    CapacityExceeded,
    /// The supplied memory map is malformed or inconsistent.
    InvalidMemoryMap,
    /// No free frame remains.
    OutOfMemory,
}

impl core::fmt::Display for AllocError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let text = match self {
            Self::OutOfBounds => "frame or range out of bounds",
            Self::DoubleFree => "double free of frame",
            Self::ReservedFrame => "frame is permanently reserved",
            Self::InvalidAddress => "invalid address",
            Self::InvalidAlignment => "invalid alignment",
            Self::InvalidCapacity => "invalid allocator capacity",
            Self::CapacityExceeded => "memory map exceeds allocator capacity",
            Self::InvalidMemoryMap => "invalid memory map",
            Self::OutOfMemory => "out of memory",
        };
        f.write_str(text)
    }
}

/// Physical memory region types from the Limine memory map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum MemoryType {
    /// Memory available for general allocation.
    Available = 0,
    /// Memory reclaimable from the bootloader.
    BootloaderReclaimable = 1,
    /// Memory occupied by the kernel image.
    KernelImage = 2,
    /// ACPI reclaimed memory.
    ACPI = 3,
    /// Device / MMIO memory.
    DeviceMemory = 4,
    /// Framebuffer memory.
    Framebuffer = 5,
    /// APIC memory.
    APIC = 6,
    /// Initial ramdisk memory.
    Initrd = 7,
    /// Bootloader configuration table memory.
    ConfigurationTable = 8,
    /// Number of memory types.
    Count = 9,
}

impl MemoryType {
    /// Return true only for genuinely allocatable memory.
    pub const fn is_available(self) -> bool {
        matches!(self, Self::Available)
    }
}
