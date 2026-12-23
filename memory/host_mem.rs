/// Host-backed physical memory for page table testing.
///
/// Provides a mock physical memory region that page table operations can
/// read from and write to without requiring a real kernel memory setup.
///
/// This is used by host tests to verify mapping, unmapping, and translation
/// algorithms without running on actual hardware.
pub struct HostPhysicalMemory {
    /// Memory buffer backing the physical page tables.
    /// Each byte maps to one byte of physical address space.
    memory: Vec<u8>,
    /// Total size in bytes.
    size: usize,
}

impl HostPhysicalMemory {
    /// Create a new HostPhysicalMemory with the given size.
    ///
    /// # Arguments
    /// * `size` - Total size of the memory region in bytes must be page-aligned.
    pub fn new(size: usize) -> Result<Self, ()> {
        if size % (4096) != 0 {
            return Err(());
        }
        Ok(HostPhysicalMemory {
            memory: vec![0u8; size],
            size,
        })
    }

    /// Read 8 bytes from physical address as u64.
    ///
    /// # Safety
    /// The address must be within the allocated memory region and 8-byte aligned.
    pub fn read_u64(&self, addr: usize) -> usize {
        assert!(addr + 7 < self.size, "Address out of bounds: 0x{:x}", addr);
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.memory[addr..addr + 8]);
        u64::from_le_bytes(bytes) as usize
    }

    /// Write 8 bytes to physical address from u64.
    ///
    /// # Safety
    /// The address must be within the allocated memory region and 8-byte aligned.
    pub fn write_u64(&mut self, addr: usize, value: usize) {
        assert!(addr + 7 < self.size, "Address out of bounds: 0x{:x}", addr);
        let bytes = (value as u64).to_le_bytes();
        self.memory[addr..addr + 8].copy_from_slice(&bytes);
    }

    /// Read a page table entry (PTE) from physical address.
    ///
    /// # Arguments
    /// * `phys_addr` - Physical address of the PTE (must be 8-byte aligned).
    /// * `idx` - Index within the page table (included for API compatibility;
    ///           not used in this backend).
    pub fn read_pte_from_phys(&self, phys_addr: usize, _idx: usize) -> usize {
        self.read_u64(phys_addr)
    }

    /// Write a page table entry (PTE) to physical address.
    ///
    /// # Arguments
    /// * `phys_addr` - Physical address of the PTE (must be 8-byte aligned).
    /// * `value` - 64-bit PTE value to write.
    /// * `idx` - Index within the page table (included for API compatibility;
    ///           not used in this backend).
    pub fn write_pte_to_phys(&mut self, phys_addr: usize, value: usize, _idx: usize) {
        self.write_u64(phys_addr, value);
    }

    /// Get the size of the memory region in bytes.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Check if an address is within the allocated region.
    pub fn contains(&self, addr: usize) -> bool {
        addr < self.size
    }

    /// Get a slice of the memory for inspection.
    pub fn as_slice(&self) -> &[u8] {
        &self.memory
    }
}

// Page table level indices and shifts for x86_64.
pub mod page_table_layout {
    /// PML4 table index shift (39 bits shift to get 9-bit index).
    pub const PML4_SHIFT: usize = 39;
    /// PDPT table index shift (30 bits shift to get 9-bit index).
    pub const PDPT_SHIFT: usize = 30;
    /// PD table index shift (21 bits shift to get 9-bit index).
    pub const PD_SHIFT: usize = 21;
    /// PT table index shift (12 bits shift to get 9-bit index, also page offset).
    pub const PT_SHIFT: usize = 12;

    /// Page table index masks (9 bits = 0x1FF).
    pub const PML4_IDX_MASK: usize = 0x1FF;
    pub const PDPT_IDX_MASK: usize = 0x1FF;
    pub const PD_IDX_MASK: usize = 0x1FF;
    pub const PT_IDX_MASK: usize = 0x1FF;

    /// Page size and mask.
    pub const PAGE_SIZE: usize = 4096;
    pub const PAGE_MASK: usize = (1usize << 12) - 1;
}

/// Calculate the PML4 table physical address given a CR3 value.
///
/// On x86_64, CR3 contains the physical address of the PML4 table directly.
/// The value is already physical (not virtual), so we just mask to ensure
/// it's within valid physical address bounds.
pub fn cr3_to_pml4_phys(cr3: usize) -> usize {
    // CR3 on x86_64 is already a physical address (page-aligned).
    // Mask to 40-bit physical address maximum (1 TiB of physical address space).
    cr3 & 0x000FFFFFFFFFFFFF
}

/// Calculate the physical address from a page-frame-number (PFN) and shift.
///
/// The PFN is shifted left by the page shift amount (12 for 4 KiB pages)
/// to get the physical page address.
pub fn pfn_to_phys(pfn: usize, shift: usize = 12) -> usize {
    pfn << shift
}

/// Calculate the page frame number (PFN) from a physical address.
///
/// Extracts the upper bits of the physical address (above the page offset).
pub fn phys_to_pfn(addr: usize, shift: usize = 12) -> usize {
    addr >> shift
}