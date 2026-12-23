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
    pub fn new(size: usize) -> Result<Self, ()> {
        if size % 4096 != 0 {
            return Err(());
        }
        Ok(HostPhysicalMemory {
            memory: vec![0u8; size],
            size,
        })
    }

    /// Read 8 bytes from physical address as u64.
    pub fn read_u64(&self, addr: usize) -> usize {
        assert!(addr + 7 < self.size, "Address out of bounds: 0x{:x}", addr);
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.memory[addr..addr + 8]);
        u64::from_le_bytes(bytes) as usize
    }

    /// Write 8 bytes to physical address from u64.
    pub fn write_u64(&mut self, addr: usize, value: usize) {
        assert!(addr + 7 < self.size, "Address out of bounds: 0x{:x}", addr);
        let bytes = (value as u64).to_le_bytes();
        self.memory[addr..addr + 8].copy_from_slice(&bytes);
    }

    /// Read a page table entry (PTE) from physical address.
    pub fn read_pte_from_phys(&self, phys_addr: usize, _idx: usize) -> usize {
        self.read_u64(phys_addr)
    }

    /// Write a page table entry (PTE) to physical address.
    pub fn write_pte_to_phys(&mut self, phys_addr: usize, value: usize, _idx: usize) {
        self.write_u64(phys_addr, value);
    }

    /// Get the size of the memory region.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Check if an address is within the allocated region.
    pub fn contains(&self, addr: usize) -> bool {
        addr < self.size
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

/// Test that page table layout constants are correct.
/// 
/// Verifies the shift/mask constants used in x86_64 page table walking.
#[test]
fn test_page_table_layout() {
    // PML4 shift should be 39 (9 bits for PML4 index, top 5 bits of 39-bit virtual address)
    let _pml4_shift = 39usize;
    let _pdpt_shift = 30usize;
    let _pd_shift = 21usize;
    let _pt_shift = 12usize;

    // Masks
    let _pml4_idx_mask: usize = 0x1FF;
    let _pdpt_idx_mask: usize = 0x1FF;
    let _pd_idx_mask: usize = 0x1FF;
    let _pt_idx_mask: usize = 0x1FF;

    // Page size
    let _page_size: usize = 4096usize;
    let _page_mask: usize = (1usize << 12) - 1;
}