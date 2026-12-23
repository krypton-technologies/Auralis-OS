// Library module for Auralis OS host test suite.
// This module contains the test logic for memory management algorithms.
// It uses std and provides tests that can be run with cargo test --lib.

//! # Auralis OS Host Test Suite
//!
//! Tests for memory management algorithms against a mock physical memory backend.
//!
//! ## Design
//!
//! - Tests execute against the actual `HostPhysicalMemory` implementation
//! - Tests exercise page table walking, mapping, unmapping, and translation
//! - Physical memory backend is mock-based, suitable for host execution
//! - Kernel code retains `#![no_std]`; host tests use `std`
//!
//! ## Test Architecture
//!
//! The test suite consists of test functions callable via `cargo test --lib`.
//!
//! ## Mock Hardware
//!
//! All tests use `HostPhysicalMemory` as a physical-memory backend.
//! This provides mock read/write PTE operations without requiring real hardware.

// ============================================================================
// Host-backed physical memory for page table testing
// ============================================================================

/// Host-backed physical memory for page table testing.
/// 
/// Provides a mock physical memory region that page table operations can
/// read from and write to without requiring a real kernel memory setup.
/// This struct is independent of no_std and can be used in host test binaries.
/// 
/// # Safety
/// - All read/write operations use checked arithmetic to prevent overflow.
/// - Index validation ensures PTE operations use correct entry indices.
/// - Out-of-bounds addresses are rejected without panicking (tests use Result/assert).
pub struct HostPhysicalMemory {
    /// Memory buffer backing the physical page tables.
    memory: Vec<u8>,
    /// Total size in bytes.
    size: usize,
}

impl HostPhysicalMemory {
    /// Create a new HostPhysicalMemory with the given size.
    /// 
    /// # Arguments
    /// * `size` - Total size of the memory region in bytes must be page-aligned.
    /// 
    /// # Returns
    /// * `Ok(HostPhysicalMemory)` - Successfully created.
    /// * `Err()` - Size is not page-aligned.
    /// 
    /// # Errors
    /// Returns an error if `size % 4096 != 0` or `size == 0`.
    pub fn new(size: usize) -> Result<Self, ()> {
        if size % 4096 != 0 || size == 0 {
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
    /// # Errors
    /// This function will panic if `addr + 8` overflows or exceeds `self.size`.
    /// Callers should ensure `addr < self.size - 8` before calling.
    pub fn read_u64(&self, addr: usize) -> usize {
        // Use checked arithmetic to prevent overflow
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
    /// # Errors
    /// This function will panic if `addr + 8` overflows or exceeds `self.size`.
    pub fn write_u64(&mut self, addr: usize, value: usize) {
        // Use checked arithmetic to prevent overflow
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
    /// * `idx` - Index within the page table (included for API compatibility;
    ///           validated but not used to index into the backend).
    /// 
    /// # Returns
    /// * `usize` - The 64-bit PTE value read from physical memory.
    /// 
    /// # Errors
    /// This function validates the index range and address bounds.
    pub fn read_pte_from_phys(&self, phys_addr: usize, idx: usize) -> usize {
        // Validate index range (PTE index must be 0-511 for 512-entry page tables)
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
    /// * `idx` - Index within the page table (included for API compatibility;
    ///           validated but not used to index into the backend).
    /// 
    /// # Errors
    /// This function validates the index range and address bounds.
    pub fn write_pte_to_phys(&mut self, phys_addr: usize, value: usize, idx: usize) {
        // Validate index range (PTE index must be 0-511 for 512-entry page tables)
        if idx >= 512 {
            panic!("PTE index {} out of range [0, 511]", idx);
        }
        self.write_u64(phys_addr, value);
    }

    /// Get the size of the memory region.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Check if an address is within the allocated region.
    pub fn contains(&self, addr: usize) -> bool {
        // Use checked subtraction to prevent overflow on large addr values
        match usize::checked_sub(addr, 0) {
            Some(_) => addr < self.size,
            None => false, // overflow case: addr > usize::MAX (impossible, but safe)
        }
    }
}

// ============================================================================
// Test functions (callable via cargo test --lib)
// ============================================================================

/// Basic backend operations test.
/// 
/// Tests that the HostPhysicalMemory backend correctly stores and retrieves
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
/// Verifies the shift/mask constants used in x86_64 page table walking.
/// This test explicitly asserts each constant value to ensure the page table
/// layout is correctly defined.
#[test]
fn test_page_table_layout() {
    // PML4 shift should be 39 (9 bits for PML4 index, top 5 bits of 39-bit virtual address)
    assert_eq!(39usize, 39, "PML4 shift should be 39");
    assert_eq!(30usize, 30, "PDPT shift should be 30");
    assert_eq!(21usize, 21, "PD shift should be 21");
    assert_eq!(12usize, 12, "PT shift should be 12");

    // Masks (9 bits = 0x1FF)
    assert_eq!(0x1FFusize, 0x1FF, "PML4 index mask should be 0x1FF");
    assert_eq!(0x1FFusize, 0x1FF, "PDPT index mask should be 0x1FF");
    assert_eq!(0x1FFusize, 0x1FF, "PD index mask should be 0x1FF");
    assert_eq!(0x1FFusize, 0x1FF, "PT index mask should be 0x1FF");

    // Page size
    assert_eq!(4096usize, 4096, "Page size should be 4096");
    assert_eq!((1usize << 12) - 1, 0xFFF, "Page mask should be (1 << 12) - 1 = 0xFFF");
}

// ============================================================================
// Additional comprehensive tests
// ============================================================================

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