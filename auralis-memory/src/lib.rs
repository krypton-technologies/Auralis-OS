//! # Auralis Memory
//!
//! Shared physical memory types and algorithms used by both the kernel and host test suite.

/// PhysAddr wrapper type for physical addresses.
pub struct PhysAddr(pub usize);

//! VirtAddr wrapper type for virtual addresses.
pub struct VirtAddr(pub usize);

//! Physical memory map entry types (from Limine response).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum MemoryType {
    Available = 0,
    BootloaderReclaimable = 1,
    KernelImage = 2,
    ACPI = 3,
    DeviceMemory = 4,
    Framebuffer = 5,
    APIC = 6,
    Initrd = 7,
    ConfigurationTable = 8,
    Count = 9,
}

///! A region of physical memory with its type.
#[derive(Debug, Clone)]
pub struct MemoryRegion {
    ///! Base physical address (4 KiB aligned).
    pub base: PhysAddr,
    ///! Length in bytes (must be 4 KiB aligned).
    pub length: usize,
    ///! Memory type from the Limine memory map.
    pub memory_type: MemoryType,
}

///! Page size constants.
pub const PAGE_SIZE: usize = 4096;
pub const PAGE_SHIFT: usize = 12;
pub const PAGE_MASK: usize = (1usize << PAGE_SHIFT) - 1;

//! Page table levels in the x86_64 hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageLevel {
    PML4,     // Level 4 - Page Map Level 4
    PDPT,     // Level 3 - Page Directory Pointer Table
    PD,       // Level 2 - Page Directory
    PT,       // Level 1 - Page Table
}

///! Shift constants for page-table indexing.
///! PML4 -> PDPT: shift by 9 bits (each level has 512 entries).
///! PDPT -> PD: shift by 9 bits.
///! PD -> PT: shift by 9 bits.
///! PT -> offset: shift by 0 bits (within a 4 KiB page).
pub const PML4_SHIFT: usize = 39;
pub const PDPT_SHIFT: usize = 30;
pub const PD_SHIFT: usize = 21;
pub const PT_SHIFT: usize = 12;

//!! Build a PML4 table index from a virtual address.
pub fn pml4_index(virt: usize) -> usize {
    (virt >> PML4_SHIFT) & 0x1FF
}

///!! Build a PDPT table index from a virtual address.
pub fn pdpt_index(virt: usize) -> usize {
    (virt >> PDPT_SHIFT) & 0x1FF
}

///!! Build a PD table index from a virtual address.
pub fn pd_index(virt: usize) -> usize {
    (virt >> PD_SHIFT) & 0x1FF
}

///!! Build a PT table index from a virtual address.
pub fn pt_index(virt: usize) -> usize {
    (virt >> PT_SHIFT) & 0x1FF
}

///!! Mask for the page offset within a 4 KiB page.
pub const PAGE_OFFSET_MASK_LOWER: usize = PAGE_SIZE - 1;

//!! Page table entry flags.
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