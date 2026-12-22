//! Physical and virtual memory management for Auralis OS

use core::fmt;
use crate::arch::{Self, VirtAddr, PhysAddr, PageSize};
use crate::interrupts::ExceptionFrame;

// Page table entry flags
const PT_PRESENT: u64 = 1 << 0;
const PT_WRITE: u64 = 1 << 1;
const PT_USER: u64 = 1 << 2;
const PT_WRITETHROUGH: u64 = 1 << 3;
const PT_CACHE_DISABLE: u64 = 1 << 4;
const PT_ACCESSED: u64 = 1 << 5;
const PT_DIRTY: u64 = 1 << 6;
const PT_PS: u64 = 1 << 7;
const PT_GLOBAL: u64 = 1 << 8;
const PT_AVAILABLE_1: u64 = 1 << 9;
const PT_NO_EXECUTE: u64 = 1 << 63; // x86-64 long mode

/// A mapping from a virtual address to a physical address.
/// This is the fundamental unit of virtual memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(align(4))]
pub struct Page {
    /// The start of the page, aligned to 4 KiB
    pub start: VirtAddr,
    /// The physical page frame number (PFN)
    pub pfn: u64,
    /// Whether the page is present in memory
    pub present: bool,
    /// Whether the page is writable
    pub writable: bool,
    /// Whether the page is user-accessible
    pub user: bool,
}

/// A virtual address range, used for describing memory regions
#[derive(Debug, Clone)]
pub struct Range {
    /// Start address (inclusive)
    pub start: VirtAddr,
    /// End address (exclusive)
    pub end: VirtAddr,
    /// Total size in bytes
    pub size: usize,
}

impl Range {
    /// Create a new range from start to end
    pub fn new(start: VirtAddr, end: VirtAddr) -> Self {
        assert!(end > start, "End must be greater than start");
        Self {
            start,
            end,
            size: end.as_usize() - start.as_usize(),
        }
    }

    /// Check if an address is within this range
    pub fn contains(&self, addr: VirtAddr) -> bool {
        addr.as_usize() >= self.start.as_usize() && addr.as_usize() < self.end.as_usize()
    }

    /// Align start up and end down to page boundaries
    pub fn page_range(&self) -> PageRange {
        PageRange::new(self.start, self.end)
    }
}

/// A range of pages, used for iterating over memory regions
pub struct PageRange {
    start: VirtAddr,
    end: VirtAddr,
    current: VirtAddr,
}

impl PageRange {
    pub fn new(start: VirtAddr, end: VirtAddr) -> Self {
        Self {
            start,
            end,
            current: start,
        }
    }

    /// Get the next page in the range
    pub fn next_page(&mut self) -> Option<Page> {
        let page_start = self.current.as_usize();
        let page_end = page_start + PageSize::SIZE;
        
        if page_start >= self.end.as_usize() {
            return None;
        }
        
        let pfn = page_start / PageSize::SIZE;
        let page = VirtAddr::new(page_start as usize);
        self.current = VirtAddr::new(page_end);
        
        Some(Page {
            start: page,
            pfn,
            present: false,
            writable: false,
            user: false,
        })
    }

    /// Check if there are more pages
    pub fn more(&self) -> bool {
        self.current.as_usize() < self.end.as_usize()
    }
}

/// Page size constants
pub mod page_size {
    /// 4 KiB page size (standard x86_64)
    pub const SIZE: usize = 4096;
}

/// VirtAddr - A virtual address
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct VirtAddr(pub usize);

impl VirtAddr {
    pub fn new(addr: usize) -> Self {
        assert!(addr % 4096 == 0, "VirtAddr must be page-aligned");
        Self(addr)
    }

    pub fn as_usize(&self) -> usize {
        self.0
    }

    /// Align up to the next page boundary
    pub fn align_up(addr: usize) -> usize {
        (addr + (PageSize::SIZE - 1)) & !(PageSize::SIZE - 1)
    }

    /// Align down to the previous page boundary
    pub fn align_down(addr: usize) -> usize {
        addr & !(PageSize::SIZE - 1)
    }
}

/// PhysAddr - A physical address
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct PhysAddr(pub usize);

impl PhysAddr {
    pub fn new(addr: usize) -> Self {
        Self(addr)
    }

    pub fn as_usize(&self) -> usize {
        self.0
    }

    /// Align up to the next page boundary
    pub fn align_up(addr: usize) -> usize {
        (addr + (crate::memory::page_size::SIZE - 1)) & !(crate::memory::page_size::SIZE - 1)
    }

    /// Align down to the previous page boundary
    pub fn align_down(addr: usize) -> usize {
        addr & !(crate::memory::page_size::SIZE - 1)
    }
}

/// Map a virtual page to a physical page
/// This is a fundamental operation for the kernel's virtual memory system.
pub fn map_page(
    page_table: &mut PageTable,
    virt: VirtAddr,
    phys: PhysAddr,
    writable: bool,
    user: bool,
) -> Result<(), MapError> {
    let pfn = phys.as_usize() / PageSize::SIZE;
    let vaddr = virt.as_usize();
    
    // Calculate the page table levels
    // x86-64 with 4-level paging:
    // Level 4: bits 47-39
    // Level 3: bits 38-30
    // Level 2: bits 29-21
    // Level 1: bits 20-12
    // Offset: bits 11-0
    
    let level4 = (vaddr >> 39) & 0x1FF;
    let level3 = (vaddr >> 30) & 0x1FF;
    let level2 = (vaddr >> 21) & 0x1FF;
    let level1 = (vaddr >> 12) & 0x1FF;
    
    // Walk or create page table entries
    // This is a simplified walk; a full implementation would create entries as needed
    
    let entry = PageTableEntry {
        present: true,
        writable,
        user,
        // Physical frame number
        frame: pfn,
        // No execute bit (NX) - prevent execution from user space
        no_execute: !user,
    };
    
    // Insert into the appropriate page table level
    // ... (full implementation needed)
    
    Ok(())
}

/// Page table entry flags and structure
#[derive(Clone, Copy, Debug)]
pub struct PageTableEntry {
    /// Present flag - must be 1 for the page to be accessible
    present: bool,
    /// Write-through flag
    write_through: bool,
    /// Cache disable flag
    cache_disable: bool,
    /// Accessed flag
    accessed: bool,
    /// Dirty flag
    dirty: bool,
    /// Page size flag (1 = 2 MiB, 0 = 4 KiB)
    page_size: bool,
    /// Global flag
    global: bool,
    /// Available for software use
    available: u3,
    /// Write flag - if PS=0, indicates writability
    writable: bool,
    /// User/Supervisor flag
    user: bool,
    /// Execute Never (no-execute)
    no_execute: bool,
    /// Physical frame number (bits 52-0 when PS=0, bits 51-12 when PS=1)
    frame: u64,
}

impl PageTableEntry {
    /// Create a new 4 KiB page table entry
    pub fn new_4k(present: bool, writable: bool, user: bool, frame: u64, no_execute: bool) -> Self {
        Self {
            present,
            writable,
            user,
            available: 0,
            page_size: false,
            global: false,
            write_through: false,
            cache_disable: false,
            no_execute,
            frame,
        }
    }
    
    /// Create a new 2 MiB page table entry (large page)
    pub fn new_2m(present: bool, writable: bool, user: bool, frame: u64, no_execute: bool) -> Self {
        Self {
            present,
            writable,
            user,
            available: 0,
            page_size: true,
            global: false,
            write_through: false,
            cache_disable: false,
            no_execute,
            frame,
        }
    }
    
    /// Check if the entry is present
    pub fn is_present(&self) -> bool {
        self.present
    }
    
    /// Check if the entry is writable
    pub fn is_writable(&self) -> bool {
        self.writable
    }
    
    /// Check if the entry is user-accessible
    pub fn is_user(&self) -> bool {
        self.user
    }
    
    /// Check if execution is disabled (no-execute)
    pub fn is_no_execute(&self) -> bool {
        self.no_execute
    }
    
    /// Get the physical frame number
    pub fn frame_number(&self) -> u64 {
        self.frame
    }
}

/// Errors that can occur during page table operations
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapError {
    /// The virtual address is not page-aligned
    NotAligned,
    /// The physical address is not page-aligned
    PhysNotAligned,
    /// The page table entry already exists (mapped)
    AlreadyMapped,
    /// The frame number is invalid
    InvalidFrame,
    /// Insufficient levels of page table walking
    WalkFailed,
}

/// Physical memory bitmap allocator (stub)
/// 
/// The kernel manages physical memory using a simple bitmap.
/// Each bit represents one page frame (4 KiB).
/// 
/// Layout:
/// - Bitmap starts at physical address 0 (set up by bootloader)
/// - Each bit corresponds to one page frame
/// - Set bit = allocated, clear bit = free
/// 
/// This is a stub; the actual implementation will be initialized
/// from the multiboot2 or EFI memory map.
pub struct BitmapAllocator {
    /// Start physical address of the bitmap
    bitmap_start: PhysAddr,
    /// Number of bits in the bitmap (covers total memory)
    bitmap_bits: usize,
    /// Current position in the bitmap for allocation
    current_bit: usize,
}

impl BitmapAllocator {
    /// Create a new bitmap allocator
    /// 
    /// # Safety
    /// The caller must ensure the bitmap memory is valid and accessible.
    pub unsafe fn new(bitmap_start: PhysAddr, total_memory_bytes: usize) -> Self {
        let bitmap_size = (total_memory_bytes + 4095) / 4096; // one bit per page
        let bitmap_bits = bitmap_size;
        
        BitmapAllocator {
            bitmap_start,
            bitmap_bits,
            current_bit: 0,
        }
    }
    
    /// Allocate a page frame
    /// 
    /// # Returns
    /// Physical frame number, or None if no frames available
    pub fn allocate(&mut self) -> Option<PhysAddr> {
        let bit_index = self.find_next_free();
        
        if bit_index >= self.bitmap_bits {
            return None; // No free frames
        }
        
        // Set the bit to allocated
        let byte_index = bit_index / 8;
        let bit_offset = bit_index % 8;
        
        // In a real implementation, we'd modify the actual bitmap memory
        // For now, just advance the cursor
        self.current_bit = bit_index + 1;
        
        let pfn = bit_index as u64;
        Some(PhysAddr::new(pfn * PageSize::SIZE))
    }
    
    /// Free a page frame
    pub fn deallocate(&mut self, phys: PhysAddr) {
        let pfn = phys.as_usize() / PageSize::SIZE;
        let bit_index = pfn as usize;
        
        if bit_index < self.bitmap_bits {
            // Clear the bit - in real implementation, modify bitmap memory
            self.current_bit = 0; // Reset cursor for simplicity
        }
    }
    
    /// Find the next free bit in the bitmap
    fn find_next_free(&self) -> usize {
        // Simple linear scan - real implementation would use bit operations
        let mut scan = self.current_bit;
        while scan < self.bitmap_bits {
            // In real implementation, check actual bitmap bit
            scan += 1;
            // Assume free for now (will be fixed with actual bitmap)
            return scan;
        }
        scan // Return past-end if none found
    }
}

/// Virtual memory manager (stub)
/// 
/// Manages the kernel's virtual address space, including:
/// - Identity mapping of the first few MB
/// - Kernel code/data/stack mapping
/// - User space layout (future)
/// - Page table management
pub struct Vm {
    /// The page map level 4 (PML4) table pointer
    pml4: usize,
    /// Range of kernel virtual addresses
    kernel_range: Range,
}

impl Vm {
    /// Create a new virtual memory manager
    /// 
    /// # Safety
    /// The caller must ensure the page tables are properly set up.
    pub unsafe fn new(pml4: usize) -> Self {
        let kernel_start = VirtAddr::new(0xFFFF_8000_0000_0000);
        let kernel_end = VirtAddr::new(0xFFFF_8000_0100_0000); // 16 MB kernel space
        
        Vm {
            pml4,
            kernel_range: Range::new(kernel_start, kernel_end),
        }
    }
    
    /// Map a virtual address to a physical address
    pub fn map(&mut self, virt: VirtAddr, phys: PhysAddr, writable: bool, user: bool) -> Result<(), MapError> {
        // Use the page table library to map
        crate::kernel::core::map_page(&mut /* page table */, virt, phys, writable, user)
    }
    
    /// Map a range of virtual pages
    pub fn map_range(&mut self, virt_range: &Range, phys_base: PhysAddr, pages: usize, writable: bool, user: bool) -> Result<(), MapError> {
        let mut phys = phys_base;
        for _ in 0..pages {
            let _ = self.map(virt_range.start, phys, writable, user)?;
            phys = PhysAddr::new(phys.as_usize() + PageSize::SIZE);
        }
        Ok(())
    }
    
    /// Get the kernel virtual range
    pub fn kernel_range(&self) -> &Range {
        &self.kernel_range
    }
}

/// Activate the given page table
/// 
/// Loads the cr3 register with the given physical address, activating the page tables.
/// 
/// # Safety
/// This function must only be called when the page tables are fully set up and
/// the memory layout is correct. Calling it incorrectly can cause undefined behavior.
pub fn activate(page_table_phys: PhysAddr) {
    // Write to CR3 register
    // unsafe { crate::arch::write_cr3(page_table_phys.as_usize()); }
    // For now, this is a stub
    log::info!("Activating page tables at physical address {:016x}", page_table_phys.as_usize());
}

/// Deactivate page tables (identity map only)
/// 
/// Restores a minimal identity mapping so the kernel can still access memory
/// during early boot before full paging is set up.
pub fn identity_map() {
    // Identity map the first 1 GiB of memory
    // This allows the kernel to use physical addresses as virtual addresses
    // during early initialization
    log::info!("Setting up identity mapping for early kernel operation");
}

/// Common page table operations shared between kernel and userspace
pub mod common {
    use crate::{VirtAddr, PhysAddr, PageSize, MapError, PageTableEntry};
    
    /// Align a value up to a page boundary
    pub fn align_up(addr: usize) -> usize {
        (addr + (PageSize::SIZE - 1)) & !(PageSize::SIZE - 1)
    }
    
    /// Align a value down to a page boundary
    pub fn align_down(addr: usize) -> usize {
        addr & !(PageSize::SIZE - 1)
    }
    
    /// Convert a virtual address to a physical address (via page table walk)
    /// 
    /// # Safety
    /// The page tables must be valid and the address must be mapped.
    pub fn virt_to_phys(virt: VirtAddr, pml4: usize) -> Option<PhysAddr> {
        // 4-level page table walk on x86-64
        let v = virt.as_usize();
        
        // Level 4 (PML4) index: bits 47-39
        let level4 = (v >> 39) & 0x1FF;
        // Level 3 (PDP) index: bits 38-30
        let level3 = (v >> 30) & 0x1FF;
        // Level 2 (PD) index: bits 29-21
        let level2 = (v >> 21) & 0x1FF;
        // Level 1 (PT) index: bits 20-12
        let level1 = (v >> 12) & 0x1FF;
        // Page offset: bits 11-0
        let offset = v & 0xFFF;
        
        // Read PML4 entry
        let pml4_entry = Self::read_pml4(level4, pml4);
        
        if !pml4_entry.is_present() {
            return None;
        }
        
        // Read PDP entry
        let pdp_entry = Self::read_pdp(pml4_entry.frame(), level3);
        
        if !pdp_entry.is_present() {
            return None;
        }
        
        // Read PD entry
        let pd_entry = Self::read_pde(pdp_entry.frame(), level2);
        
        if !pd_entry.is_present() {
            return None;
        }
        
        // Read Page Table entry
        let pt_entry = Self::read_pte(pd_entry.frame(), level1);
        
        if !pt_entry.is_present() {
            return None;
        }
        
        let phys_frame = pt_entry.frame_number();
        let physical = (phys_frame << 12) | offset;
        
        Some(PhysAddr::new(physical))
    }
    
    /// Read a PML4 entry at the given index
    fn read_pml4(index: usize, pml4: usize) -> PageTableEntry {
        // Read from physical address (pml4 + index * 8)
        let addr = pml4 + (index * 8);
        // In a real system, we'd read from the cr3-derived physical address
        // For now, return a stub entry
        PageTableEntry::new_4k(false, false, false, 0, true)
    }
    
    /// Read a PDP entry at the given index
    fn read_pdp(frame: u64, index: usize) -> PageTableEntry {
        let addr = (frame << 12) + (index * 8);
        PageTableEntry::new_4k(false, false, false, 0, true)
    }
    
    /// Read a PD entry at the given index
    fn read_pde(frame: u64, index: usize) -> PageTableEntry {
        let addr = (frame << 12) + (index * 8);
        PageTableEntry::new_4k(false, false, false, 0, true)
    }
    
    /// Read a Page Table entry at the given index
    fn read_pte(frame: u64, index: usize) -> PageTableEntry {
        let addr = (frame << 12) + (index * 8);
        PageTableEntry::new_4k(false, false, false, 0, true)
    }
    
    /// Set a PML4 entry
    fn set_pml4(entry: &mut PageTableEntry, index: usize, pml4: usize) {
        let addr = pml4 + (index * 8);
        // Write to memory-mapped page table
    }
    
    /// Set a PDP entry
    fn set_pdp(entry: &mut PageTableEntry, index: usize, addr: usize) {
        // Write to memory-mapped page table
    }
    
    /// Set a PD entry
    fn set_pde(entry: &mut PageTableEntry, index: usize, addr: usize) {
        // Write to memory-mapped page table
    }
    
    /// Set a Page Table entry
    fn set_pte(entry: &mut PageTableEntry, index: usize, addr: usize) {
        // Write to memory-mapped page table
    }
}
