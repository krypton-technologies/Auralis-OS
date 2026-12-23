/// Physical memory map entry types (from Limine response).
/// These correspond to the Limine memory map entry types.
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
#[derive(Debug, Clone)]
pub struct MemoryRegion {
    /// Base physical address (4 KiB aligned).
    pub base: PhysAddr,
    /// Length in bytes (must be 4 KiB aligned).
    pub length: usize,
    /// Memory type from the Limine memory map.
    pub memory_type: MemoryType,
}

/// Physical address type.
/// Represents a physical address on the x86_64 platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct PhysAddr(pub usize);

/// VirtAddr - Virtual (linear) address type.
/// Represents a virtual address on the x86_64 platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct VirtAddr(pub usize);

/// Page size constants.
pub const PAGE_SIZE: usize = 4096;
pub const PAGE_SHIFT: usize = 12;
pub const PAGE_MASK: usize = (1usize << PAGE_SHIFT) - 1;

/// Page table entry bit positions and masks.
pub mod pte_bits {
    /// Present flag mask.
    pub const PRESENT: usize = 1 << 0;
    /// Write flag mask.
    pub const WRITABLE: usize = 1 << 1;
    /// User/Supervisor flag mask.
    pub const USER: usize = 1 << 2;
    /// Write-Through flag mask.
    pub const WT: usize = 1 << 3;
    /// Cache Disable flag mask.
    pub const CD: usize = 1 << 4;
    /// Accessed flag mask.
    pub const ACCESSED: usize = 1 << 5;
    /// Dirty flag mask.
    pub const DIRTY: usize = 1 << 6;
    /// Page Size flag mask (1 GiB huge page).
    pub const PS: usize = 1 << 7;
    /// Global flag mask.
    pub const GLOBAL: usize = 1 << 8;
    /// No-Execute flag mask.
    pub const NX: usize = 1 << 63; /* Bit 63 in x86-64 PTE */
}

/// Page table levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageLevel {
    PML4,
    PDPT,
    PD,
    PT,
}

/// Convert a physical address to a VirtAddr.
/// # Safety
/// The caller must ensure the physical address is valid and mapped.
pub unsafe fn phys_to_virt(p: PhysAddr) -> VirtAddr {
    VirtAddr(p.0 + 0xFFFF_8000_0000_0000)
}

/// Align a value up to a page boundary.
pub fn align_up(addr: usize, page_size: usize = PAGE_SIZE) -> usize {
    (addr + page_size - 1) & !(page_size - 1)
}

/// Align a value down to a page boundary.
pub fn align_down(addr: usize, page_size: usize = PAGE_SIZE) -> usize {
    addr & !(page_size - 1)
}

/// Calculate the frame index from a physical address.
pub fn phys_to_frame(addr: PhysAddr) -> usize {
    let frame = align_down(addr.0, PAGE_SIZE) / PAGE_SIZE;
    frame
}

/// Calculate a physical address from a frame index.
pub fn frame_to_phys(frame: usize) -> PhysAddr {
    PhysAddr(frame * PAGE_SIZE)
}

/// Mask to extract the lower 12 bits (page offset).
pub const PAGE_OFFSET_MASK: usize = PAGE_SIZE - 1;

/// Maximum physical address supported (52 bits = 4 PiB).
/// x86-64 typically supports 52 bits of physical addressing.
const MAX_PHYS_ADDR: usize = 1usize << 52;

/// Verify that a PhysAddr is aligned to a page boundary.
pub fn is_phys_aligned(addr: PhysAddr) -> bool {
    addr.0 % PAGE_SIZE == 0
}

/// Mask to extract the lower 9 bits of a level-4 (PML4) index.
const PML4_IDX_MASK: usize = 0x1FF;
/// Mask to extract the lower 9 bits of a level-3 (PDPT) index.
const PDPT_IDX_MASK: usize = 0x1FF;
/// Mask to extract the lower 9 bits of a level-2 (PD) index.
const PD_IDX_MASK: usize = 0x1FF;
/// Mask to extract the lower 9 bits of a level-1 (PT) index.
const PT_IDX_MASK: usize = 0x1FF;

/// Shift constants for page-table indexing.
/// PML4 -> PDPT: shift by 9 bits (each level has 512 entries).
/// PDPT -> PD: shift by 9 bits.
/// PD -> PT: shift by 9 bits.
/// PT -> offset: shift by 0 bits (within a 4 KiB page).
pub const PML4_SHIFT: usize = 39;
pub const PDPT_SHIFT: usize = 30;
pub const PD_SHIFT: usize = 21;
pub const PT_SHIFT: usize = 12;

/// Build a PML4 table index from a virtual address.
pub fn pml4_index(virt: usize) -> usize {
    (virt >> PML4_SHIFT) & PML4_IDX_MASK
}

/// Build a PDPT table index from a virtual address.
pub fn pdpt_index(virt: usize) -> usize {
    (virt >> PDPT_SHIFT) & PDPT_IDX_MASK
}

/// Build a PD table index from a virtual address.
pub fn pd_index(virt: usize) -> usize {
    (virt >> PD_SHIFT) & PD_IDX_MASK
}

/// Build a PT table index from a virtual address.
pub fn pt_index(virt: usize) -> usize {
    (virt >> PT_SHIFT) & PT_IDX_MASK
}

/// Mask for the page offset within a 4 KiB page.
pub const PAGE_OFFSET_MASK_LOWER: usize = PAGE_SIZE - 1;

/// Page table entry flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PteFlags {
    /// Present bit.
    pub present: bool,
    /// Writable bit.
    pub writable: bool,
    /// User accessible bit.
    pub user: bool,
    /// Write-Through flag.
    pub wt: bool,
    /// Cache Disable flag.
    pub cd: bool,
    /// Accessed flag.
    pub accessed: bool,
    /// Dirty flag.
    pub dirty: bool,
    /// Page Size (1 GiB huge page).
    pub ps: bool,
    /// Global flag.
    pub global: bool,
    /// No-Execute flag.
    pub nx: bool,
}

impl PteFlags {
    /// Create PTE flags from bitfield.
    pub const fn from_bits(bits: usize) -> Self {
        PteFlags {
            present: bits & PTE_BITS::PRESENT != 0,
            writable: bits & PTE_BITS::WRITABLE != 0,
            user: bits & PTE_BITS::USER != 0,
            wt: bits & PTE_BITS::WT != 0,
            cd: bits & PTE_BITS::CD != 0,
            accessed: bits & PTE_BITS::ACCESSED != 0,
            dirty: bits & PTE_BITS::DIRTY != 0,
            ps: bits & PTE_BITS::PS != 0,
            global: bits & PTE_BITS::GLOBAL != 0,
            nx: bits & PTE_BITS::NX != 0,
        }
    }

    /// Convert to raw bitfield value.
    pub const fn bits(self) -> usize {
        let mut bits = 0;
        if self.present { bits |= PTE_BITS::PRESENT; }
        if self.writable { bits |= PTE_BITS::WRITABLE; }
        if self.user { bits |= PTE_BITS::USER; }
        if self.wt { bits |= PTE_BITS::WT; }
        if self.cd { bits |= PTE_BITS::CD; }
        if self.accessed { bits |= PTE_BITS::ACCESSED; }
        if self.dirty { bits |= PTE_BITS::DIRTY; }
        if self.ps { bits |= PTE_BITS::PS; }
        if self.global { bits |= PTE_BITS::GLOBAL; }
        if self.nx { bits |= PTE_BITS::NX; }
        bits
    }
}

/// Page table entry bit constants.
pub mod PTE_BITS {
    /// Present flag mask.
    pub const PRESENT: usize = 1 << 0;
    /// Write flag mask.
    pub const WRITABLE: usize = 1 << 1;
    /// User/Supervisor flag mask.
    pub const USER: usize = 1 << 2;
    /// Write-Through flag mask.
    pub const WT: usize = 1 << 3;
    /// Cache Disable flag mask.
    pub const CD: usize = 1 << 4;
    /// Accessed flag mask.
    pub const ACCESSED: usize = 1 << 5;
    /// Dirty flag mask.
    pub const DIRTY: usize = 1 << 6;
    /// Page Size flag mask (1 GiB huge page).
    pub const PS: usize = 1 << 7;
    /// Global flag mask.
    pub const GLOBAL: usize = 1 << 8;
    /// No-Execute flag mask (bit 63).
    pub const NX: usize = 1 << 63;
}

/// A frame in the physical memory bitmap allocator.
/// Track which frames are allocated and which are free.
#[derive(Debug)]
pub struct FrameAllocator {
    /// Bitmap of frame allocation status.
    /// Each bit represents one 4 KiB frame.
    /// 0 = free, 1 = allocated.
    bitmap: Vec<u64>,
    /// Total number of frames in the bitmap.
    total_frames: usize,
    /// Number of free frames.
    free_frames: usize,
    /// Base physical address of the bitmap.
    bitmap_base: PhysAddr,
}

impl FrameAllocator {
    /// Create a new FrameAllocator with the given number of frames.
    /// 
    /// # Safety
    /// The caller must ensure that the bitmap memory is writable and
    /// that `total_frames` accurately reflects the usable physical memory.
    pub const fn new(total_frames: usize) -> Self {
        // Calculate bytes needed for the bitmap
        let bitmap_bytes = (total_frames + 63) / 64;
        FrameAllocator {
            bitmap: vec![0u64; bitmap_bytes],
            total_frames,
            free_frames: total_frames,
            bitmap_base: PhysAddr(0), // Will be set when mapped
        }
    }

    /// Mark a frame as allocated.
    pub fn allocate_frame(&mut self) -> Option<usize> {
        // Find a free bit in the bitmap
        for i in 0..self.bitmap.len() {
            if self.bitmap[i] != 0xFFFF_FFFF_FFFF_FFFF {
                // Find the first zero bit
                let bit_idx = i * 64;
                let mut word = self.bitmap[i];
                
                // Find trailing zeros (first zero bit)
                let bit_offset = word.trailing_zeros();
                
                if bit_offset < 64 {
                    // Mark this bit as allocated
                    self.bitmap[i] |= (1u64 << bit_offset);
                    
                    let frame = bit_idx + bit_offset;
                    self.free_frames -= 1;
                    return Some(frame);
                }
            }
        }
        None // Out of memory
    }

    /// Mark a frame as free.
    pub fn free_frame(&mut self, frame: usize) {
        if frame >= self.total_frames {
            return; // Frame outside bitmap
        }
        
        let idx = frame / 64;
        let offset = frame % 64;
        
        // Clear the bit (mark as free)
        self.bitmap[idx] &= !(1u64 << offset);
        
        if self.free_frames < self.total_frames {
            self.free_frames += 1;
        }
    }

    /// Check if a frame is allocated.
    pub fn is_frame_allocated(&self, frame: usize) -> bool {
        if frame >= self.total_frames {
            return true; // Out of range treated as allocated
        }
        
        let idx = frame / 64;
        let offset = frame % 64;
        
        (self.bitmap[idx] & (1u64 << offset)) != 0
    }

    /// Get the number of free frames.
    pub fn free_frame_count(&self) -> usize {
        self.free_frames
    }

    /// Get the total number of frames.
    pub fn total_frame_count(&self) -> usize {
        self.total_frames
    }

    /// Initialize the allocator from a memory map.
    /// 
    /// # Safety
    /// The memory map must be valid and the bitmap must be mapped at
    /// `bitmap_base` before calling this function.
    pub unsafe fn init_from_map(
        &mut self,
        memory_map: &[MemoryRegion],
        bitmap_base: PhysAddr,
        kernel_start: PhysAddr,
        kernel_end: PhysAddr,
    ) -> Result<(), AllocError> {
        self.bitmap_base = bitmap_base;
        
        // Calculate total usable frames from memory map
        let mut total_usable = 0usize;
        let mut reserved_frames = 0usize;
        
        for region in memory_map {
            match region.memory_type {
                MemoryType::Available => {
                    let region_frames = region.length / PAGE_SIZE;
                    if region.length % PAGE_SIZE == 0 {
                        total_usable += region_frames;
                    }
                }
                MemoryType::BootloaderReclaimable | MemoryType::KernelImage | 
                MemoryType::ACPI | MemoryType::DeviceMemory | 
                MemoryType::Framebuffer | MemoryType::APIC | 
                MemoryType::Initrd | MemoryType::ConfigurationTable => {
                    // These are reserved, count them for tracking
                    let region_frames = region.length / PAGE_SIZE;
                    if region.length % PAGE_SIZE == 0 {
                        reserved_frames += region_frames;
                    }
                }
                MemoryType::Count => {}
            }
        }
        
        // Set total_frames based on usable memory only
        // Subtract kernel image and bootloader regions
        let kernel_frames = if kernel_end.0 > kernel_start.0 {
            (kernel_end.0 - kernel_start.0) / PAGE_SIZE
        } else {
            0
        };
        
        // Add some overhead for the allocator itself
        let allocator_overhead_frames = 1; // For the bitmap itself
        
        self.total_frames = total_usable - kernel_frames - allocator_overhead_frames;
        self.free_frames = self.total_frames;
        
        // Mark reserved frames as allocated
        self.mark_reserved_frames(memory_map, kernel_start, kernel_end)?;
        
        Ok(())
    }

    /// Mark frames as reserved based on the memory map.
    fn mark_reserved_frames(
        &mut self,
        memory_map: &[MemoryRegion],
        kernel_start: PhysAddr,
        kernel_end: PhysAddr,
    ) -> Result<(), AllocError> {
        for region in memory_map {
            let start_frame = phys_to_frame(PhysAddr(region.base.0));
            let end_frame = phys_to_frame(PhysAddr(region.base.0 + region.length));
            
            // Clamp to bitmap bounds
            let start_frame = start_frame.min(self.total_frames.saturating_sub(1));
            let end_frame = end_frame.min(self.total_frames);
            
            for frame in start_frame..end_frame {
                self.allocate_frame().ok_or(AllocError::OutOfBounds)?;
            }
        }
        
        // Also mark kernel image frames as reserved
        if kernel_end.0 > kernel_start.0 {
            let kernel_start_frame = phys_to_frame(kernel_start);
            let kernel_end_frame = phys_to_frame(kernel_end);
            
            for frame in kernel_start_frame..kernel_end_frame {
                self.allocate_frame().ok_or(AllocError::OutOfBounds)?;
            }
        }
        
        Ok(())
    }
}

/// Errors that can occur during physical allocation.
#[derive(Debug, Clone, PartialEq)]
pub enum AllocError {
    /// Out of memory (no free frames).
    OutOfMemory,
    /// Frame index out of bounds.
    OutOfBounds,
    /// Invalid frame address.
    InvalidAddress,
    /// Frame is in a permanently reserved range and cannot be freed.
    ReservedFrame,
}

/// Physical frame deallocation and management.

/// Deallocate a frame (mark as free).
pub fn deallocate_frame(frames: &mut FrameAllocator, frame: usize) -> Result<(), AllocError> {
    if frame >= frames.total_frame_count() {
        return Err(AllocError::OutOfBounds);
    }
    
    if !frames.is_frame_allocated(frame) {
        return Err(AllocError::InvalidAddress);
    }
    
    frames.free_frame(frame);
    Ok(())
}

/// Calculate the number of frames needed for a given memory length.
pub fn len_to_frames(length: usize) -> usize {
    (length + PAGE_SIZE - 1) / PAGE_SIZE
}

/// Calculate the length covered by a given number of frames.
pub fn frames_to_len(frames: usize) -> usize {
    frames * PAGE_SIZE
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_frame_calculation() {
        // 4 KiB = 1 frame
        assert_eq!(len_to_frames(4096), 1);
        assert_eq!(len_to_frames(8192), 2);
        assert_eq!(len_to_frames(0), 0);
        
        // frames_to_len
        assert_eq!(frames_to_len(1), 4096);
        assert_eq!(frames_to_len(2), 8192);
    }
    
    #[test]
    fn test_phys_addr_alignment() {
        let aligned = PhysAddr(4096);
        let unaligned = PhysAddr(4097);
        
        assert!(is_phys_aligned(aligned));
        assert!(!is_phys_aligned(unaligned));
    }
    
    #[test]
    fn test_pte_bits() {
        let flags = PteFlags {
            present: true,
            writable: true,
            user: false,
            wt: false,
            cd: false,
            accessed: false,
            dirty: false,
            ps: false,
            global: false,
            nx: false,
        };
        
        assert_eq!(flags.bits(), 0x3); // PRESENT | WRITABLE
    }
}