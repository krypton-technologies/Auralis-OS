/// # Auralis Memory
/// Shared physical memory types and algorithms used by both the kernel and host test suite.
/// This crate provides the production implementations that both `auralis-os` (no_std kernel)
/// and `auralis-os-test` (host test, std) depend on, ensuring a single source of truth for
/// memory-management code.

/// Limine common magic (first two 64-bit words of every request/response)
pub const LIMINE_COMMON_MAGIC_0: u64 = 0x4b524480bb6aa000;
/// Limine common magic (second word)
pub const LIMINE_COMMON_MAGIC_1: u64 = 0x0a82e883a194f07b;

// Base revision tag: 3 x 64-bit values on 8-byte aligned boundary.
/// Requested base revision 6 (latest as of Limine v12.12.0)
pub const LIMINE_BASE_REVISION: [u64; 3] = [6, 0, 0];

// Request delimiters: bootloader only processes requests between these markers.
/// Start marker: 4 x 64-bit values on 8-byte aligned boundary
pub const LIMINE_REQUESTS_START_MARKER: [u64; 4] = [0, 0, 0, 0];
/// End marker: 2 x 64-bit values on 8-byte aligned boundary
pub const LIMINE_REQUESTS_END_MARKER: [u64; 2] = [0, 0];

/// Physical address mask constants.
pub const PML4_IDX_MASK: usize = 0x1FF;
pub const PDPT_IDX_MASK: usize = 0x1FF;
pub const PD_IDX_MASK: usize = 0x1FF;
pub const PT_IDX_MASK: usize = 0x1FF;

//! Page table levels in the x86_64 hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageLevel {
    /// Level 4 - Page Map Level 4
    PML4,
    /// Level 3 - Page Directory Pointer Table
    PDPT,
    /// Level 2 - Page Directory
    PD,
    /// Level 1 - Page Table
    PT,
}

/// Shift constants for page-table indexing.
///! PML4 -> PDPT: shift by 9 bits (each level has 512 entries).
///! PDPT -> PD: shift by 9 bits.
///! PD -> PT: shift by 9 bits.
///! PT -> offset: shift by 0 bits (within a 4 KiB page).
pub const PML4_SHIFT: usize = 39;
pub const PDPT_SHIFT: usize = 30;
pub const PD_SHIFT: usize = 21;
pub const PT_SHIFT: usize = 12;

//! Build a PML4 table index from a virtual address.
pub fn pml4_index(virt: usize) -> usize {
    (virt >> PML4_SHIFT) & PML4_IDX_MASK
}

///! Build a PDPT table index from a virtual address.
pub fn pdpt_index(virt: usize) -> usize {
    (virt >> PDPT_SHIFT) & PDPT_IDX_MASK
}

///! Build a PD table index from a virtual address.
pub fn pd_index(virt: usize) -> usize {
    (virt >> PD_SHIFT) & PD_IDX_MASK
}

///! Build a PT table index from a virtual address.
pub fn pt_index(virt: usize) -> usize {
    (virt >> PT_SHIFT) & PT_IDX_MASK
}

///! Mask for the page offset within a 4 KiB page.
pub const PAGE_OFFSET_MASK_LOWER: usize = PAGE_SIZE - 1;

//! Page table entry flags.
///! Mirrors the x86-64 PTE bitfield positions.
///! 
//!! Derives for PteFlags.
///! 
//!! Present bit.
///! 
//!! Writeable bit.
///! 
//!! User/Supervisor flag.
///! 
//!! Write-Through flag.
///! 
//!! Cache Disable flag.
///! 
//!! Accessed flag.
///! 
//!! Dirty flag.
///! 
//!! Page Size (1 GiB huge page).
///! 
//!! Global flag.
///! 
//!! No-Execute flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PteFlags {
    ///! Present bit.
    pub present: bool,
    ///! Writeable bit.
    pub writable: bool,
    ///! User/Supervisor flag.
    pub user: bool,
    ///! Write-Through flag.
    pub wt: bool,
    ///! Cache Disable flag.
    pub cd: bool,
    ///! Accessed flag.
    pub accessed: bool,
    ///! Dirty flag.
    pub dirty: bool,
    ///! Page Size (1 GiB huge page).
    pub ps: bool,
    ///! Global flag.
    pub global_flag: bool,
    ///! No-Execute flag.
    pub nx: bool,
}

impl PteFlags {
    ///! Create PTE flags from a raw bitfield.
    pub const fn from_bits(bits: usize) -> Self {
        PteFlags {
            present: bits & (1 << 0) != 0,
            writable: bits & (1 << 1) != 0,
            user: bits & (1 << 2) != 0,
            wt: bits & (1 << 3) != 0,
            cd: bits & (1 << 4) != 0,
            accessed: bits & (1 << 5) != 0,
            dirty: bits & (1 << 6) != 0,
            ps: bits & (1 << 7) != 0,
            global_flag: bits & (1 << 8) != 0,
            nx: bits & (1 << 63) != 0,
        }
    }

    ///! Convert to raw bitfield value.
    pub const fn bits(self) -> usize {
        let mut b = 0;
        if self.present { b |= 1 << 0; }
        if self.writable { b |= 1 << 1; }
        if self.user { b |= 1 << 2; }
        if self.wt { b |= 1 << 3; }
        if self.cd { b |= 1 << 4; }
        if self.accessed { b |= 1 << 5; }
        if self.dirty { b |= 1 << 6; }
        if self.ps { b |= 1 << 7; }
        if self.global_flag { b |= 1 << 8; }
        if self.nx { b |= 1 << 63; }
        b
    }
}

///! Calculate the number of frames needed for a given memory length.
///! Rounds up to the nearest frame (4 KiB boundary).
pub fn len_to_frames(length: usize) -> usize {
    (length + PAGE_SIZE - 1) / PAGE_SIZE
}

///! Calculate the length covered by a given number of frames.
pub fn frames_to_len(frames: usize) -> usize {
    frames * PAGE_SIZE
}

///! Align a physical address up to a page boundary.
pub fn align_phys_up(addr: usize) -> usize {
    align_up(addr, PAGE_SIZE)
}

///! Align a physical address down to a page boundary.
pub fn align_phys_down(addr: usize) -> usize {
    align_down(addr, PAGE_SIZE)
}

///! Align a value up to a page boundary.
pub fn align_up(addr: usize, page_size: usize) -> usize {
    (addr + page_size - 1) & !(page_size - 1)
}

///! Align a value down to a page boundary.
pub fn align_down(addr: usize, page_size: usize) -> usize {
    addr & !(page_size - 1)
}

///! Convert a physical address to a frame index.
///! Each frame is 4 KiB.
pub fn phys_to_frame(addr: PhysAddr) -> usize {
    let frame = addr.0 / PAGE_SIZE;
    frame
}

///! Convert a frame index to a physical address.
pub fn frame_to_phys(frame: usize) -> PhysAddr {
    PhysAddr(frame * PAGE_SIZE)
}

///! Maximum physical address supported (52 bits = 4 PiB).
pub const MAX_PHYS_ADDR_CONST: usize = 1usize << 52;

//! Verify that a physical address is aligned to a page boundary.
pub fn is_phys_aligned(addr: PhysAddr) -> bool {
    addr.0 % PAGE_SIZE == 0
}

/// PhysAddr wrapper type for physical addresses.
/// 
/// Wrapper type for physical addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysAddr(pub usize);

/// VirtAddr wrapper type for virtual addresses.
/// 
/// Wrapper type for virtual addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtAddr(pub usize);

/// PhysAddr::from(usize)
impl From<usize> for PhysAddr {
    fn from(value: usize) -> Self {
        PhysAddr(value)
    }
}

/// VirtAddr::from(usize)
impl From<usize> for VirtAddr {
    fn from(value: usize) -> Self {
        VirtAddr(value)
    }
}

/// Physical memory map entry types (from Limine response).
/// 
/// These correspond to the Limine memory map entry types.
/// 
/// Derives for MemoryType.
/// 
/// Repr representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum MemoryType {
    /// Available memory that the kernel may use.
    Available = 0,
    /// Reserved memory for the bootloader.
    BootloaderReclaimable = 1,
    /// Reserved memory for the kernel image.
    KernelImage = 2,
    /// Reserved memory for ACPI.
    ACPI = 3,
    /// Reserved memory for device memory.
    DeviceMemory = 4,
    /// Reserved memory for the framebuffer.
    Framebuffer = 5,
    /// Reserved memory for APIC.
    APIC = 6,
    /// Reserved memory for the initrd.
    Initrd = 7,
    /// Reserved memory for the configuration table.
    ConfigurationTable = 8,
    /// Number of memory types (for iteration/bounds checking).
    Count = 9,
}

/// A region of physical memory with its type.
/// 
/// Derives for MemoryRegion.
/// 
/// Base physical address.
/// 
/// Length in bytes.
/// 
/// Memory type.
#[derive(Debug, Clone)]
pub struct MemoryRegion {
    /// Base physical address (4 KiB aligned).
    pub base: PhysAddr,
    /// Length in bytes (must be 4 KiB aligned).
    pub length: usize,
    /// Memory type from the Limine memory map.
    pub memory_type: MemoryType,
}

/// Page size constants.
pub const PAGE_SIZE: usize = 4096;
pub const PAGE_SHIFT: usize = 12;
pub const PAGE_MASK: usize = (1usize << PAGE_SHIFT) - 1;

//! Page table levels in the x86_64 hierarchy.
///! 
///! Derives for PageLevel.
///! 
//!! PML4 level.
///! 
//!! PDPT level.
///! 
//!! PD level.
///! 
//!! PT level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageLevel {
    /// Level 4 - Page Map Level 4
    PML4,
    /// Level 3 - Page Directory Pointer Table
    PDPT,
    /// Level 2 - Page Directory
    PD,
    /// Level 1 - Page Table
    PT,
}

/// Shift constants for page-table indexing.
///! PML4 -> PDPT: shift by 9 bits (each level has 512 entries).
///! PDPT -> PD: shift by 9 bits.
///! PD -> PT: shift by 9 bits.
///! PT -> offset: shift by 0 bits (within a 4 KiB page).
pub const PML4_SHIFT: usize = 39;
pub const PDPT_SHIFT: usize = 30;
pub const PD_SHIFT: usize = 21;
pub const PT_SHIFT: usize = 12;

//! Build a PML4 table index from a virtual address.
pub fn pml4_index(virt: usize) -> usize {
    (virt >> PML4_SHIFT) & PML4_IDX_MASK
}

///! Build a PDPT table index from a virtual address.
pub fn pdpt_index(virt: usize) -> usize {
    (virt >> PDPT_SHIFT) & PDPT_IDX_MASK
}

///! Build a PD table index from a virtual address.
pub fn pd_index(virt: usize) -> usize {
    (virt >> PD_SHIFT) & PD_IDX_MASK
}

///! Build a PT table index from a virtual address.
pub fn pt_index(virt: usize) -> usize {
    (virt >> PT_SHIFT) & PT_IDX_MASK
}

///! Mask for the page offset within a 4 KiB page.
pub const PAGE_OFFSET_MASK_LOWER: usize = PAGE_SIZE - 1;

//! Page table entry flags.
///! Mirrors the x86-64 PTE bitfield positions.
///! 
//!! Derives for PteFlags.
///! 
//!! Present bit.
///! 
//!! Writeable bit.
///! 
//!! User/Supervisor flag.
///! 
//!! Write-Through flag.
///! 
//!! Cache Disable flag.
///! 
//!! Accessed flag.
///! 
//!! Dirty flag.
///! 
//!! Page Size (1 GiB huge page).
///! 
//!! Global flag.
///! 
//!! No-Execute flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PteFlags {
    ///! Present bit.
    pub present: bool,
    ///! Writeable bit.
    pub writable: bool,
    ///! User/Supervisor flag.
    pub user: bool,
    ///! Write-Through flag.
    pub wt: bool,
    ///! Cache Disable flag.
    pub cd: bool,
    ///! Accessed flag.
    pub accessed: bool,
    ///! Dirty flag.
    pub dirty: bool,
    ///! Page Size (1 GiB huge page).
    pub ps: bool,
    ///! Global flag.
    pub global_flag: bool,
    ///! No-Execute flag.
    pub nx: bool,
}

impl PteFlags {
    ///! Create PTE flags from a raw bitfield.
    pub const fn from_bits(bits: usize) -> Self {
        PteFlags {
            present: bits & (1 << 0) != 0,
            writable: bits & (1 << 1) != 0,
            user: bits & (1 << 2) != 0,
            wt: bits & (1 << 3) != 0,
            cd: bits & (1 << 4) != 0,
            accessed: bits & (1 << 5) != 0,
            dirty: bits & (1 << 6) != 0,
            ps: bits & (1 << 7) != 0,
            global_flag: bits & (1 << 8) != 0,
            nx: bits & (1 << 63) != 0,
        }
    }

    ///! Convert to raw bitfield value.
    pub const fn bits(self) -> usize {
        let mut b = 0;
        if self.present { b |= 1 << 0; }
        if self.writable { b |= 1 << 1; }
        if self.user { b |= 1 << 2; }
        if self.wt { b |= 1 << 3; }
        if self.cd { b |= 1 << 4; }
        if self.accessed { b |= 1 << 5; }
        if self.dirty { b |= 1 << 6; }
        if self.ps { b |= 1 << 7; }
        if self.global_flag { b |= 1 << 8; }
        if self.nx { b |= 1 << 63; }
        b
    }
}

///! Calculate the number of frames needed for a given memory length.
///! Rounds up to the nearest frame (4 KiB boundary).
pub fn len_to_frames(length: usize) -> usize {
    (length + PAGE_SIZE - 1) / PAGE_SIZE
}

///! Calculate the length covered by a given number of frames.
pub fn frames_to_len(frames: usize) -> usize {
    frames * PAGE_SIZE
}

///! Align a physical address up to a page boundary.
pub fn align_phys_up(addr: usize) -> usize {
    align_up(addr, PAGE_SIZE)
}

///! Align a physical address down to a page boundary.
pub fn align_phys_down(addr: usize) -> usize {
    align_down(addr, PAGE_SIZE)
}

///! Align a value up to a page boundary.
pub fn align_up(addr: usize, page_size: usize) -> usize {
    (addr + page_size - 1) & !(page_size - 1)
}

///! Align a value down to a page boundary.
pub fn align_down(addr: usize, page_size: usize) -> usize {
    addr & !(page_size - 1)
}

///! Convert a physical address to a frame index.
///! Each frame is 4 KiB.
pub fn phys_to_frame(addr: PhysAddr) -> usize {
    let frame = addr.0 / PAGE_SIZE;
    frame
}

///! Convert a frame index to a physical address.
pub fn frame_to_phys(frame: usize) -> PhysAddr {
    PhysAddr(frame * PAGE_SIZE)
}

///! Maximum physical address supported (52 bits = 4 PiB).
pub const MAX_PHYS_ADDR_CONST: usize = 1usize << 52;

//! Verify that a physical address is aligned to a page boundary.
pub fn is_phys_aligned(addr: PhysAddr) -> bool {
    addr.0 % PAGE_SIZE == 0
}