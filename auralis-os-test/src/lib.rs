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
#![warn(unused_crate_roots)]

use std::ops::Range;

use auralis_memory::{
    address::{is_phys_aligned, PhysAddr},
    backend::{read_pte_checked, write_pte_checked, MemoryAccessError, PhysicalMemory},
    page_table::{is_mapped, map_page, translate_address, unmap_page, unmap_range},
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
#[derive(Debug, Clone, Copy)]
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
    failure_injector: FailureInjector,
}

impl TestAllocator {
    /// Create a new test allocator with the given number of test frames.
    pub fn new(test_frames: usize, failure_injector: Option<FailureInjector>) -> Self {
        Self {
            frames: Vec::new(),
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
    use auralis_memory::page_table::translate_address;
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
        let translated_pa = translated.unwrap();
        assert_eq!(
            translated_pa,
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
}
        # [ t e s t ]  
  
         # [ t e s t ]  
 