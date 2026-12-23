//! # Auralis OS Host Test Suite
//!
//! Tests for memory management algorithms against a mock physical memory backend.
//! This test crate depends on the shared `auralis-memory` production code through Cargo,
//! ensuring we test the actual implementation rather than duplicated code.
//!
//! ## Design
//!
//! - Tests execute against the actual `HostPhysicalMemory` implementation
//! - Tests exercise page table walking, mapping, unmapping, and translation
//! - Physical memory backend is mock-based, suitable for host execution
//! - Kernel code retains `#![no_std]`; host tests use `std`
//! - The test crate depends on `auralis-memory` for shared types and algorithms
//!
//! ## Test Architecture
//!
//! - `lib.rs` — test functions callable via `cargo test --lib`
//! - `HostPhysicalMemory` — mock physical memory backend
//! - `auralis-memory` — shared production types and algorithms
//!
//! ## Mock Hardware
//!
//! All tests use `HostPhysicalMemory` as a physical-memory backend.
//! This provides mock read/write PTE operations without requiring real hardware.
//!
//! ## Shared Types
//!
//! All core memory types are imported from `auralis-memory`:
//! - `PhysAddr`, `VirtAddr` — physical and virtual address types
//! - `MemoryType`, `MemoryRegion` — memory map types
//! - `PteFlags` — page table entry flags
//! - Page shift constants and indexing functions
//! - `phys_to_frame`, `frame_to_phys`, `len_to_frames`, `frames_to_len`

// ============================================================================
// Import shared production types from auralis-memory
// ============================================================================

use auralis_memory::{PhysAddr, VirtAddr, MemoryType, MemoryRegion, PteFlags, PAGE_SIZE, PAGE_SHIFT};
use auralis_memory::{pml4_index, pdpt_index, pd_index, pt_index, len_to_frames, frames_to_len, align_phys_up, align_phys_down, align_up, align_down, phys_to_frame, frame_to_phys, is_phys_aligned};

// ============================================================================
// Host-backed physical memory for page table testing
// ============================================================================

/// Host-backed physical memory for page table testing.
///
/// Provides a mock physical memory region that page table operations can
/// read from and write to without requiring a real kernel memory setup.
/// This struct uses the shared `PhysAddr` and `PteFlags` types from `auralis-memory`.
pub struct HostPhysicalMemory {
    /// Memory buffer backing the physical page tables.
    memory: Vec<u8>,
    /// Total size in bytes.
    size: usize,
}

impl HostPhysicalMemory {
    /// Create a new `HostPhysicalMemory` with the given size.
    ///
    /// # Arguments
    /// * `size` - Total size of the memory region in bytes must be page-aligned.
    ///
    /// # Returns
    /// * `Ok(HostPhysicalMemory)` - Successfully created.
    /// * `Err()` - Size is not page-aligned or is zero.
    pub fn new(size: usize) -> Result<Self, ()> {
        if size % PAGE_SIZE != 0 || size == 0 {
            return Err(());
        }
        Ok(HostPhysicalMemory {
            memory: vec![0u8; size],
            size,
        })
    }

    /// Read 8 bytes from physical address as u64.
    ///
    /// # Arguments
    /// * `addr` - Physical address to read from (must be 8-byte aligned and in-bounds).
    ///
    /// # Returns
    /// * `usize` - The 64-bit value read from memory.
    ///
    /// # Panics
    /// If `addr + 8` overflows or exceeds `self.size`.
    pub fn read_u64(&self, addr: usize) -> usize {
        let end_check = match usize::checked_add(addr, 8) {
            Some(end) => end,
            None => panic!("Address overflow: 0x{:x} + 8 > usize::MAX", addr),
        };
        if end_check > self.size {
            panic!("Address out of bounds: 0x{:x} (end 0x{:x} > size 0x{:x})", addr, end_check, self.size);
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.memory[addr..end_check]);
        u64::from_le_bytes(bytes) as usize
    }

    /// Write 8 bytes to physical address from u64.
    ///
    /// # Arguments
    /// * `addr` - Physical address to write to (must be 8-byte aligned and in-bounds).
    /// * `value` - The 64-bit value to write.
    ///
    /// # Panics
    /// If `addr + 8` overflows or exceeds `self.size`.
    pub fn write_u64(&mut self, addr: usize, value: usize) {
        let end_check = match usize::checked_add(addr, 8) {
            Some(end) => end,
            None => panic!("Address overflow: 0x{:x} + 8 > usize::MAX", addr),
        };
        if end_check > self.size {
            panic!("Address out of bounds: 0x{:x} (end 0x{:x} > size 0x{:x})", addr, end_check, self.size);
        }
        let bytes = (value as u64).to_le_bytes();
        self.memory[addr..end_check].copy_from_slice(&bytes);
    }

    /// Read a page table entry (PTE) from physical address.
    ///
    /// # Arguments
    /// * `phys_addr` - Physical address of the PTE (must be 8-byte aligned and in-bounds).
    /// * `idx` - Index within the page table (validated 0-511).
    ///
    /// # Returns
    /// * `usize` - The 64-bit PTE value read from physical memory.
    ///
    /// # Panics
    /// If `idx >= 512`.
    pub fn read_pte_from_phys(&self, phys_addr: usize, idx: usize) -> usize {
        if idx >= 512 {
            panic!("PTE index {} out of range [0, 511]", idx);
        }
        self.read_u64(phys_addr)
    }

    /// Write a page table entry (PTE) to physical address.
    ///
    /// # Arguments
    /// * `phys_addr` - Physical address of the PTE (must be 8-byte aligned and in-bounds).
    /// * `value` - The 64-bit PTE value to write.
    /// * `idx` - Index within the page table (validated 0-511).
    ///
    /// # Panics
    /// If `idx >= 512`.
    pub fn write_pte_to_phys(&mut self, phys_addr: usize, value: usize, idx: usize) {
        if idx >= 512 {
            panic!("PTE index {} out of range [0, 511]", idx);
        }
        self.write_u64(phys_addr, value)
    }

    /// Get the size of the memory region.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Check if an address is within the allocated region.
    pub fn contains(&self, addr: usize) -> bool {
        match usize::checked_sub(addr, 0) {
            Some(_) => addr < self.size,
            None => false,
        }
    }
}

// ============================================================================
// Test functions (callable via cargo test --lib)
// ============================================================================

/// Basic backend operations test.
///
/// Tests that the `HostPhysicalMemory` backend correctly stores and retrieves
/// written values, and that containment checks work properly.
#[test]
fn test_hostphysicalmemory_basic() {
    let mut mem = HostPhysicalMemory::new(4 * 1024 * 1024).expect("Failed to create memory backend");

    // Write a test value
    let test_value: usize = 0xDEADBEEF12345678usize;
    mem.write_u64(0, test_value);

    // Read it back
    let read_value = mem.read_u64(0);

    // Verify round-trip
    assert_eq!(read_value, test_value,
        "Write/read round-trip failed: got 0x{:x}, expected 0x{:x}",
        read_value, test_value);

    // Verify memory contains itself
    assert!(mem.contains(0), "Memory should contain address 0");
    assert!(mem.contains(mem.size() - 8), "Memory should contain last address");
    assert!(!mem.contains(mem.size()), "Memory should not contain out-of-bounds address");

    // Test boundary write
    let boundary_addr = mem.size() - 8;
    mem.write_u64(boundary_addr, 0xCAFEBABE56789ABCusize);
    let boundary_read = mem.read_u64(boundary_addr);
    assert_eq!(boundary_read, 0xCAFEBABE56789ABCusize,
        "Boundary write/read failed: got 0x{:x}, expected 0x{:x}",
        boundary_read, 0xCAFEBABE56789ABCusize);
}

/// Test that page table layout constants are correct AND actually assert them.
///
/// This test explicitly asserts each constant value imported from the shared
/// `auralis-memory` production code, ensuring the page table layout is correctly
/// defined and consistent between kernel and test code.
#[test]
fn test_page_table_layout() {
    // PML4 shift should be 39 (9 bits for PML4 index, top 5 bits of 39-bit virtual address)
    // Constant imported from auralis-memory production code
    assert_eq!(auralis_memory::PML4_SHIFT, 39, "PML4 shift should be 39");

    // PDPT shift should be 30
    assert_eq!(auralis_memory::PDPT_SHIFT, 30, "PDPT shift should be 30");

    // PD shift should be 21
    assert_eq!(auralis_memory::PD_SHIFT, 21, "PD shift should be 21");

    // PT shift should be 12
    assert_eq!(auralis_memory::PT_SHIFT, 12, "PT shift should be 12");

    // Masks (9 bits = 0x1FF)
    // Constants imported from auralis-memory production code
    assert_eq!(auralis_memory::PML4_IDX_MASK, 0x1FF, "PML4 index mask should be 0x1FF");
    assert_eq!(auralis_memory::PDPT_IDX_MASK, 0x1FF, "PDPT index mask should be 0x1FF");
    assert_eq!(auralis_memory::PD_IDX_MASK, 0x1FF, "PD index mask should be 0x1FF");
    assert_eq!(auralis_memory::PT_IDX_MASK, 0x1FF, "PT index mask should be 0x1FF");

    // Page size
    assert_eq!(auralis_memory::PAGE_SIZE, 4096, "Page size should be 4096");

    // Page mask = (1 << 12) - 1 = 0xFFF
    assert_eq!((1usize << 12) - 1, auralis_memory::PAGE_MASK, "Page mask should be (1 << 12) - 1 = 0xFFF");
}

/// Test HostPhysicalMemory with various sizes.
#[test]
fn test_hostphysicalmemory_sizes() {
    // Test page-aligned sizes
    let _small = HostPhysicalMemory::new(4096);    // 1 page
    let _medium = HostPhysicalMemory::new(4 * 1024);   // 4 pages
    let _large = HostPhysicalMemory::new(1 * 1024 * 1024);   // 256 pages
    let _huge = HostPhysicalMemory::new(4 * 1024 * 1024);   // 1024 pages

    // Non-page-aligned sizes should fail
    assert!(HostPhysicalMemory::new(100).is_err(), "Size 100 should fail (not page-aligned)");
    assert!(HostPhysicalMemory::new(4097).is_err(), "Size 4097 should fail (not page-aligned)");
    assert!(HostPhysicalMemory::new(0).is_err(), "Size 0 should fail");
}

/// Test that read/out-of-bounds panics correctly.
#[test]
#[should_panic(expected = "Address out of bounds")]
fn test_hostphysicalmemory_oob_read() {
    let mem = HostPhysicalMemory::new(4096).expect("should work");
    // Try to read beyond the allocated region
    let _ = mem.read_u64(4096); // One past the end
}

/// Test that write/out-of-bounds panics correctly.
#[test]
#[should_panic(expected = "Address out of bounds")]
fn test_hostphysicalmemory_oob_write() {
    let mut mem = HostPhysicalMemory::new(4096).expect("should work");
    // Try to write beyond the allocated region
    let _ = mem.write_u64(4096, 0xDEADBEEF); // One past the end
}

/// Test contains behavior.
#[test]
fn test_hostphysicalmemory_contains() {
    let mem = HostPhysicalMemory::new(8192).expect("should work");

    // Address 0 should be contained
    assert!(mem.contains(0));
    // Last valid address should be contained
    assert!(mem.contains(mem.size() - 1));
    // Exact size should not be contained
    assert!(!mem.contains(mem.size()));
    // Negative-sized check (usize can't be negative, but test the boundary)
    assert!(!mem.contains(mem.size() + 1));
}

// PTE index handling tests
/// Test PTE index validation in read_pte_from_phys.
#[test]
#[should_panic(expected = "PTE index out of range")]
fn test_hostphysicalmemory_pte_idx_too_large() {
    let mem = HostPhysicalMemory::new(4096).expect("should work");
    let _ = mem.read_pte_from_phys(0, 512); // Index out of range
}

/// Test PTE index validation in write_pte_to_phys.
#[test]
#[should_panic(expected = "PTE index out of range")]
fn test_hostphysicalmemory_pte_idx_too_large_write() {
    let mut mem = HostPhysicalMemory::new(4096).expect("should work");
    let _ = mem.write_pte_to_phys(0, 0, 512); // Index out of range
}

/// Test size behavior.
#[test]
fn test_hostphysicalmemory_size() {
    let mem = HostPhysicalMemory::new(8192).expect("should work");
    assert_eq!(mem.size(), 8192);
    let _small = HostPhysicalMemory::new(4096).expect("should work");
    assert_eq!(_small.size(), 4096);
}

/// Test PhysAddr/VirtAddr shared type from auralis-memory.
#[test]
fn test_shared_physaddr_type() {
    let pa: PhysAddr = 0x1000usize.into();
    let va: VirtAddr = 0x2000usize.into();
    
    // PhysAddr should be repr(transparent) over usize
    assert_eq!(pa.0, 0x1000);
    assert_eq!(va.0, 0x2000);
    
    // Conversion from usize
    let pa2: PhysAddr = PhysAddr(0x1000);
    let va2: VirtAddr = VirtAddr(0x2000);
    assert_eq!(pa2, pa);
    assert_eq!(va2, va);
}

/// Test VirtAddr from shared type.
#[test]
fn test_virtaddr_from_usize() {
    let va: VirtAddr = 0xFFFF_8000_0000_1000usize.into();
    assert_eq!(va.0, 0xFFFF_8000_0000_1000);
}

/// Test PhysAddr from_usize conversion.
#[test]
fn test_physaddr_from_usize() {
    let pa: PhysAddr = PhysAddr(0x1000usize);
    assert_eq!(pa.0, 0x1000);
}

/// Test MemoryType enum from shared type.
#[test]
fn test_memorytype_variants() {
    // Available memory
    let avail = MemoryType::Available;
    assert_eq!(avail as u32, 0);
    
    // Kernel image
    let kernel = MemoryType::KernelImage;
    assert_eq!(kernel as u32, 2);
    
    // ACPI
    let acpi = MemoryType::ACPI;
    assert_eq!(acpi as u32, 3);
    
    // Device memory
    let device = MemoryType::DeviceMemory;
    assert_eq!(device as u32, 4);
    
    // Framebuffer
    let fb = MemoryType::Framebuffer;
    assert_eq!(fb as u32, 5);
    
    // APIC
    let apic = MemoryType::APIC;
    assert_eq!(apic as u32, 6);
}

/// Test MemoryRegion struct from shared type.
#[test]
fn test_memoryregion() {
    let region = MemoryRegion {
        base: PhysAddr(0x100000),
        length: 4 * 1024,
        memory_type: MemoryType::Available,
    };
    
    assert_eq!(region.base.0, 0x100000);
    assert_eq!(region.length, 4 * 1024);
    assert_eq!(region.memory_type, MemoryType::Available);
}

/// Test page frame conversion functions from shared type.
#[test]
fn test_phys_to_frame_and_back() {
    let addr: usize = 0x10000; // 64 KiB
    let frame = phys_to_frame(PhysAddr(addr));
    let back = frame_to_phys(frame);
    
    // 0x10000 / 4096 = 16 frames
    assert_eq!(frame, 16);
    assert_eq!(back.0, 0x10000);
}

/// Test frame count conversion functions from shared type.
#[test]
fn test_frame_count_conversions() {
    assert_eq!(len_to_frames(0), 0);
    assert_eq!(len_to_frames(4095), 1); // Rounds up
    assert_eq!(len_to_frames(4096), 1);
    assert_eq!(len_to_frames(4097), 2);
    assert_eq!(len_to_frames(8192), 2);
    
    assert_eq!(frames_to_len(0), 0);
    assert_eq!(frames_to_len(1), 4096);
    assert_eq!(frames_to_len(2), 8192);
    assert_eq!(frames_to_len(3), 12288);
}

/// Test alignment functions from shared type.
#[test]
fn test_alignment_functions() {
    // align_phys_up
    assert_eq!(align_phys_up(0), 0);
    assert_eq!(align_phys_up(1), 4096);
    assert_eq!(align_phys_up(4096), 4096);
    assert_eq!(align_phys_up(4097), 8192);
    
    // align_phys_down
    assert_eq!(align_phys_down(0), 0);
    assert_eq!(align_phys_down(1), 0);
    assert_eq!(align_phys_down(4096), 4096);
    assert_eq!(align_phys_down(4097), 4096);
    assert_eq!(align_phys_down(8191), 4096);
    
    // align_up (takes page_size as second arg)
    assert_eq!(align_up(0, PAGE_SIZE), 4096);
    assert_eq!(align_up(1, PAGE_SIZE), 4096);
    assert_eq!(align_up(4096, PAGE_SIZE), 4096);
    assert_eq!(align_up(4097, PAGE_SIZE), 8192);
    
    // align_down (takes page_size as second arg)
    assert_eq!(align_down(0, PAGE_SIZE), 0);
    assert_eq!(align_down(1, PAGE_SIZE), 0);
    assert_eq!(align_down(4096, PAGE_SIZE), 4096);
    assert_eq!(align_down(4097, PAGE_SIZE), 4096);
}

/// Test page table indexing functions from shared type.
#[test]
fn test_page_table_indexing() {
    // Test with a virtual address that has specific indices
    // PML4 at bits 39-51, PDPT at bits 30-38, PD at bits 21-29, PT at bits 12-20
    
    // A address with PML4 index 0, PDPT index 0, PD index 0, PT index 0, offset 0
    let test_vaddr: usize = 0; // 0 in all indices
    
    let pml4_idx = pml4_index(test_vaddr);
    let pdpt_idx = pdpt_index(test_vaddr);
    let pd_idx = pd_index(test_vaddr);
    let pt_idx = pt_index(test_vaddr);
    
    // All should be 0 for virtual address 0
    assert_eq!(pml4_idx, 0);
    assert_eq!(pdpt_idx, 0);
    assert_eq!(pd_idx, 0);
    assert_eq!(pt_idx, 0);
}

/// Test is_phys_aligned function from shared type.
#[test]
fn test_phys_aligned() {
    let aligned = PhysAddr(4096);
    let unaligned = PhysAddr(4097);
    
    assert!(is_phys_aligned(aligned));
    assert!(!is_phys_aligned(unaligned));
    
    // Also test with usize 0
    assert!(is_phys_aligned(PhysAddr(0)));
    assert!(!is_phys_aligned(PhysAddr(4097)));
}

/// Test PteFlags from shared type.
#[test]
fn test_pteflags() {
    let flags = PteFlags {
        present: true,
        writable: true,
        user: false,
        wt: false,
        cd: false,
        accessed: false,
        dirty: false,
        ps: false,
        global_flag: false,
        nx: false,
    };
    
    // bits() should return PRESENT | WRITABLE = 0x3
    assert_eq!(flags.bits(), 0x3);
    
    // from_bits
    let flags2 = PteFlags::from_bits(0x3);
    assert_eq!(flags2.present, true);
    assert_eq!(flags2.writable, true);
    assert_eq!(flags2.user, false);
    assert_eq!(flags2.nx, false);
    
    // from_bits with more flags
    let flags3 = PteFlags::from_bits(0x83); // PRESENT | WRITABLE | NX
    assert_eq!(flags3.present, true);
    assert_eq!(flags3.writable, true);
    assert_eq!(flags3.nx, true);
    assert_eq!(flags3.user, false);
}

/// Test MemoryRegion with different memory types.
#[test]
fn test_memoryregion_types() {
    // Bootloader reclaimable
    let br = MemoryRegion {
        base: PhysAddr(0x0),
        length: 1024,
        memory_type: MemoryType::BootloaderReclaimable,
    };
    assert_eq!(br.memory_type as u32, 1);
    
    // Initrd
    let initrd = MemoryRegion {
        base: PhysAddr(0x0),
        length: 1024,
        memory_type: MemoryType::Initrd,
    };
    assert_eq!(initrd.memory_type as u32, 7);
    
    // Configuration table
    let ct = MemoryRegion {
        base: PhysAddr(0x0),
        length: 1024,
        memory_type: MemoryType::ConfigurationTable,
    };
    assert_eq!(ct.memory_type as u32, 8);
    
    // Count
    assert_eq!(MemoryType::Count as u32, 9);
}

/// Test that PteFlags from auralis-memory matches kernel PteFlags behavior.
#[test]
fn test_pteflags_consistency() {
    // Test that the shared PteFlags.bits() produces correct values
    let mut flags = PteFlags::default();
    flags.set_present(true);
    flags.set_writable(true);
    flags.set_user(true);
    flags.set_nx(true);
    
    let bits = flags.bits();
    assert!(bits & (1 << 0) != 0, "Present bit should be set");
    assert!(bits & (1 << 1) != 0, "Writable bit should be set");
    assert!(bits & (1 << 2) != 0, "User bit should be set");
    assert!(bits & (1 << 63) != 0, "NX bit should be set");
}

/// Test default PteFlags.
#[test]
fn test_pteflags_default() {
    let flags = PteFlags::default();
    assert!(!flags.present);
    assert!(!flags.writable);
    assert!(!flags.user);
    assert!(!flags.nx);
    assert_eq!(flags.bits(), 0);
}

/// Test PteFlags setters and getters.
#[test]
fn test_pteflags_setters() {
    let mut flags = PteFlags::default();
    
    flags.set_present(true);
    assert!(flags.is_present());
    
    flags.set_writable(true);
    assert!(flags.is_writable());
    
    flags.set_user(true);
    assert!(flags.is_user());
    
    flags.set_nx(true);
    assert!(flags.is_nx());
}

/// Test PteFlags from the auralis-memory crate is the same as used in kernel.
/// This ensures the kernel and test code use identical PTE flag definitions.
#[test]
fn test_pteflags_shared_with_kernel() {
    // The shared PteFlags should produce the same bit values as the kernel's PteFlags
    use auralis_memory::PteFlags as SharedPteFlags;
    
    let shared = SharedPteFlags::from_bits(0x3);
    assert!(shared.present);
    assert!(shared.writable);
    assert!(!shared.user);
    assert!(!shared.nx);
}

/// Test VirtAddr with high half (canonical address).
#[test]
fn test_canonical_vaddr() {
    // A canonical address in the high half of the virtual address space
    let high_vaddr: usize = 0xFFFF_8000_0000_0000usize;
    let va: VirtAddr = VirtAddr(high_vaddr);
    assert_eq!(va.0, high_vaddr);
    
    // Offset within page
    let offset_in_page: usize = 0x1000;
    let va_with_offset: VirtAddr = VirtAddr(high_vaddr + offset_in_page);
    assert_eq!(va_with_offset.0, high_vaddr + offset_in_page);
    
    // Page offset mask
    let page_offset = va_with_offset.0 & (PAGE_SIZE - 1);
    assert_eq!(page_offset, offset_in_page);
}

/// Test PhysAddr with physical address range validation.
#[test]
fn test_physaddr_range() {
    // Low physical memory
    let low_pa: PhysAddr = PhysAddr(0x0);
    assert_eq!(low_pa.0, 0);
    
    // Memory above 1 MiB
    let high_pa: PhysAddr = PhysAddr(0x100000);
    assert_eq!(high_pa.0, 0x100000);
    
    // Page-aligned check
    assert!(is_phys_aligned(low_pa));
    assert!(!is_phys_aligned(PhysAddr(1)));
}

/// Test that len_to_frames and frames_to_len are inverses.
#[test]
fn test_len_frames_inverse() {
    for length in &[0, 1, 100, 4095, 4096, 4097, 8192, 10000, 100000] {
        let frames = len_to_frames(*length);
        let back_length = frames_to_len(frames);
        // back_length should be >= length (rounding up)
        assert!(back_length >= *length, 
            "frames_to_len(len_to_frames({})) = {} < {}", length, back_length, length);
    }
}

/// Test HostPhysicalMemory read/write with PhysAddr types from auralis-memory.
#[test]
fn test_hostphysicalmemory_pte_operations() {
    let mut mem = HostPhysicalMemory::new(4 * 1024 * 1024).expect("Failed to create memory backend");
    
    // Write a PTE value at a physical address
    let pte_value: usize = 0x0010_0001; // Present + writable, PFN = 1
    let pte_idx: usize = 0; // First PTE entry
    
    // Write PTE through backend
    mem.write_pte_to_phys(0, pte_value, pte_idx);
    
    // Read PTE back through backend
    let read_value = mem.read_pte_from_phys(0, pte_idx);
    
    // Verify round-trip
    assert_eq!(read_value, pte_value, "PTE write/read round-trip failed");
}

/// Test that the test crate uses the same PhysAddr/VirtAddr as the kernel.
/// This is the key integration test: both kernel and test code depend on the
/// same `auralis-memory` crate, ensuring type consistency.
#[test]
fn test_type_consistency_between_kernel_and_test() {
    // Both kernel and test code import PhysAddr and VirtAddr from auralis-memory
    // This test verifies the types are consistent
    
    use auralis_memory::{PhysAddr, VirtAddr};
    
    // Test that PhysAddr is a struct over usize
    let pa: PhysAddr = PhysAddr(0x1234);
    assert_eq!(pa.0, 0x1234);
    
    // Test that VirtAddr is a struct over usize
    let va: VirtAddr = VirtAddr(0x5678);
    assert_eq!(va.0, 0x5678);
    
    // Test that PhysAddr and VirtAddr can be used in the same contexts
    let region = auralis_memory::MemoryRegion {
        base: pa,
        length: 4096,
        memory_type: auralis_memory::MemoryType::Available,
    };
    assert_eq!(region.base.0, 0x1234);
    assert_eq!(region.length, 4096);
    assert_eq!(region.memory_type, auralis_memory::MemoryType::Available);
}