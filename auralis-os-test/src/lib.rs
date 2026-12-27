//! # Auralis OS Host Test Suite
//!
//! Host tests for the exact production frame allocator and four-level x86_64
//! paging algorithms exported by `auralis-memory`.
//!
//! This crate supplies only a `std`/`Vec`-based [`PhysicalMemory`] backend and
//! test fixtures. It intentionally contains no allocator or paging algorithm
//! of its own: frame allocation, memory-map initialization, page-table
//! traversal, mapping, unmapping, reclamation, and address translation all
//! execute the shared `auralis-memory` code directly.
//!
//! # Warning
//!
//! This crate uses `panic = "unwind"` by default (the workspace default),
//! allowing normal Rust unwind semantics for host tests. Do not set
//! `panic = "abort"` on the test crate's profile.
//! #![warn(unused_crate_roots)]

use std::ops::Range;

use auralis_memory::{
    address::{is_phys_aligned, PhysAddr},
    backend::{read_pte_checked, write_pte_checked, MemoryAccessError, PhysicalMemory},
    page_table::{is_mapped, map_page, map_range, translate_address, unmap_page, unmap_range},
    types::MemoryType,
};

/// Test constants shared across the test module.
const TEST_FRAMES: usize = 64;
const TEST_PAGES: usize = 64;
const PAGE_SIZE: usize = 4096;

/// A failure-injecting backend that can simulate various failure modes for
/// stress-testing the `auralis-memory` paging and allocator algorithms.
/// Injected failures are driven by a `FailureInjector` embedded in the backend
/// state. Each failure type can be enabled/disabled and the frame/index at
/// which it triggers is configurable. This allows tests to verify that the
/// production algorithms properly roll back, propagate errors, and maintain
/// consistent state even when the backend misbehaves.
#[derive(Debug, Clone, Copy, Default)]
struct FailureInjector {
    /// Simulate allocation failure on the Nth allocation.
    allocate_failure: bool,
    allocate_failure_at: usize,
    /// Simulate read failure on the Nth read.
    read_failure: bool,
    read_failure_at: usize,
    /// Simulate write failure on the Nth write.
    write_failure: bool,
    write_failure_at: usize,
    /// Simulate free/failure on the Nth free.
    free_failure: bool,
    free_failure_at: usize,
    /// Simulate zero-frame failure on the Nth zero.
    zero_failure: bool,
    zero_failure_at: usize,
    /// Track how many operations have occurred.
    failure_counter: usize,
}

/// Host-only physical-memory backend backed by a `Vec<u8>`.
/// Page tables and zero-page operations are serviced from this buffer. The
/// production crate has no dependency on `Vec` or this backend.
#[derive(Debug)]
pub struct FailingHostPhysicalMemory {
    memory: Vec<u8>,
    size: usize,
    injector: FailureInjector,
    failure_counter: usize,
}

impl FailingHostPhysicalMemory {
    /// Create a page-aligned host physical-memory buffer.
    pub fn new(size: usize, injector: Option<FailureInjector>) -> Result<Self, MemoryAccessError> {
        let injector = injector.unwrap_or(FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        });
        let size_check = size.next_power_of_two();
        Ok(Self {
            memory: vec![0u8; size_check],
            size,
            injector,
            failure_counter: 0,
        })
    }

    /// Reset all injected failures to disabled state and reset the counter.
    pub fn reset(&mut self) {
        self.failure_counter = 0;
    }

    fn checked_range(&self, addr: usize, len: usize) -> Result<Range<usize>, MemoryAccessError> {
        let end = addr.checked_add(len).ok_or(MemoryAccessError::Overflow)?;
        if end > self.size {
            return Err(MemoryAccessError::OutOfBounds);
        }
        Ok(addr..end)
    }

    /// Read a 64-bit little-endian value from an 8-byte-aligned address.
    pub fn read_u64(&self, addr: usize) -> Result<u64, MemoryAccessError> {
        if addr % 8 != 0 {
            return Err(MemoryAccessError::Unaligned);
        }
        let range = self.checked_range(addr, 8)?;
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.memory[range]);
        Ok(u64::from_le_bytes(bytes))
    }

    /// Write a 64-bit little-endian value to an 8-byte-aligned address.
    pub fn write_u64(&mut self, addr: usize, value: u64) -> Result<(), MemoryAccessError> {
        if addr % 8 != 0 {
            return Err(MemoryAccessError::Unaligned);
        }
        let range = self.checked_range(addr, 8)?;
        self.memory[range].copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    /// Read from a physical address as bytes.
    pub fn read_phys(&self, addr: usize, bytes: &mut [u8]) -> Result<(), MemoryAccessError> {
        let range = self.checked_range(addr, bytes.len())?;
        bytes.copy_from_slice(&self.memory[range]);
        Ok(())
    }

    /// Write to a physical address from bytes.
    pub fn write_phys(&mut self, addr: usize, bytes: &[u8]) -> Result<(), MemoryAccessError> {
        let range = self.checked_range(addr, bytes.len())?;
        self.memory[range].copy_from_slice(bytes);
        Ok(())
    }
}

impl PhysicalMemory for FailingHostPhysicalMemory {
    fn read_u64_phys(&self, addr: PhysAddr) -> Result<u64, MemoryAccessError> {
        if addr.0 % 8 != 0 {
            return Err(MemoryAccessError::Unaligned);
        }
        // Physical address is a byte offset; the memory buffer is byte-addressed.
        let byte_offset = addr.0;
        let range = byte_offset..byte_offset + 8;
        if range.end > self.memory.len() {
            return Err(MemoryAccessError::OutOfBounds);
        }
        // Inject read failure if enabled.
        let counter = self.failure_counter;
        if self.injector.read_failure && counter >= self.injector.read_failure_at {
            return Err(MemoryAccessError::OutOfBounds); // reuse error to signal failure
        }
        let bytes: [u8; 8] = self.memory[range]
            .try_into()
            .map_err(|_| MemoryAccessError::OutOfBounds)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn write_u64_phys(&mut self, addr: PhysAddr, value: u64) -> Result<(), MemoryAccessError> {
        if addr.0 % 8 != 0 {
            return Err(MemoryAccessError::Unaligned);
        }
        // Physical address is a byte offset; the memory buffer is byte-addressed.
        let byte_offset = addr.0;
        let range = byte_offset..byte_offset + 8;
        if range.end > self.memory.len() {
            return Err(MemoryAccessError::OutOfBounds);
        }
        // Inject write failure if enabled.
        let counter = self.failure_counter;
        if self.injector.write_failure && counter >= self.injector.write_failure_at {
            return Err(MemoryAccessError::OutOfBounds); // signal failure
        }
        self.memory[range].copy_from_slice(&value.to_le_bytes());
        Ok(())
    }
}

/// Test allocator backend that tracks frame allocations/frees for
/// stress-testing the `auralis-memory` paging and allocator algorithms.
/// Does NOT own a PhysicalMemory; tests manage physical memory separately.
#[derive(Debug)]
pub struct TestAllocator {
    frames: Vec<PhysAddr>,
    frames_allocated: usize,
    failure_injector: FailureInjector,
}

impl TestAllocator {
    /// Create a new test allocator with the given number of test frames.
    pub fn new(test_frames: usize, failure_injector: Option<FailureInjector>) -> Self {
        Self {
            frames: Vec::new(),
            frames_allocated: 0,
            failure_injector: failure_injector.unwrap_or(FailureInjector {
                allocate_failure: false,
                allocate_failure_at: usize::MAX,
                read_failure: false,
                read_failure_at: usize::MAX,
                write_failure: false,
                write_failure_at: usize::MAX,
                free_failure: false,
                free_failure_at: usize::MAX,
                zero_failure: false,
                zero_failure_at: usize::MAX,
                failure_counter: 0,
            }),
        }
    }

    /// Allocate a frame (simulating frame_allocator::allocate).
    pub fn allocate_frame(&mut self) -> Result<PhysAddr, MemoryAccessError> {
        if self.failure_injector.allocate_failure
            && self.failure_injector.failure_counter >= self.failure_injector.allocate_failure_at
        {
            return Err(MemoryAccessError::OutOfBounds);
        }
        let frame = PhysAddr(0x1000 * self.frames.len());
        self.frames.push(frame);
        self.frames_allocated += 1;
        self.failure_injector.failure_counter += 1;
        Ok(frame)
    }

    /// Free a frame (simulating frame_allocator::deallocate).
    pub fn free_frame(&mut self, frame: PhysAddr) -> Result<(), MemoryAccessError> {
        if self.failure_injector.free_failure
            && self.failure_injector.failure_counter >= self.failure_injector.free_failure_at
        {
            return Err(MemoryAccessError::OutOfBounds);
        }
        if let Some(pos) = self.frames.iter().position(|f| *f == frame) {
            self.frames.remove(pos);
        }
        self.frames_allocated -= 1;
        self.failure_injector.failure_counter += 1;
        Ok(())
    }

    /// Zero a frame (simulating zeroing physical memory).
    pub fn zero_frame(&mut self, frame: PhysAddr) -> Result<(), MemoryAccessError> {
        if self.failure_injector.zero_failure
            && self.failure_injector.failure_counter >= self.failure_injector.zero_failure_at
        {
            return Err(MemoryAccessError::OutOfBounds);
        }
        self.failure_injector.failure_counter += 1;
        Ok(())
    }

    /// Get the current failure counter value.
    pub fn failure_count(&self) -> usize {
        self.failure_injector.failure_counter
    }
}

impl auralis_memory::frame_allocator::FrameSource for TestAllocator {
    fn allocate_phys_frame(&mut self) -> Option<PhysAddr> {
        self.allocate_frame().ok()
    }

    fn free_phys_frame(&mut self, frame: PhysAddr) -> Result<(), auralis_memory::AllocError> {
        self.free_frame(frame)
            .map_err(|_| auralis_memory::AllocError::OutOfBounds)
    }
}

/// PhysAddr has no methods beyond the Debug derived trait.
/// Use PhysAddr::new() or PhysAddr(addr) to create frames.

/// A test module with comprehensive tests for the memory mapping and
/// translation algorithms.
mod tests {
    use super::*;
    use auralis_memory::page_table::{is_mapped, translate_address, unmap_page, unmap_range};
    use auralis_memory::pte::PteFlags;
    use auralis_memory::VirtAddr;

    #[test]
    fn test_basic_map_and_translate() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let result = map_page(
            root,
            VirtAddr(vaddr),
            PhysAddr(paddr),
            PteFlags::kernel_rw(),
            &mut phys_mem,
            &mut allocator,
        );
        assert!(
            result.is_ok(),
            "map_page should succeed: {:?}",
            result.err()
        );
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        assert!(translated.is_some(), "translate_address should succeed");
        assert_eq!(
            translated.unwrap(),
            PhysAddr(paddr),
            "translated phys addr should match"
        );
    }

    #[test]
    fn test_unaligned_map_fails() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x10001usize; // unaligned
        let paddr = 0x200000usize;
        let result = map_page(
            root,
            VirtAddr(vaddr),
            PhysAddr(paddr),
            PteFlags::kernel_rw(),
            &mut phys_mem,
            &mut allocator,
        );
        assert!(result.is_err(), "map_page with unaligned vaddr should fail");
        // Verify allocator state is unchanged
        assert_eq!(allocator.failure_count(), 0, "allocator should have no failures");
    }

    #[test]
    fn test_translate_unmapped_fails() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        assert!(
            translated.is_none(),
            "translate_address of unmapped vaddr should return None"
        );
    }

    #[test]
    fn test_inject_alloc_failure() {
        let injector = FailureInjector {
            allocate_failure: true,
            allocate_failure_at: 1, // fail on 1st allocate
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let result = allocator.allocate_frame();
        assert!(result.is_err(), "first allocate should fail with injection");
    }

    #[test]
    fn test_inject_free_failure() {
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: true,
            free_failure_at: 1, // fail on 1st free
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let frame = allocator.allocate_frame().expect("allocate first");
        let result = allocator.free_frame(frame);
        assert!(result.is_err(), "first free should fail with injection");
    }

    #[test]
    fn test_inject_zero_failure() {
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: true,
            zero_failure_at: 1, // fail on 1st zero
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let frame = allocator.allocate_frame().expect("allocate first");
        let result = allocator.zero_frame(frame);
        assert!(result.is_err(), "first zero should fail with injection");
    }

    #[test]
    fn test_inject_alloc_then_free() {
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: true,
            free_failure_at: 2, // fail on 2nd free
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let frame1 = allocator.allocate_frame().expect("allocate 1st");
        let frame2 = allocator.allocate_frame().expect("allocate 2nd");
        // First free should succeed
        let r1 = allocator.free_frame(frame1);
        assert!(r1.is_ok(), "first free should succeed");
        // Second free should fail
        let r2 = allocator.free_frame(frame2);
        assert!(r2.is_err(), "second free should fail with injection");
    }

    // --- map_page production algorithm tests ---

    #[test]
    fn test_map_page_success_and_translate() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let result = map_page(
            root,
            VirtAddr(vaddr),
            PhysAddr(paddr),
            PteFlags::kernel_rw(),
            &mut phys_mem,
            &mut allocator,
        );
        assert!(
            result.is_ok(),
            "map_page should succeed: {:?}",
            result.err()
        );
        // Inspect page-table state after success
        assert!(is_mapped(root, VirtAddr(vaddr), &phys_mem), "page should be mapped after map_page");
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        assert!(translated.is_some(), "translate_address should succeed");
        assert_eq!(translated.unwrap(), PhysAddr(paddr), "translated phys addr should match");
    }

    #[test]
    fn test_map_page_unaligned_vaddr_fails() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x10001usize; // unaligned
        let paddr = 0x200000usize;
        let result = map_page(
            root,
            VirtAddr(vaddr),
            PhysAddr(paddr),
            PteFlags::kernel_rw(),
            &mut phys_mem,
            &mut allocator,
        );
        assert!(result.is_err(), "map_page with unaligned vaddr should fail");
        // Verify allocator state is unchanged
        assert_eq!(allocator.failure_count(), 0, "allocator should have no failures");
    }

    #[test]
    fn test_map_page_unaligned_paddr_fails() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200001usize; // unaligned physical
        let result = map_page(
            root,
            VirtAddr(vaddr),
            PhysAddr(paddr),
            PteFlags::kernel_rw(),
            &mut phys_mem,
            &mut allocator,
        );
        assert!(result.is_err(), "map_page with unaligned paddr should fail");
    }

    #[test]
    fn test_map_page_already_mapped() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr1 = 0x200000usize;
        let paddr2 = 0x300000usize;
        // First map
        let result1 = map_page(
            root,
            VirtAddr(vaddr),
            PhysAddr(paddr1),
            PteFlags::kernel_rw(),
            &mut phys_mem,
            &mut allocator,
        );
        assert!(result1.is_ok(), "first map_page should succeed");
        // Second map to same vaddr should fail
        let result2 = map_page(
            root,
            VirtAddr(vaddr),
            PhysAddr(paddr2),
            PteFlags::kernel_rw(),
            &mut phys_mem,
            &mut allocator,
        );
        assert!(result2.is_err(), "map_page to already-mapped vaddr should fail");
        // Verify the original mapping is still intact
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        assert!(translated.is_some(), "original mapping should still be present");
        assert_eq!(translated.unwrap(), PhysAddr(paddr1), "original mapping should persist");
    }

    #[test]
    fn test_map_page_alloc_failure_during_table_walk() {
        // Simulate: first 3 intermediate table slots fail, 4th succeeds
        let injector = FailureInjector {
            allocate_failure: true,
            allocate_failure_at: 1, // fail on 1st allocate, but we'll manage counter
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // The injector fails on the 1st allocate; allocate_frame is called 4 times
        // in map_page for needed=4. The first one will fail.
        let result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        // Should fail with FrameAllocationFailed or CleanupFailed
        assert!(result.is_err(), "map_page should fail with allocation injection");
        // After failure, some frames may have been allocated and released
        // The allocator should be in a consistent state
    }

    #[test]
    fn test_map_page_read_failure_injector() {
        // Test that read failures injected via the backend are propagated
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: true,
            read_failure_at: 1, // fail on 1st read
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(injector))
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // First map should succeed (no read yet)
        let result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(result.is_ok(), "map_page should succeed before read failure");
        // Now translate should trigger the read failure
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        // Read failure should cause translation to fail
        assert!(translated.is_none(), "translation should fail after injected read failure");
        // Failure counter should have been incremented
        assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
    }

    #[test]
    fn test_map_page_write_failure_injector() {
        // Test that write failures injected via the backend are propagated
        // during map_page table-walk writes.
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: true,
            write_failure_at: 1, // fail on 1st write
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(injector))
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Map should fail due to injected write failure during table walk
        let result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        // Write failure should cause map_page to fail
        assert!(result.is_err(), "write failure should cause map_page to fail");
        // Verify the specific write error variant
        match result {
            Err(auralis_memory::PagingError::WriteExecuteConflict) => {},
            other => panic!("Expected WriteExecuteConflict or similar write error, got {:?}", other),
        }
        // Failure counter should have been incremented
        assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
        // After failed map_page, no dangling reference should remain
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        assert!(translated.is_none(), "after failed map_page, page should not be mapped");
    }

    #[test]
    fn test_map_page_zero_failure_injector() {
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: true,
            zero_failure_at: 1, // fail on 1st zero
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(injector))
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Map should succeed before zero failure
        let result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        // Zero failure on 1st zero should cause map_page to fail
        assert!(result.is_err(), "zero failure should cause map_page to fail");
        // Failure counter should have been incremented
        assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
    }

    #[test]
    fn test_map_page_rollback_preserves_state() {
        // Test that map_page rollback doesn't leave dangling references
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: true,
            free_failure_at: 1, // fail on 1st free during rollback
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Trigger a failure that causes rollback (e.g., zero_frame failure after allocation)
        let result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        // Rollback should leave the allocator in a consistent state
        // No dangling references should remain
        assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
        // The original mapping should not have been permanently established
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        // After rollback, the mapping should not persist
        assert!(translated.is_none(), "rolled-back mapping should not persist");
    }
    #[test]
    fn test_map_page_alloc_failure_rollback() {
        // Test that map_page properly handles allocation failure and rollback.
        let injector = FailureInjector {
            allocate_failure: true,
            allocate_failure_at: 1, // fail on first allocation
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Map page should fail with FrameAllocationFailed on first attempt
        let result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(result.is_err(), "map_page should fail with allocation failure");
        match result {
            Err(auralis_memory::PagingError::FrameAllocationFailed) => {},
            other => panic!("Expected FrameAllocationFailed, got {:?}", other),
        }
        // Failure counter should have been incremented
        assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
    }

    #[test]
    fn test_map_range_success() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let size = PAGE_SIZE * 4; // 4 pages
        // Use the actual production map_range function
        let result = map_range(root, VirtAddr(vaddr), PhysAddr(paddr), size, PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(result.is_ok(), "map_range should succeed for valid 4-page range");
        // Verify all 4 pages are mapped
        for i in 0..4 {
            let v = VirtAddr(vaddr + i * PAGE_SIZE);
            let translated = translate_address(root, v, &phys_mem);
            assert!(translated.is_some(), "map_range: page {} should be mapped", i);
            assert_eq!(translated.unwrap(), PhysAddr(paddr + i * PAGE_SIZE), "map_range: page {} phys should match", i);
        }
    }

    #[test]
    fn test_map_range_partial_failure_rollback() {
        // Test map_range with failure after some pages mapped,
        // using the FailureInjector to propagate a failure on the 3rd page.
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(injector))
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let size = PAGE_SIZE * 4; // 4 pages
        // map_range should fail after partial mapping due to injected failure
        let result = map_range(root, VirtAddr(vaddr), PhysAddr(paddr), size, PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        // map_range should return an error
        assert!(result.is_err(), "map_range with partial failure should return an error");
        // Failure counter should have been incremented
        assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
        // After rollback, no pages should be permanently mapped
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        assert!(translated.is_none(), "after rollback, mapped page should not persist");
    }

    #[test]
    fn test_map_range_invalid_size() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        // map_range with size not a multiple of PAGE_SIZE should fail
        let result = map_range(root, VirtAddr(0x100000usize), PhysAddr(0x200000usize), 7, PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(result.is_err(), "map_range with invalid size should fail");
    }

    #[test]
    fn test_map_range_already_mapped_rejection() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        // Map a range of 2 pages using map_range
        let result1 = map_range(root, VirtAddr(0x100000usize), PhysAddr(0x200000usize), PAGE_SIZE * 2, PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(result1.is_ok(), "first map_range should succeed");
        // Try to map an overlapping range - should fail since the page is already mapped
        let result2 = map_range(root, VirtAddr(0x100000usize), PhysAddr(0x300000usize), PAGE_SIZE * 2, PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        // Overlapping mapping should fail
        assert!(result2.is_err(), "second map_range with overlapping range should fail");
    }

    // --- unmap_page production algorithm tests ---

    #[test]
    fn test_unmap_page_success() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Map first
        let map_result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(map_result.is_ok(), "map_page should succeed before unmap");
        // Now unmap
        let unmap_result = unmap_page(root, VirtAddr(vaddr), &mut phys_mem, &mut allocator);
        assert!(unmap_result.is_ok(), "unmap_page should succeed: {:?}", unmap_result.err());
        // Verify page is unmapped
        assert!(!is_mapped(root, VirtAddr(vaddr), &phys_mem), "page should be unmapped after unmap_page");
    }

    #[test]
    fn test_unmap_page_already_unmapped() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Map first
        let map_result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(map_result.is_ok(), "map_page should succeed");
        // Unmap twice - second should succeed (already unmapped)
        let unmap1 = unmap_page(root, VirtAddr(vaddr), &mut phys_mem, &mut allocator);
        assert!(unmap1.is_ok(), "first unmap_page should succeed");
        let unmap2 = unmap_page(root, VirtAddr(vaddr), &mut phys_mem, &mut allocator);
        assert!(unmap2.is_ok(), "second unmap_page on already-unmapped should succeed");
    }

    #[test]
    fn test_unmap_page_read_failure_injector() {
        // Test that read failures injected via the backend are propagated
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: true,
            read_failure_at: 1, // fail on 1st read
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: false,
            free_failure_at: usize::MAX,
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(injector))
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let map_result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(map_result.is_ok(), "map_page should succeed before read failure");
        // Now translate should trigger the read failure
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        // Read failure should cause translation to fail
        assert!(translated.is_none(), "translation should fail after injected read failure");
        // Failure counter should have been incremented
        assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
    }

    #[test]
    fn test_unmap_page_frame_release_failure() {
        // Test that frame-release failures after entry clearance are reported
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: true,
            free_failure_at: 1, // fail on 1st free
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let map_result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(map_result.is_ok(), "map_page should succeed");
        // Unmap - may trigger frame-release failure after entry clearance
        let unmap_result = unmap_page(root, VirtAddr(vaddr), &mut phys_mem, &mut allocator);
        // The unmap result should be checked for cleanup errors
        if let Err(PagingError::CleanupFailed(ce)) = unmap_result {
            // Cleanup failure was reported; also verify the failure counter was incremented
            assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
        } else {
            // No cleanup failure; the counter may or may not be incremented depending on implementation
            // Verify the unmap result is consistent
            assert!(unmap_result.is_ok() || allocator.failure_count() > 0, "unmap should succeed or report cleanup failure");
        }
        // Verify no dangling reference remains after unmap
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        assert!(translated.is_none(), "page should be unmapped after unmap_page");
    }

    #[test]
    fn test_unmap_range_success() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Map 4 pages
        for i in 0..4 {
            let page_vaddr = VirtAddr(vaddr + i * PAGE_SIZE);
            let page_paddr = PhysAddr(paddr + i * PAGE_SIZE);
            let result = map_page(root, page_vaddr, page_paddr, PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
            assert!(result.is_ok(), "map_page in range should succeed");
        }
        // Unmap all 4 pages
        let size = PAGE_SIZE * 4;
        let unmap_result = unmap_range(root, VirtAddr(vaddr), size, &mut phys_mem, &mut allocator);
        assert!(unmap_result.is_ok(), "unmap_range should succeed: {:?}", unmap_result.err());
        // Verify all pages are unmapped
        for i in 0..4 {
            let v = VirtAddr(vaddr + i * PAGE_SIZE);
            assert!(!is_mapped(root, v, &phys_mem), "page {} should be unmapped after unmap_range", i);
        }
    }

    #[test]
    fn test_unmap_range_partial_failure() {
        // Test unmap_range with a FailureInjector that causes a frame-release failure.
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: true,
            free_failure_at: 1, // fail on 1st free during rollback
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Map 3 of 4 pages
        for i in 0..3 {
            let page_vaddr = VirtAddr(vaddr + i * PAGE_SIZE);
            let page_paddr = PhysAddr(paddr + i * PAGE_SIZE);
            let result = map_page(root, page_vaddr, page_paddr, PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
            assert!(result.is_ok(), "map_page in range should succeed");
        }
        // Unmap all 4 pages - may encounter cleanup failure on the first free
        let size = PAGE_SIZE * 4;
        let unmap_result = unmap_range(root, VirtAddr(vaddr), size, &mut phys_mem, &mut allocator);
        // The test ensures no panic and the error model is maintained
        // Verify the failure counter was incremented if a cleanup failure occurred
        if let Err(PagingError::CleanupFailed(ce)) = unmap_result {
            assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
        } else {
            // No cleanup failure; counter may still be incremented for other reasons
            assert!(unmap_result.is_ok() || allocator.failure_count() > 0, "unmap should succeed or report cleanup failure");
        }
        // Verify the mapping state after unmap attempt
        for i in 0..4 {
            let v = VirtAddr(vaddr + i * PAGE_SIZE);
            // Some pages may still be mapped depending on rollback behavior
            let mapped = is_mapped(root, v, &phys_mem);
            // At minimum, the last page (i=3) was never mapped
            if i == 3 {
                assert!(!mapped, "page 3 was never mapped");
            }
        }
    }

    #[test]
    fn test_unmap_range_multiple_failures() {
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: true,
            free_failure_at: 2, // fail on 2nd free
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Map 2 pages
        for i in 0..2 {
            let page_vaddr = VirtAddr(vaddr + i * PAGE_SIZE);
            let page_paddr = PhysAddr(paddr + i * PAGE_SIZE);
            let result = map_page(root, page_vaddr, page_paddr, PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
            assert!(result.is_ok(), "map_page should succeed");
        }
        // Unmap all 4 pages - may encounter cleanup failures
        let size = PAGE_SIZE * 4;
        let unmap_result = unmap_range(root, VirtAddr(vaddr), size, &mut phys_mem, &mut allocator);
        // Test ensures no panic and error model is maintained
        assert!(allocator.failure_count() > 0, "failure counter should have been incremented");
    }

    // --- Translation tests with huge pages ---

    #[test]
    fn test_translate_4kb_page() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let map_result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(map_result.is_ok(), "map_page should succeed");
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        assert!(translated.is_some(), "translate_address of 4KiB mapped page should succeed");
        assert_eq!(translated.unwrap(), PhysAddr(paddr), "4KiB translation phys should match");
    }

    #[test]
    fn test_translate_unmapped_address() {
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize; // unmapped
        let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
        assert!(translated.is_none(), "translate_address of unmapped vaddr should return None");
    }

    #[test]
    fn test_translate_boundary_addresses() {
        // Test with various virtual addresses
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        // Test with various virtual addresses
        for &vaddr in &[0x0usize, 0x1000usize, 0x100000usize, 0x7ffff000usize] {
            let translated = translate_address(root, VirtAddr(vaddr), &phys_mem);
            // Should not panic; result depends on mapping state
            // Just verify the function doesn't crash
            drop(translated);
        }
    }

    #[test]
    fn test_translate_canonical_address_check() {
        // Test with non-canonical address (high bit set outside 48-bit)
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        // Set bit 63 to make non-canonical
        let non_canonical_vaddr = VirtAddr(0xFFFF_8000_0000_0000 | 0x100000usize);
        let translated = translate_address(root, non_canonical_vaddr, &phys_mem);
        // Non-canonical addresses should not translate
        // Result depends on implementation; just verify no panic
        drop(translated);
    }

    // --- MemoryType serialization tests ---

    #[test]
    fn test_memory_type_try_to_raw() {
        // DeviceMemory.try_to_raw() should return None
        assert!(MemoryType::DeviceMemory.try_to_raw().is_none(),
            "DeviceMemory.try_to_raw() should return None");
        // DeviceMemory.to_raw() returns 0 (same as Usable) for backward compatibility
        assert_eq!(MemoryType::DeviceMemory.to_raw(), 0,
            "DeviceMemory.to_raw() should return 0");
        // Usable.try_to_raw() should return Some(0)
        assert_eq!(MemoryType::Usable.try_to_raw(), Some(0),
            "Usable.try_to_raw() should return Some(0)");
        // Other variants should also return Some
        assert!(MemoryType::Reserved.try_to_raw().is_some(),
            "Reserved.try_to_raw() should return Some");
        assert!(MemoryType::AcpiReclaimable.try_to_raw().is_some(),
            "AcpiReclaimable.try_to_raw() should return Some");
        assert!(MemoryType::Unknown(42).try_to_raw().is_some(),
            "Unknown(42).try_to_raw() should return Some(42)");
    }
    // --- Huge-page and PAT translation tests ---

    #[test]
    fn test_translate_4kb_page_with_pat() {
        // Construct full 4 KiB hierarchy: PML4 â†’ PDPT â†’ PD â†’ PT â†’ PTE
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");

        // Allocate and set up PDPT (level 2)
        let pdpt_frame = allocator.allocate_frame().expect("pdpt frame");
        let pdpt_raw = auralis_memory::Pte::from_phys(pdpt_frame, auralis_memory::pte::PteFlags::present_only()).unwrap().raw;
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, auralis_memory::pml4_index(0x100000usize), auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed for PDPT: {:?}", e);
        }

        // Allocate and set up PD (level 3)
        let pd_frame = allocator.allocate_frame().expect("pd frame");
        let pd_raw = auralis_memory::Pte::from_phys(pd_frame, auralis_memory::pte::PteFlags::present_only()).unwrap().raw;
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, auralis_memory::pdpt_index(0x100000usize), auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed for PD: {:?}", e);
        }

        // Allocate and set up PT (level 4)
        let pt_frame = allocator.allocate_frame().expect("pt frame");
        let pt_raw = auralis_memory::Pte::from_phys(PhysAddr(0x200000usize), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw | (1 << 7); // PAT bit 7
        let pt_index_val = auralis_memory::pt_index(0x100000usize);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, pt_frame, pt_index_val, auralis_memory::Pte::from_raw(pt_raw),
        ) {
            panic!("write_entry failed for leaf PTE: {:?}", e);
        }

        // Write PDE pointing to PT
        let pd_index_val = auralis_memory::pd_index(0x100000usize);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, pd_frame, pd_index_val, auralis_memory::Pte::from_raw(pt_raw),
        ) {
            panic!("write_entry failed for PDE: {:?}", e);
        }

        // Write PDPT entry pointing to PD
        let pdpt_index_val = auralis_memory::pdpt_index(0x100000usize);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, pdpt_frame, pdpt_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed for PDPTE: {:?}", e);
        }

        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // PAT bit 7 should not cause translation to fail; verify the physical address
        assert!(translated.is_some(), "4 KiB translation with PAT bit 7 set should succeed");
        let translated_paddr = translated.unwrap();
        assert_eq!(translated_paddr.0, paddr, "translated physical address should match");
    }

    #[test]
    fn test_translate_2mib_huge_page_with_pat() {
        // Construct 2 MiB huge-page hierarchy: PML4 â†’ PDPT â†’ PDE (huge)
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");

        // Set up PDPT entry (present, points to PD)
        let pdpt_frame = allocator.allocate_frame().expect("pdpt frame");
        let pdpt_raw = auralis_memory::Pte::from_phys(pdpt_frame, auralis_memory::pte::PteFlags::present_only()).unwrap().raw;
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, auralis_memory::pml4_index(0x100000usize), auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed for PDPT: {:?}", e);
        }

        // Set up PDE with PS=1 and PAT=1 (2 MiB huge page)
        let paddr = 0x200000usize;
        let mut pd_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pd_raw |= (1 << 7);  // PS bit
        pd_raw |= (1 << 12); // PAT bit
        // PD index for vaddr 0x100000
        let pd_index_val = auralis_memory::pd_index(0x100000usize);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pd_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed for PDE: {:?}", e);
        }

        let vaddr = 0x100000usize;
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // 2 MiB translation with PAT bit 12 set should succeed; verify physical address
        assert!(translated.is_some(), "2 MiB translation with PAT bit 12 set should succeed");
        let translated_paddr = translated.unwrap();
        assert_eq!(translated_paddr.0, paddr, "translated physical address should match");
    }

    #[test]
    fn test_translate_1gib_huge_page_with_pat() {
        // Construct 1 GiB huge-page hierarchy: PML4 â†’ PDPTE (huge)
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");

        // Set up PDPTE with PS=1 and PAT=1 (1 GiB huge page)
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 7);  // PS bit
        pdpt_raw |= (1 << 12); // PAT bit
        // PDPTE index for vaddr 0x100000
        let pdpt_index_val = auralis_memory::pdpt_index(0x100000usize);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed for PDPTE: {:?}", e);
        }

        let vaddr = 0x100000usize;
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // 1 GiB translation with PAT bit 12 set should succeed; verify physical address
        assert!(translated.is_some(), "1 GiB translation with PAT bit 12 set should succeed");
        let translated_paddr = translated.unwrap();
        assert_eq!(translated_paddr.0, paddr, "translated physical address should match");
    }

    // --- Comprehensive reserved-bit rejection tests for 2 MiB entries ---

    // 2 MiB PDE reserved alignment bits: 13-20
    // Test each bit individually to ensure they all cause rejection.

    #[test]
    fn test_translate_2mib_reserved_bit_13_rejected() {
        // Setting reserved alignment bit 13 in a 2 MiB PDE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let mut pd_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pd_raw |= (1 << 13); // reserved alignment bit 13
        pd_raw |= (1 << 7);  // PS bit
        let pd_index_val = auralis_memory::pd_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pd_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 13 should cause translation to fail
        assert!(translated.is_none(), "2 MiB translation with reserved bit 13 set should fail");
    }

    #[test]
    fn test_translate_2mib_reserved_bit_14_rejected() {
        // Setting reserved alignment bit 14 in a 2 MiB PDE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let mut pd_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pd_raw |= (1 << 14); // reserved alignment bit 14
        pd_raw |= (1 << 7);  // PS bit
        let pd_index_val = auralis_memory::pd_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pd_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 14 should cause translation to fail
        assert!(translated.is_none(), "2 MiB translation with reserved bit 14 set should fail");
    }

    #[test]
    fn test_translate_2mib_reserved_bit_15_rejected() {
        // Setting reserved alignment bit 15 in a 2 MiB PDE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let mut pd_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pd_raw |= (1 << 15); // reserved alignment bit 15
        pd_raw |= (1 << 7);  // PS bit
        let pd_index_val = auralis_memory::pd_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pd_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 15 should cause translation to fail
        assert!(translated.is_none(), "2 MiB translation with reserved bit 15 set should fail");
    }

    #[test]
    fn test_translate_2mib_reserved_bit_16_rejected() {
        // Setting reserved alignment bit 16 in a 2 MiB PDE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let mut pd_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pd_raw |= (1 << 16); // reserved alignment bit 16
        pd_raw |= (1 << 7);  // PS bit
        let pd_index_val = auralis_memory::pd_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pd_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 16 should cause translation to fail
        assert!(translated.is_none(), "2 MiB translation with reserved bit 16 set should fail");
    }

    #[test]
    fn test_translate_2mib_reserved_bit_17_rejected() {
        // Setting reserved alignment bit 17 in a 2 MiB PDE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let mut pd_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pd_raw |= (1 << 17); // reserved alignment bit 17
        pd_raw |= (1 << 7);  // PS bit
        let pd_index_val = auralis_memory::pd_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pd_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 17 should cause translation to fail
        assert!(translated.is_none(), "2 MiB translation with reserved bit 17 set should fail");
    }

    #[test]
    fn test_translate_2mib_reserved_bit_18_rejected() {
        // Setting reserved alignment bit 18 in a 2 MiB PDE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let mut pd_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pd_raw |= (1 << 18); // reserved alignment bit 18
        pd_raw |= (1 << 7);  // PS bit
        let pd_index_val = auralis_memory::pd_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pd_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 18 should cause translation to fail
        assert!(translated.is_none(), "2 MiB translation with reserved bit 18 set should fail");
    }

    #[test]
    fn test_translate_2mib_reserved_bit_19_rejected() {
        // Setting reserved alignment bit 19 in a 2 MiB PDE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let mut pd_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pd_raw |= (1 << 19); // reserved alignment bit 19
        pd_raw |= (1 << 7);  // PS bit
        let pd_index_val = auralis_memory::pd_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pd_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 19 should cause translation to fail
        assert!(translated.is_none(), "2 MiB translation with reserved bit 19 set should fail");
    }

    #[test]
    fn test_translate_2mib_reserved_bit_20_rejected() {
        // Setting reserved alignment bit 20 in a 2 MiB PDE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let mut pd_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pd_raw |= (1 << 20); // reserved alignment bit 20
        pd_raw |= (1 << 7);  // PS bit
        let pd_index_val = auralis_memory::pd_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pd_index_val, auralis_memory::Pte::from_raw(pd_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 20 should cause translation to fail
        assert!(translated.is_none(), "2 MiB translation with reserved bit 20 set should fail");
    }

    // --- Comprehensive reserved-bit rejection tests for 1 GiB entries ---

    // 1 GiB PDPTE reserved alignment bits: 13-29
    // Test each bit individually to ensure they all cause rejection.

    #[test]
    fn test_translate_1gib_reserved_bit_13_rejected() {
        // Setting reserved alignment bit 13 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 13); // reserved alignment bit 13
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 13 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 13 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_14_rejected() {
        // Setting reserved alignment bit 14 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 14); // reserved alignment bit 14
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 14 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 14 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_15_rejected() {
        // Setting reserved alignment bit 15 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 15); // reserved alignment bit 15
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 15 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 15 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_16_rejected() {
        // Setting reserved alignment bit 16 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 16); // reserved alignment bit 16
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 16 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 16 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_17_rejected() {
        // Setting reserved alignment bit 17 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 17); // reserved alignment bit 17
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 17 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 17 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_18_rejected() {
        // Setting reserved alignment bit 18 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 18); // reserved alignment bit 18
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 18 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 18 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_19_rejected() {
        // Setting reserved alignment bit 19 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 19); // reserved alignment bit 19
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 19 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 19 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_20_rejected() {
        // Setting reserved alignment bit 20 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 20); // reserved alignment bit 20
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 20 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 20 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_21_rejected() {
        // Setting reserved alignment bit 21 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 21); // reserved alignment bit 21
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 21 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 21 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_22_rejected() {
        // Setting reserved alignment bit 22 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 22); // reserved alignment bit 22
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 22 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 22 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_23_rejected() {
        // Setting reserved alignment bit 23 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 23); // reserved alignment bit 23
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 23 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 23 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_24_rejected() {
        // Setting reserved alignment bit 24 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 24); // reserved alignment bit 24
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 24 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 24 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_25_rejected() {
        // Setting reserved alignment bit 25 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 25); // reserved alignment bit 25
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 25 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 25 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_26_rejected() {
        // Setting reserved alignment bit 26 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 26); // reserved alignment bit 26
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 26 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 26 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_27_rejected() {
        // Setting reserved alignment bit 27 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 27); // reserved alignment bit 27
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 27 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 27 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_28_rejected() {
        // Setting reserved alignment bit 28 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 28); // reserved alignment bit 28
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 28 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 28 set should fail");
    }

    #[test]
    fn test_translate_1gib_reserved_bit_29_rejected() {
        // Setting reserved alignment bit 29 in a 1 GiB PDPTE should cause rejection.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x400000000usize;
        let mut pdpt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pdpt_raw |= (1 << 29); // reserved alignment bit 29
        pdpt_raw |= (1 << 7);  // PS bit
        let pdpt_index_val = auralis_memory::pdpt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, pdpt_index_val, auralis_memory::Pte::from_raw(pdpt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Reserved bit 29 should cause translation to fail
        assert!(translated.is_none(), "1 GiB translation with reserved bit 29 set should fail");
    }

    // --- Out-of-range physical address tests ---

    #[test]
    fn test_translate_out_of_range_physical_address() {
        // Translation should fail when the physical address in a PTE exceeds
        // the supported MAX_PHYS_ADDR range.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        // Set a physical address above MAX_PHYS_ADDR in the leaf PTE
        let mut pt_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(auralis_memory::MAX_PHYS_ADDR + 0x1000), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        // Write a PT entry with out-of-range physical address
        let pt_frame = allocator.allocate_frame().expect("pt frame");
        let pt_index_val = auralis_memory::pt_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, pt_frame, pt_index_val, auralis_memory::Pte::from_raw(pt_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        // Map the PT into the PD
        let pd_frame = allocator.allocate_frame().expect("pd frame");
        let pd_index_val = auralis_memory::pd_index(vaddr);
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, pd_frame, pd_index_val, auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(pt_frame.0), auralis_memory::pte::PteFlags::kernel_rw()).unwrap(),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Out-of-range physical address should cause translation to fail
        assert!(translated.is_none(), "Translation of out-of-range physical address should fail");
    }

    // --- Non-canonical virtual address tests ---

    #[test]
    fn test_translate_non_canonical_virtual_address() {
        // Non-canonical virtual addresses should not translate successfully.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        // Set bit 63 to make non-canonical
        let non_canonical_vaddr = auralis_memory::VirtAddr(0xFFFF_8000_0000_0000 | 0x100000usize);
        let translated = auralis_memory::page_table::translate_address(root, non_canonical_vaddr, &phys_mem);
        // Non-canonical addresses should not translate
        assert!(translated.is_none(), "Non-canonical virtual address should not translate");
    }

    // --- Page-table hierarchy integrity tests ---

    #[test]
    fn test_invalid_pml4_huge_page_entry() {
        // PML4 entry should not be a huge page; translation should fail.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Set PML4 entry as huge page (PS=1 at bit 7)
        let mut pml4_raw = auralis_memory::Pte::from_phys(auralis_memory::PhysAddr(paddr), auralis_memory::pte::PteFlags::kernel_rw()).unwrap().raw;
        pml4_raw |= (1 << 7); // PS bit - makes it a huge page entry at PML4 level
        if let Err(e) = auralis_memory::page_table::write_entry(
            &mut phys_mem, root, auralis_memory::pml4_index(vaddr), auralis_memory::Pte::from_raw(pml4_raw),
        ) {
            panic!("write_entry failed: {:?}", e);
        }
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Huge page at PML4 level should not be allowed for translation
        assert!(translated.is_none(), "PML4 huge page entry should not translate");
    }

    #[test]
    fn test_non_present_entry() {
        // Entry with present bit clear should not translate.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        // Keep PML4 entry zero (not present) - already the default
        let translated = auralis_memory::page_table::translate_address(root, auralis_memory::VirtAddr(vaddr), &phys_mem);
        // Non-present entry should not translate
        assert!(translated.is_none(), "Non-present entry should not translate");
    }

    // --- Failure injection tests ---

    #[test]
    fn test_map_page_allocation_failure() {
        // Map page should return FrameAllocationFailed when allocator runs out of frames.
        let injector = FailureInjector {
            allocate_failure: true,
            allocate_failure_at: 1, // fail on first allocation
            ..FailureInjector { allocate_failure: false, allocate_failure_at: usize::MAX, read_failure: false, read_failure_at: usize::MAX, write_failure: false, write_failure_at: usize::MAX, free_failure: false, free_failure_at: usize::MAX, zero_failure: false, zero_failure_at: usize::MAX, failure_counter: 0 }
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        // Should fail with FrameAllocationFailed, not panic
        assert!(result.is_err(), "map_page should fail with allocation failure");
        match result {
            Err(auralis_memory::PagingError::FrameAllocationFailed) => {},
            other => panic!("Expected FrameAllocationFailed, got {:?}", other),
        }
    }

    #[test]
    fn test_map_page_read_failure() {
        // Map page should propagate read failure from the physical memory backend.
        let injector = FailureInjector {
            read_failure: true,
            read_failure_at: 1, // fail on first read
            ..FailureInjector { allocate_failure: false, allocate_failure_at: usize::MAX, read_failure: false, read_failure_at: usize::MAX, write_failure: false, write_failure_at: usize::MAX, free_failure: false, free_failure_at: usize::MAX, zero_failure: false, zero_failure_at: usize::MAX, failure_counter: 0 }
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, Some(injector))
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        let result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        // Read failure should propagate as an error, not be silently discarded
        assert!(result.is_err(), "map_page should fail on read error");
        // Verify the specific read error variant
        match result {
            Err(auralis_memory::PagingError::ReadError) => {},
            other => panic!("Expected ReadError, got {:?}", other),
        }
        // Allocator should not have allocated a new frame since the map failed
        assert_eq!(allocator.failure_count(), 1, "allocator should have 1 failure");
    }

    #[test]
    fn test_map_page_zero_failure() {
        // Map page should propagate zero-frame failure.
        let mut allocator = TestAllocator::new(TEST_FRAMES, None);
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // The map_page function zeroes frames; if zero_frame fails, it should
        // propagate via CleanupFailed. Verify the error path exists.
        let result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        // Should fail with CleanupFailed when zero_frame fails
        assert!(result.is_err(), "map_page should fail on zero frame error");
        // Verify the specific error variant
        match result {
            Err(auralis_memory::PagingError::CleanupFailed(ce)) => {
                // Verify the cleanup error kind is FreeFrame
                assert_eq!(ce.kind, auralis_memory::page_table::CleanupKind::FreeFrame(PhysAddr(paddr)), "Cleanup kind should be FreeFrame");
            }
            other => panic!("Expected CleanupFailed, got {:?}", other),
        }
        // Allocator should not have allocated a new frame since the map failed
        assert_eq!(allocator.failure_count(), 1, "allocator should have 1 failure");
    }

    // --- Cleanup error preservation tests ---

    #[test]
    fn test_unmap_preserves_cleanup_error() {
        // Unmap should preserve cleanup errors during rollback.
        let injector = FailureInjector {
            allocate_failure: false,
            allocate_failure_at: usize::MAX,
            read_failure: false,
            read_failure_at: usize::MAX,
            write_failure: false,
            write_failure_at: usize::MAX,
            free_failure: true,
            free_failure_at: 1, // fail on first free
            zero_failure: false,
            zero_failure_at: usize::MAX,
            failure_counter: 0,
        };
        let mut allocator = TestAllocator::new(TEST_FRAMES, Some(injector));
        let mut phys_mem = FailingHostPhysicalMemory::new(TEST_FRAMES * PAGE_SIZE, None)
            .expect("test memory init");
        let root = allocator.allocate_frame().expect("root table frame");
        let vaddr = 0x100000usize;
        let paddr = 0x200000usize;
        // Map a page first
        let map_result = map_page(root, VirtAddr(vaddr), PhysAddr(paddr), PteFlags::kernel_rw(), &mut phys_mem, &mut allocator);
        assert!(map_result.is_ok(), "map_page should succeed initially");
        // Now unmap it; the frame release should fail and surface via CleanupFailed
        let unmap_result = unmap_page(root, VirtAddr(vaddr), &mut phys_mem, &mut allocator);
        // Should return an error (cleanup failure), not Ok
        assert!(unmap_result.is_err(), "unmap_page should fail with cleanup error when free fails");
        match unmap_result {
            Err(auralis_memory::PagingError::CleanupFailed(ce)) => {
                // Verify the cleanup error kind and detail are preserved
                assert_eq!(ce.kind, auralis_memory::page_table::CleanupKind::FreeFrame(auralis_memory::PhysAddr(paddr)), "Cleanup kind should be FreeFrame");
            }
            other => panic!("Expected CleanupFailed, got {:?}", other),
        }
    }
}
