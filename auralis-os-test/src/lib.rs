//! # Auralis OS Host Test Suite
//!
//! Host tests for the exact production frame allocator and four-level x86_64
//! paging algorithms exported by `auralis-memory`.
//!
//! This crate supplies only a `std`/`Vec`-based [`PhysicalMemory`] backend,
//! fixture builders, and a deterministic per-operation failure controller. It
//! contains no paging or allocation algorithm of its own: page-table traversal,
//! mapping, unmapping, reclamation, rollback, and address translation all run
//! the shared `auralis-memory` implementation directly.

// The plain library target only hosts the test harness; its helpers and test
// imports are exercised by `cargo test`/`cargo check --tests`, not by a
// non-test library consumer.
#![cfg_attr(not(test), allow(dead_code, unused_imports))]

use std::cell::RefCell;
use std::rc::Rc;

use auralis_memory::{
    address::{is_phys_aligned, PhysAddr, VirtAddr, MAX_PHYS_ADDR, PAGE_SIZE},
    backend::{MemoryAccessError, PhysicalMemory},
    frame_allocator::{FrameAllocator, FrameSource},
    memory_map::MemoryRegion,
    page_table::{
        is_mapped, map_page, map_range, translate_address, unmap_page, unmap_range, CleanupKind,
        PagingError, PagingErrorKind,
    },
    pte::{Pte, PteFlags, PTE_PAGE_SIZE},
    types::{pd_index, pdpt_index, pml4_index, pt_index, AllocError, MemoryType},
};

/// Number of frames in the host backing store and test allocator.
const TEST_FRAMES: usize = 64;

/// Page-size (PS) / 4 KiB PAT bit at bit 7.
const BIT7: usize = 1 << 7;
/// Huge-page PAT bit at bit 12.
const PAT_HUGE_BIT: usize = 1 << 12;

/// Standard 4 KiB fixture addresses with non-zero page offsets.
const VADDR_4K_PAGE: usize = 0x0000_0000_0040_1000;
const VADDR_4K_OFFSET: usize = 0x345;
const VADDR_4K: usize = VADDR_4K_PAGE + VADDR_4K_OFFSET;
const PADDR_4K_BASE: usize = 0x0000_0000_0030_0000;

/// Standard 2 MiB fixture addresses with a non-zero offset inside the page.
const VADDR_2M_OFFSET: usize = 0x0001_2345;
const VADDR_2M: usize = 0x0000_0040_0020_0000 + VADDR_2M_OFFSET;
const PADDR_2M_BASE: usize = 0x0000_0040_0000_0000;

/// Standard 1 GiB fixture addresses with a non-zero offset inside the page.
const VADDR_1G_OFFSET: usize = 0x1234_5000;
const VADDR_1G: usize = 0x0000_0010_0000_0000 + VADDR_1G_OFFSET;
const PADDR_1G_BASE: usize = 0x0000_0040_0000_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureOp {
    Allocate,
    Read,
    Write,
    Zero,
    Release,
}

#[derive(Debug, Clone)]
struct OperationFailure {
    fail_at: Option<usize>,
    attempts: usize,
    successes: usize,
    triggered: bool,
    successful_before_failure: Option<usize>,
}

impl OperationFailure {
    fn new() -> Self {
        Self {
            fail_at: None,
            attempts: 0,
            successes: 0,
            triggered: false,
            successful_before_failure: None,
        }
    }

    /// Count this attempt and report whether it is the configured failure.
    ///
    /// `fail_at == Some(0)` fails the first matching operation, `Some(1)`
    /// allows one success and fails the second, and so on. A configured
    /// failure fires once and records how many operations succeeded before it;
    /// later operations of the same kind succeed normally, which allows tests
    /// to exercise forward failure and later cleanup independently.
    fn attempt(&mut self) -> bool {
        let index = self.attempts;
        self.attempts += 1;
        if !self.triggered && self.fail_at == Some(index) {
            self.triggered = true;
            self.successful_before_failure = Some(self.successes);
            true
        } else {
            self.successes += 1;
            false
        }
    }
}

#[derive(Debug)]
struct FailureState {
    allocate: OperationFailure,
    read: OperationFailure,
    write: OperationFailure,
    zero: OperationFailure,
    release: OperationFailure,
    read_error: MemoryAccessError,
    write_error: MemoryAccessError,
    zero_error: MemoryAccessError,
    release_error: AllocError,
    last_failed: Option<FailureOp>,
    triggered_ops: Vec<FailureOp>,
}

impl FailureState {
    fn new() -> Self {
        Self {
            allocate: OperationFailure::new(),
            read: OperationFailure::new(),
            write: OperationFailure::new(),
            zero: OperationFailure::new(),
            release: OperationFailure::new(),
            // Distinct backend errors make it observable that production
            // propagates the exact failure from the responsible operation.
            read_error: MemoryAccessError::OutOfBounds,
            write_error: MemoryAccessError::Overflow,
            zero_error: MemoryAccessError::Unaligned,
            release_error: AllocError::OutOfBounds,
            last_failed: None,
            triggered_ops: Vec::new(),
        }
    }

    fn operation(&self, op: FailureOp) -> &OperationFailure {
        match op {
            FailureOp::Allocate => &self.allocate,
            FailureOp::Read => &self.read,
            FailureOp::Write => &self.write,
            FailureOp::Zero => &self.zero,
            FailureOp::Release => &self.release,
        }
    }

    fn operation_mut(&mut self, op: FailureOp) -> &mut OperationFailure {
        match op {
            FailureOp::Allocate => &mut self.allocate,
            FailureOp::Read => &mut self.read,
            FailureOp::Write => &mut self.write,
            FailureOp::Zero => &mut self.zero,
            FailureOp::Release => &mut self.release,
        }
    }

    fn reset_operations(&mut self) {
        self.allocate = OperationFailure::new();
        self.read = OperationFailure::new();
        self.write = OperationFailure::new();
        self.zero = OperationFailure::new();
        self.release = OperationFailure::new();
        self.last_failed = None;
        self.triggered_ops.clear();
    }
}

/// Deterministic, per-operation failure controller shared by the host memory
/// backend and host frame source.
#[derive(Debug, Clone)]
struct FailureController {
    state: Rc<RefCell<FailureState>>,
}

impl FailureController {
    fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(FailureState::new())),
        }
    }

    /// Clear all counters/triggers and arm the given operation failure indices.
    fn arm(&self, failures: &[(FailureOp, usize)]) {
        let mut state = self.state.borrow_mut();
        state.reset_operations();
        for &(op, index) in failures {
            state.operation_mut(op).fail_at = Some(index);
        }
    }

    fn attempt(&self, op: FailureOp) -> bool {
        let mut state = self.state.borrow_mut();
        let failed = state.operation_mut(op).attempt();
        if failed {
            state.last_failed = Some(op);
            state.triggered_ops.push(op);
        }
        failed
    }

    fn operation(&self, op: FailureOp) -> OperationFailure {
        self.state.borrow().operation(op).clone()
    }

    fn last_failed(&self) -> Option<FailureOp> {
        self.state.borrow().last_failed
    }

    fn triggered_ops(&self) -> Vec<FailureOp> {
        self.state.borrow().triggered_ops.clone()
    }

    fn read_error(&self) -> MemoryAccessError {
        self.state.borrow().read_error
    }

    fn write_error(&self) -> MemoryAccessError {
        self.state.borrow().write_error
    }

    fn zero_error(&self) -> MemoryAccessError {
        self.state.borrow().zero_error
    }

    fn release_error(&self) -> AllocError {
        self.state.borrow().release_error
    }
}

/// Host-only physical memory backed by a zero-initialized byte buffer.
///
/// Production paging code accesses this only through [`PhysicalMemory`].
/// Setup helpers write fixtures directly so fixture construction does not
/// consume controller operation counts.
#[derive(Debug)]
struct TestPhysicalMemory {
    bytes: Vec<u8>,
    controller: FailureController,
}

impl TestPhysicalMemory {
    fn new(controller: FailureController) -> Self {
        Self {
            bytes: vec![0u8; TEST_FRAMES * PAGE_SIZE],
            controller,
        }
    }

    fn raw_read_u64(&self, addr: usize) -> Result<u64, MemoryAccessError> {
        if addr % 8 != 0 {
            return Err(MemoryAccessError::Unaligned);
        }
        let end = addr.checked_add(8).ok_or(MemoryAccessError::Overflow)?;
        if end > self.bytes.len() {
            return Err(MemoryAccessError::OutOfBounds);
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.bytes[addr..end]);
        Ok(u64::from_le_bytes(bytes))
    }

    fn raw_write_u64(&mut self, addr: usize, value: u64) -> Result<(), MemoryAccessError> {
        if addr % 8 != 0 {
            return Err(MemoryAccessError::Unaligned);
        }
        let end = addr.checked_add(8).ok_or(MemoryAccessError::Overflow)?;
        if end > self.bytes.len() {
            return Err(MemoryAccessError::OutOfBounds);
        }
        self.bytes[addr..end].copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn setup_zero_frame(&mut self, frame: PhysAddr) {
        assert!(is_phys_aligned(frame), "table frame must be aligned");
        let start = frame.0;
        let end = start
            .checked_add(PAGE_SIZE)
            .expect("frame address overflow");
        assert!(
            end <= self.bytes.len(),
            "table frame {:#x} lies outside fixture backing store",
            frame.0
        );
        self.bytes[start..end].fill(0);
    }

    fn setup_write_entry(&mut self, table: PhysAddr, index: usize, entry: Pte) {
        assert!(is_phys_aligned(table), "table frame must be aligned");
        assert!(index < 512, "page-table index out of range");
        let addr = table.0 + index * 8;
        self.raw_write_u64(addr, entry.raw as u64)
            .expect("fixture entry write must stay in bounds");
    }

    fn setup_write_raw(&mut self, table: PhysAddr, index: usize, raw: usize) {
        self.setup_write_entry(table, index, Pte::from_raw(raw));
    }

    fn setup_read_raw(&self, table: PhysAddr, index: usize) -> usize {
        assert!(is_phys_aligned(table), "table frame must be aligned");
        assert!(index < 512, "page-table index out of range");
        self.raw_read_u64(table.0 + index * 8)
            .expect("fixture entry read must stay in bounds") as usize
    }

    fn count_nonzero_entries(&self, table: PhysAddr) -> usize {
        (0..512)
            .filter(|&index| self.setup_read_raw(table, index) != 0)
            .count()
    }
}

impl PhysicalMemory for TestPhysicalMemory {
    fn read_u64_phys(&self, addr: PhysAddr) -> Result<u64, MemoryAccessError> {
        if self.controller.attempt(FailureOp::Read) {
            return Err(self.controller.read_error());
        }
        self.raw_read_u64(addr.0)
    }

    fn write_u64_phys(&mut self, addr: PhysAddr, value: u64) -> Result<(), MemoryAccessError> {
        if self.controller.attempt(FailureOp::Write) {
            return Err(self.controller.write_error());
        }
        self.raw_write_u64(addr.0, value)
    }

    fn zero_frame(&mut self, frame: PhysAddr) -> Result<(), MemoryAccessError> {
        if self.controller.attempt(FailureOp::Zero) {
            return Err(self.controller.zero_error());
        }
        if !is_phys_aligned(frame) {
            return Err(MemoryAccessError::Unaligned);
        }
        let end = frame
            .0
            .checked_add(PAGE_SIZE)
            .ok_or(MemoryAccessError::Overflow)?;
        if end > self.bytes.len() {
            return Err(MemoryAccessError::OutOfBounds);
        }
        self.bytes[frame.0..end].fill(0);
        Ok(())
    }
}

/// Host frame source wrapping the production [`FrameAllocator`] with
/// deterministic failure injection. Ownership and allocation accounting live
/// in the production allocator; the wrapper only adds test-only fault control
/// and double-free observation.
#[derive(Debug)]
struct TestFrameAllocator {
    inner: FrameAllocator<1>,
    controller: FailureController,
    double_free_attempts: usize,
    invalid_allocate_at: Option<(usize, PhysAddr)>,
    allocate_calls: usize,
}

impl TestFrameAllocator {
    fn new(controller: FailureController) -> Self {
        Self {
            inner: FrameAllocator::new(TEST_FRAMES).expect("test allocator capacity fits"),
            controller,
            double_free_attempts: 0,
            invalid_allocate_at: None,
            allocate_calls: 0,
        }
    }

    /// Return `frame` on the zero-based wrapper allocation call `call_index`
    /// without consuming a production allocator frame. This exercises the
    /// production invalid-frame cleanup path with real allocator frees.
    fn inject_invalid_frame(&mut self, call_index: usize, frame: PhysAddr) {
        self.invalid_allocate_at = Some((call_index, frame));
    }

    /// Allocate a frame during fixture setup, bypassing injection counters.
    fn allocate_setup(&mut self) -> PhysAddr {
        self.inner
            .allocate_phys_frame()
            .expect("fixture frame capacity exhausted")
    }

    /// Number of frames currently owned (allocated by the production
    /// allocator's independent accounting).
    fn owned_count(&self) -> usize {
        self.inner.total_frame_count() - self.inner.free_frame_count()
    }

    /// Query the production allocator's allocation bit for a frame.
    fn is_owned(&self, frame: PhysAddr) -> bool {
        if !is_phys_aligned(frame) {
            return false;
        }
        let index = frame.0 / PAGE_SIZE;
        index < self.inner.total_frame_count() && self.inner.is_frame_allocated(index)
    }

    fn free_frame_count(&self) -> usize {
        self.inner.free_frame_count()
    }
}

impl FrameSource for TestFrameAllocator {
    fn allocate_phys_frame(&mut self) -> Option<PhysAddr> {
        let call_index = self.allocate_calls;
        self.allocate_calls += 1;
        if self.controller.attempt(FailureOp::Allocate) {
            return None;
        }
        if let Some((index, frame)) = self.invalid_allocate_at {
            if index == call_index {
                return Some(frame);
            }
        }
        self.inner.allocate_phys_frame()
    }

    fn free_phys_frame(&mut self, frame: PhysAddr) -> Result<(), AllocError> {
        if self.controller.attempt(FailureOp::Release) {
            return Err(self.controller.release_error());
        }
        let result = self.inner.free_phys_frame(frame);
        if result == Err(AllocError::DoubleFree) {
            self.double_free_attempts += 1;
        }
        result
    }
}

struct TestHarness {
    memory: TestPhysicalMemory,
    allocator: TestFrameAllocator,
    controller: FailureController,
    root: PhysAddr,
}

impl TestHarness {
    fn new() -> Self {
        let controller = FailureController::new();
        let mut memory = TestPhysicalMemory::new(controller.clone());
        let mut allocator = TestFrameAllocator::new(controller.clone());
        let root = allocator.allocate_setup();
        memory.setup_zero_frame(root);
        Self {
            memory,
            allocator,
            controller,
            root,
        }
    }

    fn allocate_table(&mut self) -> PhysAddr {
        let frame = self.allocator.allocate_setup();
        self.memory.setup_zero_frame(frame);
        frame
    }
}

fn link_flags() -> PteFlags {
    let mut flags = PteFlags::empty();
    flags.present = true;
    flags.writable = true;
    flags.user = true;
    flags
}

fn link_entry(frame: PhysAddr) -> Pte {
    Pte::from_phys(frame, link_flags()).expect("valid table frame for link")
}

fn leaf_flags() -> PteFlags {
    PteFlags::kernel_rw()
}

struct FourKibFixture {
    pdpt: PhysAddr,
    pd: PhysAddr,
    pt: PhysAddr,
}

fn setup_four_kib(
    harness: &mut TestHarness,
    vaddr: usize,
    paddr: usize,
    extra_bits: usize,
) -> FourKibFixture {
    let pdpt = harness.allocate_table();
    let pd = harness.allocate_table();
    let pt = harness.allocate_table();
    harness
        .memory
        .setup_write_entry(harness.root, pml4_index(vaddr), link_entry(pdpt));
    harness
        .memory
        .setup_write_entry(pdpt, pdpt_index(vaddr), link_entry(pd));
    harness
        .memory
        .setup_write_entry(pd, pd_index(vaddr), link_entry(pt));
    let leaf = Pte::from_phys(PhysAddr(paddr), leaf_flags()).expect("valid 4 KiB leaf base");
    harness
        .memory
        .setup_write_entry(pt, pt_index(vaddr), Pte::from_raw(leaf.raw | extra_bits));
    FourKibFixture { pdpt, pd, pt }
}

struct TwoMibFixture {
    pdpt: PhysAddr,
    pd: PhysAddr,
}

fn setup_two_mib(
    harness: &mut TestHarness,
    vaddr: usize,
    paddr_base: usize,
    extra_bits: usize,
) -> TwoMibFixture {
    assert_eq!(
        paddr_base & ((1 << 21) - 1),
        0,
        "2 MiB base must be aligned"
    );
    let pdpt = harness.allocate_table();
    let pd = harness.allocate_table();
    harness
        .memory
        .setup_write_entry(harness.root, pml4_index(vaddr), link_entry(pdpt));
    harness
        .memory
        .setup_write_entry(pdpt, pdpt_index(vaddr), link_entry(pd));
    let leaf = Pte::from_phys(PhysAddr(paddr_base), leaf_flags()).expect("valid 2 MiB leaf base");
    harness.memory.setup_write_entry(
        pd,
        pd_index(vaddr),
        Pte::from_raw(leaf.raw | PTE_PAGE_SIZE | extra_bits),
    );
    TwoMibFixture { pdpt, pd }
}

struct OneGibFixture {
    pdpt: PhysAddr,
}

fn setup_one_gib(
    harness: &mut TestHarness,
    vaddr: usize,
    paddr_base: usize,
    extra_bits: usize,
) -> OneGibFixture {
    assert_eq!(
        paddr_base & ((1 << 30) - 1),
        0,
        "1 GiB base must be aligned"
    );
    let pdpt = harness.allocate_table();
    harness
        .memory
        .setup_write_entry(harness.root, pml4_index(vaddr), link_entry(pdpt));
    let leaf = Pte::from_phys(PhysAddr(paddr_base), leaf_flags()).expect("valid 1 GiB leaf base");
    harness.memory.setup_write_entry(
        pdpt,
        pdpt_index(vaddr),
        Pte::from_raw(leaf.raw | PTE_PAGE_SIZE | extra_bits),
    );
    OneGibFixture { pdpt }
}

/// Rebuild a fresh complete 4 KiB hierarchy for each bit and verify the
/// baseline translates before toggling the reserved bit.
fn assert_4k_reserved_bit_rejected(bit: usize) {
    let mut harness = TestHarness::new();
    let fixture = setup_four_kib(&mut harness, VADDR_4K, PADDR_4K_BASE, 0);
    let expected = PADDR_4K_BASE + VADDR_4K_OFFSET;
    assert_eq!(
        translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
        Some(PhysAddr(expected)),
        "baseline 4 KiB translation failed for bit {bit}"
    );
    let pdpt_link = harness
        .memory
        .setup_read_raw(harness.root, pml4_index(VADDR_4K));
    let pd_link = harness
        .memory
        .setup_read_raw(fixture.pdpt, pdpt_index(VADDR_4K));
    let pt_link = harness
        .memory
        .setup_read_raw(fixture.pd, pd_index(VADDR_4K));
    let leaf = harness
        .memory
        .setup_read_raw(fixture.pt, pt_index(VADDR_4K));

    let mask = 1usize << bit;
    harness
        .memory
        .setup_write_raw(harness.root, pml4_index(VADDR_4K), pdpt_link | mask);
    assert_eq!(
        translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
        None,
        "4 KiB PML4 link reserved bit {bit} was not rejected"
    );
    harness
        .memory
        .setup_write_raw(harness.root, pml4_index(VADDR_4K), pdpt_link);
    harness
        .memory
        .setup_write_raw(fixture.pdpt, pdpt_index(VADDR_4K), pd_link | mask);
    assert_eq!(
        translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
        None,
        "4 KiB PDPT link reserved bit {bit} was not rejected"
    );
    harness
        .memory
        .setup_write_raw(fixture.pdpt, pdpt_index(VADDR_4K), pd_link);
    harness
        .memory
        .setup_write_raw(fixture.pd, pd_index(VADDR_4K), pt_link | mask);
    assert_eq!(
        translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
        None,
        "4 KiB PD link reserved bit {bit} was not rejected"
    );
    harness
        .memory
        .setup_write_raw(fixture.pd, pd_index(VADDR_4K), pt_link);
    harness
        .memory
        .setup_write_raw(fixture.pt, pt_index(VADDR_4K), leaf | mask);
    assert_eq!(
        translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
        None,
        "4 KiB leaf reserved bit {bit} was not rejected"
    );
}

fn assert_2m_reserved_bit_rejected(bit: usize) {
    let mut harness = TestHarness::new();
    let fixture = setup_two_mib(&mut harness, VADDR_2M, PADDR_2M_BASE, PAT_HUGE_BIT);
    let expected = PADDR_2M_BASE + VADDR_2M_OFFSET;
    assert_eq!(
        translate_address(harness.root, VirtAddr(VADDR_2M), &harness.memory),
        Some(PhysAddr(expected)),
        "baseline 2 MiB translation failed for bit {bit}"
    );
    let huge = harness
        .memory
        .setup_read_raw(fixture.pd, pd_index(VADDR_2M));

    let mask = 1usize << bit;
    // Bits 13..20 are reserved only in the 2 MiB huge PDE; in PML4/PDPT
    // link entries they are valid physical-address bits. High reserved bits
    // 52..62 are reserved in every entry.
    if bit >= 52 {
        let pdpt_link = harness
            .memory
            .setup_read_raw(harness.root, pml4_index(VADDR_2M));
        let pd_link = harness
            .memory
            .setup_read_raw(fixture.pdpt, pdpt_index(VADDR_2M));
        harness
            .memory
            .setup_write_raw(harness.root, pml4_index(VADDR_2M), pdpt_link | mask);
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_2M), &harness.memory),
            None,
            "2 MiB PML4 link reserved bit {bit} was not rejected"
        );
        harness
            .memory
            .setup_write_raw(harness.root, pml4_index(VADDR_2M), pdpt_link);
        harness
            .memory
            .setup_write_raw(fixture.pdpt, pdpt_index(VADDR_2M), pd_link | mask);
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_2M), &harness.memory),
            None,
            "2 MiB PDPT link reserved bit {bit} was not rejected"
        );
        harness
            .memory
            .setup_write_raw(fixture.pdpt, pdpt_index(VADDR_2M), pd_link);
    }
    harness
        .memory
        .setup_write_raw(fixture.pd, pd_index(VADDR_2M), huge | mask);
    assert_eq!(
        translate_address(harness.root, VirtAddr(VADDR_2M), &harness.memory),
        None,
        "2 MiB huge PDE reserved bit {bit} was not rejected"
    );
}

fn assert_1g_reserved_bit_rejected(bit: usize) {
    let mut harness = TestHarness::new();
    let fixture = setup_one_gib(&mut harness, VADDR_1G, PADDR_1G_BASE, PAT_HUGE_BIT);
    let expected = PADDR_1G_BASE + VADDR_1G_OFFSET;
    assert_eq!(
        translate_address(harness.root, VirtAddr(VADDR_1G), &harness.memory),
        Some(PhysAddr(expected)),
        "baseline 1 GiB translation failed for bit {bit}"
    );
    let huge = harness
        .memory
        .setup_read_raw(fixture.pdpt, pdpt_index(VADDR_1G));

    let mask = 1usize << bit;
    // Bits 13..29 are reserved only in the 1 GiB huge PDPTE; in the PML4
    // link entry they are valid physical-address bits. High reserved bits
    // 52..62 are reserved in every entry.
    if bit >= 52 {
        let pdpt_link = harness
            .memory
            .setup_read_raw(harness.root, pml4_index(VADDR_1G));
        harness
            .memory
            .setup_write_raw(harness.root, pml4_index(VADDR_1G), pdpt_link | mask);
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_1G), &harness.memory),
            None,
            "1 GiB PML4 link reserved bit {bit} was not rejected"
        );
        harness
            .memory
            .setup_write_raw(harness.root, pml4_index(VADDR_1G), pdpt_link);
    }
    harness
        .memory
        .setup_write_raw(fixture.pdpt, pdpt_index(VADDR_1G), huge | mask);
    assert_eq!(
        translate_address(harness.root, VirtAddr(VADDR_1G), &harness.memory),
        None,
        "1 GiB huge PDPTE reserved bit {bit} was not rejected"
    );
}

#[cfg(test)]
mod boot_tests;

mod tests {
    use super::*;

    // --- Translation and page-size/PAT/reserved-bit tests ---

    #[test]
    fn translate_four_kib_hierarchy_and_pat_bit7() {
        let mut harness = TestHarness::new();
        let fixture = setup_four_kib(&mut harness, VADDR_4K, PADDR_4K_BASE, 0);
        let expected = PhysAddr(PADDR_4K_BASE + VADDR_4K_OFFSET);

        let baseline = translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory);
        assert_eq!(baseline, Some(expected));
        assert!(is_mapped(harness.root, VirtAddr(VADDR_4K), &harness.memory));

        let raw = harness
            .memory
            .setup_read_raw(fixture.pt, pt_index(VADDR_4K));
        assert_eq!(raw & BIT7, 0, "baseline leaf must not have bit 7 set");
        harness
            .memory
            .setup_write_raw(fixture.pt, pt_index(VADDR_4K), raw | BIT7);

        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(expected),
            "4 KiB leaf bit 7 is PAT and must not change the physical address"
        );
    }

    #[test]
    fn translate_two_mib_huge_hierarchy_and_pat_bit12() {
        let mut harness = TestHarness::new();
        let fixture = setup_two_mib(&mut harness, VADDR_2M, PADDR_2M_BASE, 0);
        let expected = PhysAddr(PADDR_2M_BASE + VADDR_2M_OFFSET);

        let baseline = translate_address(harness.root, VirtAddr(VADDR_2M), &harness.memory);
        assert_eq!(baseline, Some(expected));

        let raw = harness
            .memory
            .setup_read_raw(fixture.pd, pd_index(VADDR_2M));
        assert_ne!(raw & PTE_PAGE_SIZE, 0, "2 MiB PDE must have PS=1");
        assert_eq!(raw & PAT_HUGE_BIT, 0, "baseline PDE must not have PAT set");
        harness
            .memory
            .setup_write_raw(fixture.pd, pd_index(VADDR_2M), raw | PAT_HUGE_BIT);

        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_2M), &harness.memory),
            Some(expected),
            "2 MiB bit 12 is PAT and must not alter the physical address"
        );
    }

    #[test]
    fn translate_one_gib_huge_hierarchy_and_pat_bit12() {
        let mut harness = TestHarness::new();
        let fixture = setup_one_gib(&mut harness, VADDR_1G, PADDR_1G_BASE, 0);
        let expected = PhysAddr(PADDR_1G_BASE + VADDR_1G_OFFSET);

        let baseline = translate_address(harness.root, VirtAddr(VADDR_1G), &harness.memory);
        assert_eq!(baseline, Some(expected));

        let raw = harness
            .memory
            .setup_read_raw(fixture.pdpt, pdpt_index(VADDR_1G));
        assert_ne!(raw & PTE_PAGE_SIZE, 0, "1 GiB PDPTE must have PS=1");
        assert_eq!(
            raw & PAT_HUGE_BIT,
            0,
            "baseline PDPTE must not have PAT set"
        );
        harness
            .memory
            .setup_write_raw(fixture.pdpt, pdpt_index(VADDR_1G), raw | PAT_HUGE_BIT);

        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_1G), &harness.memory),
            Some(expected),
            "1 GiB bit 12 is PAT and must not alter the physical address"
        );
    }

    #[test]
    fn translate_accepts_nx_and_high_physical_bits_within_52_bits() {
        assert_eq!(MAX_PHYS_ADDR, 1usize << 52);
        let mut harness = TestHarness::new();
        let highest_page = MAX_PHYS_ADDR - PAGE_SIZE;
        let fixture = setup_four_kib(&mut harness, VADDR_4K, highest_page, 0);
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(PhysAddr(highest_page + VADDR_4K_OFFSET))
        );

        // Bit 51 is a valid physical-address bit.
        let raw = harness
            .memory
            .setup_read_raw(fixture.pt, pt_index(VADDR_4K));
        assert_ne!(raw & (1usize << 51), 0);

        // NX (bit 63) is allowed on the leaf and on every link entry.
        let nx = 1usize << 63;
        assert_ne!(raw & nx, 0);
        for (table, index) in [
            (harness.root, pml4_index(VADDR_4K)),
            (fixture.pdpt, pdpt_index(VADDR_4K)),
            (fixture.pd, pd_index(VADDR_4K)),
        ] {
            let link = harness.memory.setup_read_raw(table, index);
            harness.memory.setup_write_raw(table, index, link | nx);
        }
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(PhysAddr(highest_page + VADDR_4K_OFFSET))
        );
    }

    #[test]
    fn translate_rejects_2mib_reserved_bits_13_through_20_individually() {
        for bit in 13..=20 {
            assert_2m_reserved_bit_rejected(bit);
        }
    }

    #[test]
    fn translate_rejects_1gib_reserved_bits_13_through_29_individually() {
        for bit in 13..=29 {
            assert_1g_reserved_bit_rejected(bit);
        }
    }

    #[test]
    fn translate_rejects_high_reserved_bits_52_through_62_everywhere() {
        for bit in 52..=62 {
            assert_4k_reserved_bit_rejected(bit);
            assert_2m_reserved_bit_rejected(bit);
            assert_1g_reserved_bit_rejected(bit);
        }
    }

    #[test]
    fn translate_rejects_invalid_roots_noncanonical_and_unmapped_addresses() {
        let harness = TestHarness::new();
        let unmapped = VirtAddr(VADDR_4K);
        assert_eq!(
            translate_address(harness.root, unmapped, &harness.memory),
            None
        );
        assert_eq!(
            translate_address(PhysAddr(0x1001), unmapped, &harness.memory),
            None
        );
        assert_eq!(
            translate_address(PhysAddr(MAX_PHYS_ADDR), unmapped, &harness.memory),
            None
        );
        for noncanonical in [
            0x0000_8000_0000_0000usize,
            0x0000_ffff_ffff_f000usize,
            0xffff_0000_0000_0000usize,
        ] {
            assert!(!auralis_memory::is_canonical_vaddr(noncanonical));
            assert_eq!(
                translate_address(harness.root, VirtAddr(noncanonical), &harness.memory),
                None
            );
        }
    }

    #[test]
    fn translate_rejects_pml4_huge_and_4kib_non_present_entries() {
        let mut harness = TestHarness::new();
        let target = 0x0000_0000_0020_0000usize;
        let bad_pml4 = Pte::from_phys(PhysAddr(0x200000), leaf_flags())
            .unwrap()
            .raw
            | PTE_PAGE_SIZE;
        harness
            .memory
            .setup_write_raw(harness.root, pml4_index(target), bad_pml4);
        assert_eq!(
            translate_address(harness.root, VirtAddr(target), &harness.memory),
            None
        );

        let mut harness = TestHarness::new();
        let fixture = setup_four_kib(&mut harness, VADDR_4K, PADDR_4K_BASE, 0);
        let raw = harness
            .memory
            .setup_read_raw(fixture.pt, pt_index(VADDR_4K));
        harness
            .memory
            .setup_write_raw(fixture.pt, pt_index(VADDR_4K), raw & !1);
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            None
        );
    }

    // --- Shared test helpers ---

    fn walk_mapped_4k(
        harness: &TestHarness,
        vaddr: usize,
    ) -> (PhysAddr, PhysAddr, PhysAddr, usize) {
        let pml4_raw = harness
            .memory
            .setup_read_raw(harness.root, pml4_index(vaddr));
        let pml4 = Pte::from_raw(pml4_raw);
        assert!(pml4.is_present(), "PML4 entry not present");
        let pdpt = pml4.phys_addr();
        assert!(pml4_raw & PTE_PAGE_SIZE == 0, "PML4 entry must not be huge");

        let pdpt_raw = harness.memory.setup_read_raw(pdpt, pdpt_index(vaddr));
        let pdpt_pte = Pte::from_raw(pdpt_raw);
        assert!(pdpt_pte.is_present(), "PDPT entry not present");
        assert!(pdpt_raw & PTE_PAGE_SIZE == 0, "PDPT entry must not be huge");
        let pd = pdpt_pte.phys_addr();

        let pd_raw = harness.memory.setup_read_raw(pd, pd_index(vaddr));
        let pd_pte = Pte::from_raw(pd_raw);
        assert!(pd_pte.is_present(), "PD entry not present");
        assert!(pd_raw & PTE_PAGE_SIZE == 0, "PD entry must not be huge");
        let pt = pd_pte.phys_addr();

        let leaf_raw = harness.memory.setup_read_raw(pt, pt_index(vaddr));
        assert!(
            Pte::from_raw(leaf_raw).is_present(),
            "PT leaf entry not present"
        );
        (pdpt, pd, pt, leaf_raw)
    }

    fn map_test_page(harness: &mut TestHarness, vaddr: usize, paddr: usize) {
        harness.controller.arm(&[]);
        let result = map_page(
            harness.root,
            VirtAddr(vaddr),
            PhysAddr(paddr),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Ok(()), "map_page setup failed for {vaddr:#x}");
    }

    fn map_test_range(harness: &mut TestHarness, vaddr: usize, paddr: usize, size: usize) {
        harness.controller.arm(&[]);
        let result = map_range(
            harness.root,
            VirtAddr(vaddr),
            PhysAddr(paddr),
            size,
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Ok(()), "map_range setup failed for {vaddr:#x}");
    }

    fn assert_all_operations_untouched(controller: &FailureController) {
        for op in [
            FailureOp::Allocate,
            FailureOp::Read,
            FailureOp::Write,
            FailureOp::Zero,
            FailureOp::Release,
        ] {
            let state = controller.operation(op);
            assert_eq!(state.attempts, 0, "{op:?} attempts");
            assert_eq!(state.successes, 0, "{op:?} successes");
            assert!(!state.triggered, "{op:?} unexpectedly triggered");
            assert_eq!(state.successful_before_failure, None, "{op:?}");
        }
        assert_eq!(controller.last_failed(), None);
        assert!(controller.triggered_ops().is_empty());
    }

    fn assert_rejected_map_range(
        harness: &mut TestHarness,
        root: PhysAddr,
        vaddr: usize,
        paddr: usize,
        size: usize,
        flags: PteFlags,
        expected: PagingError,
    ) {
        harness.controller.arm(&[]);
        let owned_before = harness.allocator.owned_count();
        let free_before = harness.allocator.free_frame_count();
        let result = map_range(
            root,
            VirtAddr(vaddr),
            PhysAddr(paddr),
            size,
            flags,
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Err(expected));
        assert_eq!(harness.allocator.owned_count(), owned_before);
        assert_eq!(harness.allocator.free_frame_count(), free_before);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        assert_all_operations_untouched(&harness.controller);
    }

    fn assert_rejected_unmap_range(
        harness: &mut TestHarness,
        root: PhysAddr,
        vaddr: usize,
        size: usize,
        expected: PagingError,
    ) {
        harness.controller.arm(&[]);
        let owned_before = harness.allocator.owned_count();
        let free_before = harness.allocator.free_frame_count();
        let result = unmap_range(
            root,
            VirtAddr(vaddr),
            size,
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Err(expected));
        assert_eq!(harness.allocator.owned_count(), owned_before);
        assert_eq!(harness.allocator.free_frame_count(), free_before);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        assert_all_operations_untouched(&harness.controller);
    }

    // --- Deterministic failure controller ---

    #[test]
    fn failure_controller_tracks_independent_operations_and_exact_indices() {
        let controller = FailureController::new();
        let mut memory = TestPhysicalMemory::new(controller.clone());
        let mut allocator = TestFrameAllocator::new(controller.clone());

        // Read: allow one success, fail the second, then recover.
        controller.arm(&[(FailureOp::Read, 1)]);
        let addr = PhysAddr(0);
        assert_eq!(memory.read_u64_phys(addr), Ok(0));
        assert_eq!(memory.read_u64_phys(addr), Err(controller.read_error()));
        assert_eq!(memory.read_u64_phys(addr), Ok(0));
        let read = controller.operation(FailureOp::Read);
        assert_eq!(read.fail_at, Some(1));
        assert_eq!(read.attempts, 3);
        assert_eq!(read.successes, 2);
        assert!(read.triggered);
        assert_eq!(read.successful_before_failure, Some(1));
        assert_eq!(controller.last_failed(), Some(FailureOp::Read));
        assert_eq!(controller.triggered_ops(), vec![FailureOp::Read]);
        // Independent operation counters were not touched.
        assert_eq!(controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(controller.operation(FailureOp::Allocate).attempts, 0);
        assert_eq!(controller.operation(FailureOp::Zero).attempts, 0);
        assert_eq!(controller.operation(FailureOp::Release).attempts, 0);

        // Write: index 2 allows two successes then fails the third.
        controller.arm(&[(FailureOp::Write, 2)]);
        assert_eq!(memory.write_u64_phys(PhysAddr(8), 1), Ok(()));
        assert_eq!(memory.write_u64_phys(PhysAddr(16), 2), Ok(()));
        assert_eq!(
            memory.write_u64_phys(PhysAddr(24), 3),
            Err(controller.write_error())
        );
        assert_eq!(memory.write_u64_phys(PhysAddr(32), 4), Ok(()));
        let write = controller.operation(FailureOp::Write);
        assert_eq!(write.fail_at, Some(2));
        assert_eq!(write.attempts, 4);
        assert_eq!(write.successes, 3);
        assert!(write.triggered);
        assert_eq!(write.successful_before_failure, Some(2));
        assert_eq!(controller.operation(FailureOp::Read).attempts, 0);

        // Zero: index 0 fails the first attempt with its distinct error.
        controller.arm(&[(FailureOp::Zero, 0)]);
        assert_eq!(memory.zero_frame(PhysAddr(0)), Err(controller.zero_error()));
        assert_eq!(memory.zero_frame(PhysAddr(0)), Ok(()));
        let zero = controller.operation(FailureOp::Zero);
        assert_eq!(zero.attempts, 2);
        assert_eq!(zero.successes, 1);
        assert!(zero.triggered);
        assert_eq!(zero.successful_before_failure, Some(0));

        // Allocate: index 1 allows one allocation then fails the second.
        controller.arm(&[(FailureOp::Allocate, 1)]);
        let first = allocator.allocate_phys_frame().expect("first allocation");
        assert!(allocator.is_owned(first));
        assert_eq!(allocator.allocate_phys_frame(), None);
        let third = allocator
            .allocate_phys_frame()
            .expect("recovered allocation");
        assert!(allocator.is_owned(third));
        let allocate = controller.operation(FailureOp::Allocate);
        assert_eq!(allocate.fail_at, Some(1));
        assert_eq!(allocate.attempts, 3);
        assert_eq!(allocate.successes, 2);
        assert!(allocate.triggered);
        assert_eq!(allocate.successful_before_failure, Some(1));

        // Release: index 1 allows one free then fails the second.
        let mut release_allocator = TestFrameAllocator::new(controller.clone());
        let f0 = release_allocator.allocate_setup();
        let f1 = release_allocator.allocate_setup();
        let f2 = release_allocator.allocate_setup();
        controller.arm(&[(FailureOp::Release, 1)]);
        assert_eq!(release_allocator.free_phys_frame(f0), Ok(()));
        assert_eq!(
            release_allocator.free_phys_frame(f1),
            Err(controller.release_error())
        );
        assert_eq!(release_allocator.free_phys_frame(f2), Ok(()));
        let release = controller.operation(FailureOp::Release);
        assert_eq!(release.fail_at, Some(1));
        assert_eq!(release.attempts, 3);
        assert_eq!(release.successes, 2);
        assert!(release.triggered);
        assert_eq!(release.successful_before_failure, Some(1));
        assert!(release_allocator.is_owned(f1));
        assert!(!release_allocator.is_owned(f0));
        assert!(!release_allocator.is_owned(f2));
        assert_eq!(release_allocator.owned_count(), 1);
        assert_eq!(release_allocator.double_free_attempts, 0);
    }

    // --- map_page ---

    #[test]
    fn map_page_builds_real_four_level_hierarchy() {
        let mut harness = TestHarness::new();
        harness.controller.arm(&[]);
        let result = map_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            PhysAddr(PADDR_4K_BASE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Ok(()));

        let (pdpt, pd, pt, leaf_raw) = walk_mapped_4k(&harness, VADDR_4K_PAGE);
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE)),
            link_entry(pdpt).raw,
            "root entry must link PDPT frame in PML4 slot"
        );
        assert_eq!(
            harness
                .memory
                .setup_read_raw(pdpt, pdpt_index(VADDR_4K_PAGE)),
            link_entry(pd).raw,
            "PDPT entry must link PD frame in PDPT slot"
        );
        assert_eq!(
            harness.memory.setup_read_raw(pd, pd_index(VADDR_4K_PAGE)),
            link_entry(pt).raw,
            "PD entry must link PT frame in PD slot"
        );
        assert_eq!(
            leaf_raw,
            Pte::from_phys(PhysAddr(PADDR_4K_BASE), leaf_flags())
                .unwrap()
                .raw,
            "leaf must be stored in the PT, not a parent frame"
        );
        for table in [harness.root, pdpt, pd, pt] {
            assert_eq!(
                harness.memory.count_nonzero_entries(table),
                1,
                "wrong entries written into table frame {:#x}",
                table.0
            );
        }
        assert_eq!(harness.allocator.owned_count(), 4);
        assert!(harness.allocator.is_owned(harness.root));
        assert!(harness.allocator.is_owned(pdpt));
        assert!(harness.allocator.is_owned(pd));
        assert!(harness.allocator.is_owned(pt));
        assert_eq!(harness.allocator.double_free_attempts, 0);

        // Fresh chain: one PML4 read, three frames allocated/zeroed, four
        // writes (leaf, two internal links, one root publication link).
        assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 1);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            3
        );
        assert_eq!(harness.controller.operation(FailureOp::Zero).attempts, 3);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 4);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert!(harness.controller.triggered_ops().is_empty());

        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(PhysAddr(PADDR_4K_BASE + VADDR_4K_OFFSET))
        );
        assert!(is_mapped(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            &harness.memory
        ));
    }

    #[test]
    fn map_page_reuses_existing_tables_without_allocating() {
        let mut harness = TestHarness::new();
        map_test_page(&mut harness, VADDR_4K_PAGE, PADDR_4K_BASE);
        let (pdpt, pd, pt, _) = walk_mapped_4k(&harness, VADDR_4K_PAGE);
        assert_eq!(harness.allocator.owned_count(), 4);

        harness.controller.arm(&[]);
        let second_vaddr = VADDR_4K_PAGE + PAGE_SIZE;
        let second_paddr = PADDR_4K_BASE + PAGE_SIZE;
        let result = map_page(
            harness.root,
            VirtAddr(second_vaddr),
            PhysAddr(second_paddr),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Ok(()));

        assert_eq!(harness.allocator.owned_count(), 4);
        assert_eq!(harness.memory.count_nonzero_entries(pt), 2);
        assert_eq!(harness.memory.count_nonzero_entries(pd), 1);
        assert_eq!(
            walk_mapped_4k(&harness, second_vaddr).0,
            pdpt,
            "existing hierarchy must be reused"
        );
        assert_eq!(walk_mapped_4k(&harness, second_vaddr).1, pd);
        assert_eq!(walk_mapped_4k(&harness, second_vaddr).2, pt);
        assert_eq!(
            harness.controller.operation(FailureOp::Read).attempts,
            4,
            "three link reads plus the existing leaf check"
        );
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 1);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            0
        );
        assert_eq!(harness.controller.operation(FailureOp::Zero).attempts, 0);

        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(PhysAddr(PADDR_4K_BASE + VADDR_4K_OFFSET))
        );
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(second_vaddr + VADDR_4K_OFFSET),
                &harness.memory
            ),
            Some(PhysAddr(second_paddr + VADDR_4K_OFFSET))
        );
    }

    #[test]
    fn map_page_rejects_invalid_inputs_without_side_effects() {
        let mut harness = TestHarness::new();
        let root_before = harness
            .memory
            .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE));

        let mut not_present = leaf_flags();
        not_present.present = false;
        let mut write_execute = leaf_flags();
        write_execute.nx = false;

        let cases: &[(PhysAddr, usize, usize, PteFlags, PagingError)] = &[
            (
                PhysAddr(0x1001),
                VADDR_4K_PAGE,
                PADDR_4K_BASE,
                leaf_flags(),
                PagingError::InvalidRoot,
            ),
            (
                PhysAddr(MAX_PHYS_ADDR),
                VADDR_4K_PAGE,
                PADDR_4K_BASE,
                leaf_flags(),
                PagingError::InvalidRoot,
            ),
            (
                harness.root,
                VADDR_4K_PAGE + 1,
                PADDR_4K_BASE,
                leaf_flags(),
                PagingError::MisalignedAddress,
            ),
            (
                harness.root,
                0x0000_8000_0000_0000,
                PADDR_4K_BASE,
                leaf_flags(),
                PagingError::NonCanonicalAddress,
            ),
            (
                harness.root,
                VADDR_4K_PAGE,
                PADDR_4K_BASE + 1,
                leaf_flags(),
                PagingError::MisalignedAddress,
            ),
            (
                harness.root,
                VADDR_4K_PAGE,
                MAX_PHYS_ADDR,
                leaf_flags(),
                PagingError::PhysicalAddressOutOfRange,
            ),
            (
                harness.root,
                VADDR_4K_PAGE,
                PADDR_4K_BASE,
                not_present,
                PagingError::InvalidFlags,
            ),
            (
                harness.root,
                VADDR_4K_PAGE,
                PADDR_4K_BASE,
                write_execute,
                PagingError::WriteExecuteConflict,
            ),
        ];

        for case in cases {
            let (root, vaddr, paddr, flags, expected) =
                (case.0, case.1, case.2, case.3, case.4.clone());
            harness.controller.arm(&[]);
            let owned_before = harness.allocator.owned_count();
            let result = map_page(
                root,
                VirtAddr(vaddr),
                PhysAddr(paddr),
                flags,
                &mut harness.memory,
                &mut harness.allocator,
            );
            assert_eq!(result, Err(expected), "case vaddr={vaddr:#x}");
            assert_eq!(harness.allocator.owned_count(), owned_before);
            assert_eq!(
                harness
                    .memory
                    .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE)),
                root_before
            );
            assert_all_operations_untouched(&harness.controller);
        }
    }

    #[test]
    fn map_page_rejects_already_mapped_and_huge_intermediates() {
        let mut harness = TestHarness::new();
        map_test_page(&mut harness, VADDR_4K_PAGE, PADDR_4K_BASE);
        let (_, _, pt, leaf_before) = walk_mapped_4k(&harness, VADDR_4K_PAGE);

        harness.controller.arm(&[]);
        let result = map_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            PhysAddr(PADDR_4K_BASE + PAGE_SIZE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Err(PagingError::AlreadyMapped));
        assert_eq!(
            harness.memory.setup_read_raw(pt, pt_index(VADDR_4K_PAGE)),
            leaf_before
        );
        assert_eq!(harness.allocator.owned_count(), 4);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            0
        );

        // 2 MiB huge PDE blocks 4 KiB map_page for any page in its range.
        let mut huge2m = TestHarness::new();
        setup_two_mib(&mut huge2m, VADDR_2M, PADDR_2M_BASE, 0);
        let huge_owned = huge2m.allocator.owned_count();
        huge2m.controller.arm(&[]);
        let huge2m_page = VADDR_2M & !(PAGE_SIZE - 1);
        let result = map_page(
            huge2m.root,
            VirtAddr(huge2m_page + PAGE_SIZE),
            PhysAddr(0x1000),
            leaf_flags(),
            &mut huge2m.memory,
            &mut huge2m.allocator,
        );
        assert_eq!(result, Err(PagingError::UnexpectedHugePage));
        assert_eq!(huge2m.allocator.owned_count(), huge_owned);
        assert_eq!(huge2m.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(
            translate_address(huge2m.root, VirtAddr(VADDR_2M), &huge2m.memory),
            Some(PhysAddr(PADDR_2M_BASE + VADDR_2M_OFFSET))
        );

        // 1 GiB huge PDPTE blocks 4 KiB map_page for any page in its range.
        let mut huge1g = TestHarness::new();
        setup_one_gib(&mut huge1g, VADDR_1G, PADDR_1G_BASE, 0);
        let huge1g_owned = huge1g.allocator.owned_count();
        huge1g.controller.arm(&[]);
        let huge1g_page = VADDR_1G & !(PAGE_SIZE - 1);
        let result = map_page(
            huge1g.root,
            VirtAddr(huge1g_page + PAGE_SIZE),
            PhysAddr(0x1000),
            leaf_flags(),
            &mut huge1g.memory,
            &mut huge1g.allocator,
        );
        assert_eq!(result, Err(PagingError::UnexpectedHugePage));
        assert_eq!(huge1g.allocator.owned_count(), huge1g_owned);
        assert_eq!(huge1g.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(
            translate_address(huge1g.root, VirtAddr(VADDR_1G), &huge1g.memory),
            Some(PhysAddr(PADDR_1G_BASE + VADDR_1G_OFFSET))
        );
    }

    // --- map_page failure cleanup ---

    #[test]
    fn map_page_read_failure_propagates_exact_backend_error() {
        let mut harness = TestHarness::new();
        harness.controller.arm(&[(FailureOp::Read, 0)]);
        let result = map_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            PhysAddr(PADDR_4K_BASE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(
            result,
            Err(PagingError::Backend(harness.controller.read_error()))
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        assert_all_other_operations_untouched(&harness.controller, FailureOp::Read);
        let read = harness.controller.operation(FailureOp::Read);
        assert_eq!(read.attempts, 1);
        assert_eq!(read.successes, 0);
        assert!(read.triggered);
        assert_eq!(read.successful_before_failure, Some(0));
        assert_eq!(harness.controller.last_failed(), Some(FailureOp::Read));
        assert_eq!(harness.controller.triggered_ops(), vec![FailureOp::Read]);

        // Read failure on the second traversal read, with prior reads
        // succeeding, propagates the same exact backend error.
        let mut harness = TestHarness::new();
        setup_four_kib(&mut harness, VADDR_4K, PADDR_4K_BASE, 0);
        let owned = harness.allocator.owned_count();
        let other_vaddr = (VADDR_4K_PAGE + 0x4000_0000) & !(PAGE_SIZE - 1);
        harness.controller.arm(&[(FailureOp::Read, 1)]);
        let result = map_page(
            harness.root,
            VirtAddr(other_vaddr),
            PhysAddr(PADDR_4K_BASE + PAGE_SIZE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(
            result,
            Err(PagingError::Backend(harness.controller.read_error()))
        );
        assert_eq!(harness.allocator.owned_count(), owned);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        let read = harness.controller.operation(FailureOp::Read);
        assert_eq!(read.attempts, 2);
        assert_eq!(read.successes, 1);
        assert!(read.triggered);
        assert_eq!(read.successful_before_failure, Some(1));
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            0
        );
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(PhysAddr(PADDR_4K_BASE + VADDR_4K_OFFSET)),
            "existing mapping must remain intact"
        );
    }

    fn assert_all_other_operations_untouched(
        controller: &FailureController,
        expected_triggered: FailureOp,
    ) {
        for op in [
            FailureOp::Allocate,
            FailureOp::Read,
            FailureOp::Write,
            FailureOp::Zero,
            FailureOp::Release,
        ] {
            if op == expected_triggered {
                continue;
            }
            let state = controller.operation(op);
            assert_eq!(state.attempts, 0, "{op:?} attempts");
            assert!(!state.triggered, "{op:?} unexpectedly triggered");
        }
    }

    #[test]
    fn map_page_allocation_failure_rolls_back_new_frames() {
        // Fail the third allocation after two frames were already allocated
        // and zeroed. Both must be freed and no chain may be published.
        let mut harness = TestHarness::new();
        harness.controller.arm(&[(FailureOp::Allocate, 2)]);
        let result = map_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            PhysAddr(PADDR_4K_BASE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Err(PagingError::FrameAllocationFailed));
        assert_eq!(harness.allocator.owned_count(), 1);
        assert!(harness.allocator.is_owned(harness.root));
        assert_eq!(harness.allocator.free_frame_count(), TEST_FRAMES - 1);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE)),
            0,
            "root must not link any partially constructed chain"
        );
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K_PAGE), &harness.memory),
            None
        );

        let allocate = harness.controller.operation(FailureOp::Allocate);
        assert_eq!(allocate.fail_at, Some(2));
        assert_eq!(allocate.attempts, 3);
        assert_eq!(allocate.successes, 2);
        assert!(allocate.triggered);
        assert_eq!(allocate.successful_before_failure, Some(2));
        let zero = harness.controller.operation(FailureOp::Zero);
        assert_eq!(zero.attempts, 2);
        assert_eq!(zero.successes, 2);
        assert!(!zero.triggered);
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 2);
        assert_eq!(release.successes, 2);
        assert!(!release.triggered);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(harness.controller.last_failed(), Some(FailureOp::Allocate));
        assert_eq!(
            harness.controller.triggered_ops(),
            vec![FailureOp::Allocate]
        );

        // Fail the first allocation: nothing to release.
        let mut harness = TestHarness::new();
        harness.controller.arm(&[(FailureOp::Allocate, 0)]);
        let result = map_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            PhysAddr(PADDR_4K_BASE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Err(PagingError::FrameAllocationFailed));
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            1
        );
        assert_eq!(harness.controller.operation(FailureOp::Zero).attempts, 0);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    #[test]
    fn map_page_zero_failure_cleans_up_and_preserves_cleanup_failure() {
        // Zero failure on the second frame; cleanup releases the failed frame
        // and the previously allocated frame without error.
        let mut harness = TestHarness::new();
        harness.controller.arm(&[(FailureOp::Zero, 1)]);
        let result = map_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            PhysAddr(PADDR_4K_BASE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(
            result,
            Err(PagingError::Backend(harness.controller.zero_error()))
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE)),
            0
        );
        let zero = harness.controller.operation(FailureOp::Zero);
        assert_eq!(zero.attempts, 2);
        assert_eq!(zero.successes, 1);
        assert!(zero.triggered);
        assert_eq!(zero.successful_before_failure, Some(1));
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 2);
        assert_eq!(release.successes, 2);
        assert!(!release.triggered);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            2
        );
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(harness.controller.last_failed(), Some(FailureOp::Zero));
        assert_eq!(harness.controller.triggered_ops(), vec![FailureOp::Zero]);
        assert_eq!(harness.allocator.double_free_attempts, 0);

        // Zero failure plus release failure: original backend error and the
        // release cleanup failure are both preserved. The failed frame is
        // released first, then releasing the previously allocated frame fails.
        let mut harness = TestHarness::new();
        harness
            .controller
            .arm(&[(FailureOp::Zero, 1), (FailureOp::Release, 1)]);
        let result = map_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            PhysAddr(PADDR_4K_BASE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        let release_error = harness.controller.release_error();
        let zero_error = harness.controller.zero_error();
        let first_allocated = PhysAddr(PAGE_SIZE);
        match result {
            Err(PagingError::CleanupFailed(cleanup)) => {
                assert_eq!(cleanup.original, PagingErrorKind::Backend(zero_error));
                assert_eq!(cleanup.kind, CleanupKind::FreeFrame(first_allocated));
                assert_eq!(cleanup.detail, release_error as u64);
                assert_eq!(cleanup.frame, Some(first_allocated));
            }
            other => panic!("expected CleanupFailed, got {other:?}"),
        }
        assert_eq!(harness.allocator.owned_count(), 2);
        assert!(harness.allocator.is_owned(harness.root));
        assert!(harness.allocator.is_owned(first_allocated));
        assert_eq!(harness.allocator.double_free_attempts, 0);
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE)),
            0
        );
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 2);
        assert_eq!(release.successes, 1);
        assert!(release.triggered);
        assert_eq!(release.successful_before_failure, Some(1));
        let zero = harness.controller.operation(FailureOp::Zero);
        assert_eq!(zero.attempts, 2);
        assert_eq!(zero.successes, 1);
        assert_eq!(zero.successful_before_failure, Some(1));
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
    }

    #[test]
    fn map_page_invalid_frame_reports_cleanup_and_releases_prior_frames() {
        for (invalid, expected_free_error) in [
            (PhysAddr(0x1001), AllocError::InvalidAlignment),
            (PhysAddr(MAX_PHYS_ADDR), AllocError::OutOfBounds),
        ] {
            for invalid_index in 0..=1usize {
                let mut harness = TestHarness::new();
                harness
                    .allocator
                    .inject_invalid_frame(invalid_index, invalid);
                harness.controller.arm(&[]);
                let result = map_page(
                    harness.root,
                    VirtAddr(VADDR_4K_PAGE),
                    PhysAddr(PADDR_4K_BASE),
                    leaf_flags(),
                    &mut harness.memory,
                    &mut harness.allocator,
                );
                match result {
                    Err(PagingError::CleanupFailed(cleanup)) => {
                        assert_eq!(cleanup.original, PagingErrorKind::InvalidFrame);
                        assert_eq!(cleanup.kind, CleanupKind::FreeFrame(invalid));
                        assert_eq!(cleanup.detail, expected_free_error as u64);
                        assert_eq!(cleanup.frame, Some(invalid));
                    }
                    other => panic!("expected CleanupFailed, got {other:?}"),
                }
                assert_eq!(harness.allocator.owned_count(), 1);
                assert!(harness.allocator.is_owned(harness.root));
                assert!(!harness.allocator.is_owned(PhysAddr(PAGE_SIZE)));
                assert_eq!(harness.allocator.free_frame_count(), TEST_FRAMES - 1);
                assert_eq!(harness.allocator.double_free_attempts, 0);
                assert_eq!(
                    harness
                        .memory
                        .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE)),
                    0
                );
                assert_eq!(
                    harness.controller.operation(FailureOp::Allocate).attempts,
                    invalid_index + 1
                );
                assert_eq!(
                    harness.controller.operation(FailureOp::Zero).attempts,
                    invalid_index
                );
                assert_eq!(
                    harness.controller.operation(FailureOp::Release).attempts,
                    invalid_index + 1
                );
                assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 1);
                assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
                assert!(harness.controller.triggered_ops().is_empty());
                assert_eq!(harness.controller.last_failed(), None);
                assert_eq!(
                    translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
                    None
                );
            }
        }
    }

    #[test]
    fn map_page_accepts_pat_read_only_exec_and_physical_limit_pages() {
        let mut harness = TestHarness::new();
        harness.controller.arm(&[]);

        // On a 4 KiB leaf, bit 7 is PAT rather than PS. It must be written as
        // requested and must not change the translated physical address.
        let mut pat_flags = leaf_flags();
        pat_flags.ps = true;
        assert_eq!(
            map_page(
                harness.root,
                VirtAddr(VADDR_4K_PAGE),
                PhysAddr(PADDR_4K_BASE),
                pat_flags,
                &mut harness.memory,
                &mut harness.allocator,
            ),
            Ok(())
        );
        let (_, _, pt, pat_raw) = walk_mapped_4k(&harness, VADDR_4K_PAGE);
        assert_ne!(pat_raw & BIT7, 0, "4 KiB PAT bit 7 must be preserved");
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(PhysAddr(PADDR_4K_BASE + VADDR_4K_OFFSET))
        );

        // Read-only executable mappings are permitted; only writable plus
        // executable violates W^X.
        let mut ro_exec = PteFlags::kernel_ro();
        ro_exec.nx = false;
        let second_vaddr = VADDR_4K_PAGE + PAGE_SIZE;
        let second_paddr = PADDR_4K_BASE + PAGE_SIZE;
        assert_eq!(
            map_page(
                harness.root,
                VirtAddr(second_vaddr),
                PhysAddr(second_paddr),
                ro_exec,
                &mut harness.memory,
                &mut harness.allocator,
            ),
            Ok(())
        );
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(second_vaddr + VADDR_4K_OFFSET),
                &harness.memory
            ),
            Some(PhysAddr(second_paddr + VADDR_4K_OFFSET))
        );

        // Highest 4 KiB page below the 52-bit physical limit.
        let third_vaddr = VADDR_4K_PAGE + 2 * PAGE_SIZE;
        let highest_page = MAX_PHYS_ADDR - PAGE_SIZE;
        assert_eq!(
            map_page(
                harness.root,
                VirtAddr(third_vaddr),
                PhysAddr(highest_page),
                leaf_flags(),
                &mut harness.memory,
                &mut harness.allocator,
            ),
            Ok(())
        );
        let highest_raw = harness.memory.setup_read_raw(pt, pt_index(third_vaddr));
        assert_ne!(highest_raw & (1usize << 51), 0);
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(third_vaddr + PAGE_SIZE - 1),
                &harness.memory
            ),
            Some(PhysAddr(MAX_PHYS_ADDR - 1))
        );
    }

    #[test]
    fn map_page_chain_write_failure_rolls_back_every_new_frame() {
        // Failure at each of the four writes (leaf, two internal links, root
        // publication) rolls back all three newly allocated frames.
        for write_index in 0..=3usize {
            let mut harness = TestHarness::new();
            harness.controller.arm(&[(FailureOp::Write, write_index)]);
            let result = map_page(
                harness.root,
                VirtAddr(VADDR_4K_PAGE),
                PhysAddr(PADDR_4K_BASE),
                leaf_flags(),
                &mut harness.memory,
                &mut harness.allocator,
            );
            assert_eq!(
                result,
                Err(PagingError::Backend(harness.controller.write_error())),
                "write index {write_index}"
            );
            assert_eq!(harness.allocator.owned_count(), 1);
            assert_eq!(
                harness
                    .memory
                    .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE)),
                0,
                "failed chain publication must leave root slot clear"
            );
            assert_eq!(
                translate_address(harness.root, VirtAddr(VADDR_4K_PAGE), &harness.memory),
                None
            );
            assert_eq!(harness.allocator.double_free_attempts, 0);
            let write = harness.controller.operation(FailureOp::Write);
            assert_eq!(write.attempts, write_index + 1);
            assert_eq!(write.successes, write_index);
            assert!(write.triggered);
            assert_eq!(write.successful_before_failure, Some(write_index));
            let release = harness.controller.operation(FailureOp::Release);
            assert_eq!(release.attempts, 3);
            assert_eq!(release.successes, 3);
            assert_eq!(
                harness.controller.operation(FailureOp::Allocate).attempts,
                3
            );
            assert_eq!(harness.controller.operation(FailureOp::Zero).attempts, 3);
            assert_eq!(harness.controller.last_failed(), Some(FailureOp::Write));
            assert_eq!(harness.controller.triggered_ops(), vec![FailureOp::Write]);
        }

        // Chain write failure plus release failure preserves both and keeps
        // cleaning up: the first of three frames fails to free, the next two
        // are released.
        let mut harness = TestHarness::new();
        harness
            .controller
            .arm(&[(FailureOp::Write, 1), (FailureOp::Release, 0)]);
        let result = map_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            PhysAddr(PADDR_4K_BASE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        let write_error = harness.controller.write_error();
        let release_error = harness.controller.release_error();
        let leaked_frame = PhysAddr(PAGE_SIZE);
        match result {
            Err(PagingError::CleanupFailed(cleanup)) => {
                assert_eq!(cleanup.original, PagingErrorKind::Backend(write_error));
                assert_eq!(cleanup.kind, CleanupKind::FreeFrame(leaked_frame));
                assert_eq!(cleanup.detail, release_error as u64);
                assert_eq!(cleanup.frame, Some(leaked_frame));
            }
            other => panic!("expected CleanupFailed, got {other:?}"),
        }
        assert_eq!(harness.allocator.owned_count(), 2);
        assert!(harness.allocator.is_owned(harness.root));
        assert!(harness.allocator.is_owned(leaked_frame));
        assert!(!harness.allocator.is_owned(PhysAddr(2 * PAGE_SIZE)));
        assert!(!harness.allocator.is_owned(PhysAddr(3 * PAGE_SIZE)));
        assert_eq!(harness.allocator.double_free_attempts, 0);
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 3);
        assert_eq!(release.successes, 2);
        assert!(release.triggered);
        assert_eq!(release.successful_before_failure, Some(0));
        let write = harness.controller.operation(FailureOp::Write);
        assert_eq!(write.attempts, 2);
        assert_eq!(write.successes, 1);
        assert!(write.triggered);
        assert_eq!(write.successful_before_failure, Some(1));
    }

    #[test]
    fn map_page_existing_chain_write_failure_leaves_first_mapping_intact() {
        let mut harness = TestHarness::new();
        map_test_page(&mut harness, VADDR_4K_PAGE, PADDR_4K_BASE);
        let second_vaddr = VADDR_4K_PAGE + PAGE_SIZE;
        harness.controller.arm(&[(FailureOp::Write, 0)]);
        let result = map_page(
            harness.root,
            VirtAddr(second_vaddr),
            PhysAddr(PADDR_4K_BASE + PAGE_SIZE),
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(
            result,
            Err(PagingError::Backend(harness.controller.write_error()))
        );
        assert_eq!(harness.allocator.owned_count(), 4);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            0
        );
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        let write = harness.controller.operation(FailureOp::Write);
        assert_eq!(write.attempts, 1);
        assert_eq!(write.successes, 0);
        assert_eq!(write.successful_before_failure, Some(0));
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(PhysAddr(PADDR_4K_BASE + VADDR_4K_OFFSET))
        );
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(second_vaddr + VADDR_4K_OFFSET),
                &harness.memory
            ),
            None
        );
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    // --- map_range ---

    #[test]
    fn map_range_maps_genuine_multi_page_spanning_pt_boundary() {
        let mut harness = TestHarness::new();
        let vaddr_start = 0x001f_f000usize;
        let paddr_start = 0x0000_0000_0500_0000usize;
        let size = 4 * PAGE_SIZE;
        harness.controller.arm(&[]);
        let result = map_range(
            harness.root,
            VirtAddr(vaddr_start),
            PhysAddr(paddr_start),
            size,
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Ok(()));
        assert_eq!(harness.allocator.owned_count(), 5);
        assert_eq!(harness.allocator.double_free_attempts, 0);

        let pml4_raw = harness
            .memory
            .setup_read_raw(harness.root, pml4_index(vaddr_start));
        let pml4 = Pte::from_raw(pml4_raw);
        assert!(pml4.is_present());
        let pdpt = pml4.phys_addr();
        let pdpt_raw = harness.memory.setup_read_raw(pdpt, pdpt_index(vaddr_start));
        let pd = Pte::from_raw(pdpt_raw).phys_addr();
        let pd_entry0_raw = harness.memory.setup_read_raw(pd, pd_index(vaddr_start));
        let pd_entry1_raw = harness
            .memory
            .setup_read_raw(pd, pd_index(vaddr_start + 2 * PAGE_SIZE));
        let pt0 = Pte::from_raw(pd_entry0_raw).phys_addr();
        let pt1 = Pte::from_raw(pd_entry1_raw).phys_addr();
        assert_ne!(pt0, pt1, "pages across 2 MiB boundary need distinct PTs");
        assert_eq!(pt_index(vaddr_start), 511);
        assert_eq!(pt_index(vaddr_start + PAGE_SIZE), 0);
        assert_eq!(
            harness.memory.setup_read_raw(pt0, 511),
            Pte::from_phys(PhysAddr(paddr_start), leaf_flags())
                .unwrap()
                .raw
        );
        for index in 0..3 {
            let paddr = paddr_start + (index + 1) * PAGE_SIZE;
            let raw = harness.memory.setup_read_raw(pt1, index);
            assert_eq!(
                raw,
                Pte::from_phys(PhysAddr(paddr), leaf_flags()).unwrap().raw,
                "PT1 entry {index}"
            );
        }
        assert_eq!(harness.memory.count_nonzero_entries(pt0), 1);
        assert_eq!(harness.memory.count_nonzero_entries(pt1), 3);
        assert_eq!(harness.memory.count_nonzero_entries(pd), 2);

        assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 12);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 8);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            4
        );
        assert_eq!(harness.controller.operation(FailureOp::Zero).attempts, 4);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert!(harness.controller.triggered_ops().is_empty());

        for page in 0..4usize {
            let page_vaddr = vaddr_start + page * PAGE_SIZE;
            let page_paddr = paddr_start + page * PAGE_SIZE;
            assert_eq!(
                translate_address(
                    harness.root,
                    VirtAddr(page_vaddr + VADDR_4K_OFFSET),
                    &harness.memory
                ),
                Some(PhysAddr(page_paddr + VADDR_4K_OFFSET)),
                "page {page}"
            );
        }
    }

    #[test]
    fn map_range_accepts_canonical_and_physical_boundary_pages() {
        let mut harness = TestHarness::new();
        let physical = 0x0000_0000_0020_0000usize;

        // Last user-space page.
        let last_user_page = 0x0000_7fff_ffff_f000usize;
        map_test_range(&mut harness, last_user_page, physical, PAGE_SIZE);
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(last_user_page + 0x123),
                &harness.memory
            ),
            Some(PhysAddr(physical + 0x123))
        );
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_range(
                harness.root,
                VirtAddr(last_user_page),
                PAGE_SIZE,
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 1);

        // First kernel-space page.
        let first_kernel_page = 0xffff_8000_0000_0000usize;
        map_test_range(&mut harness, first_kernel_page, physical, PAGE_SIZE);
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(first_kernel_page + 0x456),
                &harness.memory
            ),
            Some(PhysAddr(physical + 0x456))
        );
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_range(
                harness.root,
                VirtAddr(first_kernel_page),
                PAGE_SIZE,
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 1);

        // Physical range ending exactly at MAX_PHYS_ADDR.
        let vaddr = 0x0000_0000_0040_0000usize;
        let paddr = MAX_PHYS_ADDR - 2 * PAGE_SIZE;
        map_test_range(&mut harness, vaddr, paddr, 2 * PAGE_SIZE);
        assert_eq!(
            translate_address(harness.root, VirtAddr(vaddr + 0x10), &harness.memory),
            Some(PhysAddr(paddr + 0x10))
        );
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(vaddr + PAGE_SIZE + (PAGE_SIZE - 1)),
                &harness.memory
            ),
            Some(PhysAddr(MAX_PHYS_ADDR - 1))
        );
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_range(
                harness.root,
                VirtAddr(vaddr),
                2 * PAGE_SIZE,
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    #[test]
    fn map_range_rejects_invalid_inputs_without_side_effects() {
        let mut harness = TestHarness::new();
        let mut not_present = leaf_flags();
        not_present.present = false;
        let mut write_execute = leaf_flags();
        write_execute.nx = false;
        let valid_vaddr = 0x0000_0000_0040_0000usize;
        let valid_paddr = 0x0000_0000_0030_0000usize;
        let root = harness.root;

        assert_rejected_map_range(
            &mut harness,
            root,
            valid_vaddr,
            valid_paddr,
            0,
            leaf_flags(),
            PagingError::ZeroSize,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            valid_vaddr,
            valid_paddr,
            PAGE_SIZE + 1,
            leaf_flags(),
            PagingError::MisalignedSize,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            valid_vaddr + 1,
            valid_paddr,
            PAGE_SIZE,
            leaf_flags(),
            PagingError::MisalignedAddress,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            valid_vaddr,
            valid_paddr + 1,
            PAGE_SIZE,
            leaf_flags(),
            PagingError::MisalignedAddress,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            0x0000_8000_0000_0000,
            valid_paddr,
            PAGE_SIZE,
            leaf_flags(),
            PagingError::NonCanonicalAddress,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            0x0000_7fff_ffff_f000,
            valid_paddr,
            2 * PAGE_SIZE,
            leaf_flags(),
            PagingError::NonCanonicalAddress,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            0xffff_ffff_ffff_f000,
            valid_paddr,
            2 * PAGE_SIZE,
            leaf_flags(),
            PagingError::AddressOverflow,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            valid_vaddr,
            MAX_PHYS_ADDR,
            PAGE_SIZE,
            leaf_flags(),
            PagingError::PhysicalAddressOutOfRange,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            valid_vaddr,
            MAX_PHYS_ADDR - PAGE_SIZE,
            2 * PAGE_SIZE,
            leaf_flags(),
            PagingError::PhysicalAddressOutOfRange,
        );
        assert_rejected_map_range(
            &mut harness,
            PhysAddr(0x1001),
            valid_vaddr,
            valid_paddr,
            PAGE_SIZE,
            leaf_flags(),
            PagingError::InvalidRoot,
        );
        assert_rejected_map_range(
            &mut harness,
            PhysAddr(MAX_PHYS_ADDR),
            valid_vaddr,
            valid_paddr,
            PAGE_SIZE,
            leaf_flags(),
            PagingError::InvalidRoot,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            valid_vaddr,
            valid_paddr,
            PAGE_SIZE,
            not_present,
            PagingError::InvalidFlags,
        );
        assert_rejected_map_range(
            &mut harness,
            root,
            valid_vaddr,
            valid_paddr,
            PAGE_SIZE,
            write_execute,
            PagingError::WriteExecuteConflict,
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(valid_vaddr)),
            0
        );
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    #[test]
    fn map_range_overlap_rolls_back_new_pages_and_preserves_existing_mapping() {
        let mut harness = TestHarness::new();
        let vaddr = 0x0000_0000_0040_0000usize;
        let existing_vaddr = vaddr + PAGE_SIZE;
        let existing_paddr = 0x0000_0000_0030_0000usize;
        let new_paddr = 0x0000_0000_0050_0000usize;
        map_test_page(&mut harness, existing_vaddr, existing_paddr);
        let (_, _, pt, existing_leaf) = walk_mapped_4k(&harness, existing_vaddr);
        assert_eq!(harness.allocator.owned_count(), 4);

        harness.controller.arm(&[]);
        let result = map_range(
            harness.root,
            VirtAddr(vaddr),
            PhysAddr(new_paddr),
            2 * PAGE_SIZE,
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Err(PagingError::AlreadyMapped));
        assert_eq!(harness.allocator.owned_count(), 4);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        // Page 0 maps with 4 reads and 1 write; page 1 collides after reading
        // the same chain and the leaf. Rollback unmaps page 0: 4 traversal
        // reads, 1 leaf-clear write, and a 2-entry PT scan stopping at page 1.
        assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 14);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 2);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            0
        );
        assert_eq!(harness.controller.operation(FailureOp::Zero).attempts, 0);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(
            translate_address(harness.root, VirtAddr(vaddr + 0x77), &harness.memory),
            None,
            "newly mapped colliding page must be rolled back"
        );
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(existing_vaddr + 0x77),
                &harness.memory
            ),
            Some(PhysAddr(existing_paddr + 0x77))
        );
        assert_eq!(
            harness.memory.setup_read_raw(pt, pt_index(existing_vaddr)),
            existing_leaf
        );
        assert_eq!(harness.memory.setup_read_raw(pt, pt_index(vaddr)), 0);

        // A range fully colliding with an existing mapping performs no writes.
        harness.controller.arm(&[]);
        let result = map_range(
            harness.root,
            VirtAddr(existing_vaddr),
            PhysAddr(new_paddr),
            PAGE_SIZE,
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(result, Err(PagingError::AlreadyMapped));
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            0
        );
        assert_eq!(harness.controller.operation(FailureOp::Zero).attempts, 0);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(harness.allocator.owned_count(), 4);
        assert_eq!(
            harness.memory.setup_read_raw(pt, pt_index(existing_vaddr)),
            existing_leaf
        );
    }

    #[test]
    fn map_range_partial_failure_rolls_back_multiple_successful_pages() {
        let mut harness = TestHarness::new();
        let vaddr_start = 0x001f_f000usize;
        let paddr_start = 0x0000_0000_0500_0000usize;
        let size = 4 * PAGE_SIZE;
        harness.controller.arm(&[(FailureOp::Write, 6)]);
        let result = map_range(
            harness.root,
            VirtAddr(vaddr_start),
            PhysAddr(paddr_start),
            size,
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        let write_error = harness.controller.write_error();
        assert_eq!(result, Err(PagingError::Backend(write_error)));
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(harness.allocator.free_frame_count(), TEST_FRAMES - 1);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        assert!(harness.allocator.is_owned(harness.root));
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(vaddr_start)),
            0,
            "root entry must be clear after rollback"
        );

        let write = harness.controller.operation(FailureOp::Write);
        assert_eq!(write.fail_at, Some(6));
        assert_eq!(write.attempts, 13);
        assert_eq!(write.successes, 12);
        assert!(write.triggered);
        assert_eq!(write.successful_before_failure, Some(6));
        assert_eq!(harness.controller.last_failed(), Some(FailureOp::Write));
        assert_eq!(harness.controller.triggered_ops(), vec![FailureOp::Write]);
        let allocate = harness.controller.operation(FailureOp::Allocate);
        assert_eq!(allocate.attempts, 4);
        assert_eq!(allocate.successes, 4);
        assert!(!allocate.triggered);
        let zero = harness.controller.operation(FailureOp::Zero);
        assert_eq!(zero.attempts, 4);
        assert_eq!(zero.successes, 4);
        assert!(!zero.triggered);
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 4);
        assert_eq!(release.successes, 4);
        assert!(!release.triggered);
        assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 2066);
        assert!(!harness.controller.operation(FailureOp::Read).triggered);

        for page in 0..4usize {
            assert_eq!(
                translate_address(
                    harness.root,
                    VirtAddr(vaddr_start + page * PAGE_SIZE),
                    &harness.memory
                ),
                None,
                "page {page} must not remain mapped"
            );
        }
    }

    #[test]
    fn map_range_rollback_read_failure_preserves_both_errors() {
        let mut harness = TestHarness::new();
        let vaddr_start = 0x001f_f000usize;
        let paddr_start = 0x0000_0000_0500_0000usize;
        let size = 4 * PAGE_SIZE;
        harness
            .controller
            .arm(&[(FailureOp::Write, 6), (FailureOp::Read, 8)]);
        let result = map_range(
            harness.root,
            VirtAddr(vaddr_start),
            PhysAddr(paddr_start),
            size,
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        let write_error = harness.controller.write_error();
        let read_error = harness.controller.read_error();
        match result {
            Err(PagingError::RollbackFailed(combined)) => {
                assert_eq!(combined.first, PagingErrorKind::Backend(write_error));
                assert_eq!(combined.first_cleanup, None);
                assert_eq!(combined.second, PagingErrorKind::Backend(read_error));
                assert_eq!(combined.second_cleanup, None);
            }
            other => panic!("expected RollbackFailed, got {other:?}"),
        }

        assert_eq!(harness.allocator.owned_count(), 4);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        assert!(harness.allocator.is_owned(harness.root));
        assert!(harness.allocator.is_owned(PhysAddr(PAGE_SIZE)));
        assert!(harness.allocator.is_owned(PhysAddr(2 * PAGE_SIZE)));
        assert!(harness.allocator.is_owned(PhysAddr(3 * PAGE_SIZE)));
        assert!(!harness.allocator.is_owned(PhysAddr(4 * PAGE_SIZE)));

        // Rollback of page 0 fails on its first read, then rollback of page 1
        // proceeds: 4 traversal reads, 512-entry PT scan, 1-entry PD scan, and
        // two writes (leaf clear + PD entry clear) before freeing the PT.
        let write = harness.controller.operation(FailureOp::Write);
        assert_eq!(write.successful_before_failure, Some(6));
        assert_eq!(write.attempts, 9);
        assert_eq!(write.successes, 8);
        assert!(write.triggered);
        let read = harness.controller.operation(FailureOp::Read);
        assert_eq!(read.successful_before_failure, Some(8));
        assert!(read.triggered);
        assert_eq!(read.attempts, 526);
        assert_eq!(read.successes, 525);
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 1);
        assert_eq!(release.successes, 1);
        assert!(!release.triggered);
        assert_eq!(
            harness.controller.triggered_ops(),
            vec![FailureOp::Write, FailureOp::Read]
        );
        assert_eq!(harness.controller.last_failed(), Some(FailureOp::Read));

        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(vaddr_start + VADDR_4K_OFFSET),
                &harness.memory
            ),
            Some(PhysAddr(paddr_start + VADDR_4K_OFFSET)),
            "page 0 remains mapped because rollback could not read it"
        );
        for page in 1..4usize {
            assert_eq!(
                translate_address(
                    harness.root,
                    VirtAddr(vaddr_start + page * PAGE_SIZE),
                    &harness.memory
                ),
                None,
                "page {page} must not be mapped"
            );
        }
    }

    #[test]
    fn map_range_rollback_release_cleanup_failure_preserves_both_errors() {
        let mut harness = TestHarness::new();
        let vaddr_start = 0x001f_f000usize;
        let paddr_start = 0x0000_0000_0500_0000usize;
        let size = 4 * PAGE_SIZE;
        harness
            .controller
            .arm(&[(FailureOp::Write, 6), (FailureOp::Release, 0)]);
        let result = map_range(
            harness.root,
            VirtAddr(vaddr_start),
            PhysAddr(paddr_start),
            size,
            leaf_flags(),
            &mut harness.memory,
            &mut harness.allocator,
        );
        let write_error = harness.controller.write_error();
        let release_error = harness.controller.release_error();
        let leaked_pt = PhysAddr(3 * PAGE_SIZE);
        match result {
            Err(PagingError::RollbackFailed(combined)) => {
                assert_eq!(combined.first, PagingErrorKind::Backend(write_error));
                assert_eq!(combined.first_cleanup, None);
                assert_eq!(
                    combined.second,
                    PagingErrorKind::FrameFreeFailed(release_error)
                );
                let cleanup = combined
                    .second_cleanup
                    .expect("rollback cleanup failure must be preserved");
                assert_eq!(
                    cleanup.original,
                    PagingErrorKind::FrameFreeFailed(release_error)
                );
                assert_eq!(cleanup.kind, CleanupKind::FreeFrame(leaked_pt));
                assert_eq!(cleanup.detail, release_error as u64);
                assert_eq!(cleanup.frame, Some(leaked_pt));
            }
            other => panic!("expected RollbackFailed, got {other:?}"),
        }

        assert_eq!(harness.allocator.owned_count(), 2);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        assert!(harness.allocator.is_owned(harness.root));
        assert!(harness.allocator.is_owned(leaked_pt));
        assert!(!harness.allocator.is_owned(PhysAddr(PAGE_SIZE)));
        assert!(!harness.allocator.is_owned(PhysAddr(2 * PAGE_SIZE)));
        assert!(!harness.allocator.is_owned(PhysAddr(4 * PAGE_SIZE)));
        for page in 0..4usize {
            assert_eq!(
                translate_address(
                    harness.root,
                    VirtAddr(vaddr_start + page * PAGE_SIZE),
                    &harness.memory
                ),
                None,
                "page {page} leaf must be absent or unreachable"
            );
        }
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(vaddr_start)),
            0,
            "all reachable empty ancestors were reclaimed"
        );
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 4);
        assert_eq!(release.successes, 3);
        assert!(release.triggered);
        assert_eq!(release.successful_before_failure, Some(0));
        let write = harness.controller.operation(FailureOp::Write);
        assert_eq!(write.attempts, 13);
        assert_eq!(write.successes, 12);
        assert_eq!(write.successful_before_failure, Some(6));
        assert_eq!(
            harness.controller.triggered_ops(),
            vec![FailureOp::Write, FailureOp::Release]
        );
        assert_eq!(harness.controller.last_failed(), Some(FailureOp::Release));
    }

    // --- unmap_page ---

    #[test]
    fn unmap_page_reclaims_empty_chain_and_preserves_shared_tables() {
        // Single page owns a full chain; unmapping reclaims every table below
        // the root.
        let mut harness = TestHarness::new();
        map_test_page(&mut harness, VADDR_4K_PAGE, PADDR_4K_BASE);
        let (pdpt, pd, pt, _) = walk_mapped_4k(&harness, VADDR_4K_PAGE);
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(VADDR_4K_PAGE),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert!(harness.allocator.is_owned(harness.root));
        assert!(!harness.allocator.is_owned(pdpt));
        assert!(!harness.allocator.is_owned(pd));
        assert!(!harness.allocator.is_owned(pt));
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE)),
            0
        );
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            None
        );
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 4);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 3);
        assert_eq!(
            harness.controller.operation(FailureOp::Release).successes,
            3
        );
        assert!(harness.controller.triggered_ops().is_empty());
        assert_eq!(harness.allocator.double_free_attempts, 0);

        // Two pages in one PT: unmapping the first keeps the shared PT and
        // all ancestors; unmapping the second reclaims the whole chain.
        let mut harness = TestHarness::new();
        let vaddr_a = 0x0000_0000_0040_0000usize;
        let vaddr_b = vaddr_a + PAGE_SIZE;
        map_test_page(&mut harness, vaddr_a, PADDR_4K_BASE);
        map_test_page(&mut harness, vaddr_b, PADDR_4K_BASE + PAGE_SIZE);
        let (_, _, pt, leaf_b) = walk_mapped_4k(&harness, vaddr_b);
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(vaddr_a),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 4);
        assert!(harness.allocator.is_owned(pt));
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(harness.memory.setup_read_raw(pt, pt_index(vaddr_b)), leaf_b);
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(vaddr_b + VADDR_4K_OFFSET),
                &harness.memory
            ),
            Some(PhysAddr(PADDR_4K_BASE + PAGE_SIZE + VADDR_4K_OFFSET))
        );
        assert_eq!(
            translate_address(harness.root, VirtAddr(vaddr_a), &harness.memory),
            None
        );
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(vaddr_b),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 3);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 4);
        assert_eq!(harness.allocator.double_free_attempts, 0);

        // Two pages in separate PTs under one PD: unmapping the first frees
        // only its PT; ancestors stay while the second PT is still populated.
        let mut harness = TestHarness::new();
        let vaddr_a = 0x0000_0000_0040_0000usize;
        let vaddr_b = vaddr_a + 2 * 1024 * 1024;
        map_test_page(&mut harness, vaddr_a, PADDR_4K_BASE);
        map_test_page(&mut harness, vaddr_b, PADDR_4K_BASE + 2 * PAGE_SIZE);
        let (_, pd, pt_a, _) = walk_mapped_4k(&harness, vaddr_a);
        let (_, _, pt_b, _) = walk_mapped_4k(&harness, vaddr_b);
        assert_ne!(pt_a, pt_b);
        assert_eq!(harness.allocator.owned_count(), 5);
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(vaddr_a),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 4);
        assert!(!harness.allocator.is_owned(pt_a));
        assert!(harness.allocator.is_owned(pt_b));
        assert!(harness.allocator.is_owned(pd));
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 1);
        assert_eq!(
            translate_address(harness.root, VirtAddr(vaddr_b + 0x55), &harness.memory),
            Some(PhysAddr(PADDR_4K_BASE + 2 * PAGE_SIZE + 0x55))
        );
        assert_eq!(
            translate_address(harness.root, VirtAddr(vaddr_a), &harness.memory),
            None
        );
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(vaddr_b),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 3);
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    #[test]
    fn unmap_page_already_unmapped_is_noop() {
        let mut harness = TestHarness::new();
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(VADDR_4K_PAGE),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 1);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(harness.allocator.double_free_attempts, 0);

        // An existing hierarchy with an absent leaf is also a no-op.
        let mut harness = TestHarness::new();
        let fixture = setup_four_kib(&mut harness, VADDR_4K, PADDR_4K_BASE, 0);
        harness
            .memory
            .setup_write_raw(fixture.pt, pt_index(VADDR_4K), 0);
        let owned = harness.allocator.owned_count();
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(VADDR_4K_PAGE),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), owned);
        assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 4);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(harness.memory.count_nonzero_entries(harness.root), 1);
        assert_eq!(harness.memory.count_nonzero_entries(fixture.pdpt), 1);
        assert_eq!(harness.memory.count_nonzero_entries(fixture.pd), 1);
        assert_eq!(harness.memory.count_nonzero_entries(fixture.pt), 0);
        assert_eq!(harness.allocator.double_free_attempts, 0);

        // Repeating a successful unmap after full reclamation is a no-op.
        let mut harness = TestHarness::new();
        map_test_page(&mut harness, VADDR_4K_PAGE, PADDR_4K_BASE);
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(VADDR_4K_PAGE),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(VADDR_4K_PAGE),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 1);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    #[test]
    fn unmap_page_rejects_invalid_and_huge_targets_without_mutation() {
        let mut harness = TestHarness::new();
        let invalid_cases = [
            (PhysAddr(0x1001), VADDR_4K_PAGE, PagingError::InvalidRoot),
            (
                PhysAddr(MAX_PHYS_ADDR),
                VADDR_4K_PAGE,
                PagingError::InvalidRoot,
            ),
            (
                harness.root,
                VADDR_4K_PAGE + 1,
                PagingError::MisalignedAddress,
            ),
            (
                harness.root,
                0x0000_8000_0000_0000,
                PagingError::NonCanonicalAddress,
            ),
        ];
        for (root, vaddr, expected) in invalid_cases {
            harness.controller.arm(&[]);
            let result = unmap_page(
                root,
                VirtAddr(vaddr),
                &mut harness.memory,
                &mut harness.allocator,
            );
            assert_eq!(result, Err(expected));
            assert_eq!(harness.allocator.owned_count(), 1);
            assert_all_operations_untouched(&harness.controller);
        }
        assert_eq!(harness.allocator.double_free_attempts, 0);

        // 2 MiB huge leaf.
        let mut huge2m = TestHarness::new();
        let fixture = setup_two_mib(&mut huge2m, VADDR_2M, PADDR_2M_BASE, PAT_HUGE_BIT);
        let huge_raw_before = huge2m.memory.setup_read_raw(fixture.pd, pd_index(VADDR_2M));
        let owned = huge2m.allocator.owned_count();
        huge2m.controller.arm(&[]);
        let page = VADDR_2M & !(PAGE_SIZE - 1);
        assert_eq!(
            unmap_page(
                huge2m.root,
                VirtAddr(page),
                &mut huge2m.memory,
                &mut huge2m.allocator
            ),
            Err(PagingError::UnexpectedHugePage)
        );
        assert_eq!(huge2m.allocator.owned_count(), owned);
        assert_eq!(huge2m.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(huge2m.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(
            huge2m.memory.setup_read_raw(fixture.pd, pd_index(VADDR_2M)),
            huge_raw_before
        );
        assert_eq!(
            translate_address(huge2m.root, VirtAddr(VADDR_2M), &huge2m.memory),
            Some(PhysAddr(PADDR_2M_BASE + VADDR_2M_OFFSET))
        );
        assert_eq!(huge2m.allocator.double_free_attempts, 0);

        // 1 GiB huge leaf.
        let mut huge1g = TestHarness::new();
        let fixture = setup_one_gib(&mut huge1g, VADDR_1G, PADDR_1G_BASE, PAT_HUGE_BIT);
        let huge_raw_before = huge1g
            .memory
            .setup_read_raw(fixture.pdpt, pdpt_index(VADDR_1G));
        let owned = huge1g.allocator.owned_count();
        huge1g.controller.arm(&[]);
        let page = VADDR_1G & !(PAGE_SIZE - 1);
        assert_eq!(
            unmap_page(
                huge1g.root,
                VirtAddr(page),
                &mut huge1g.memory,
                &mut huge1g.allocator
            ),
            Err(PagingError::UnexpectedHugePage)
        );
        assert_eq!(huge1g.allocator.owned_count(), owned);
        assert_eq!(huge1g.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(huge1g.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(
            huge1g
                .memory
                .setup_read_raw(fixture.pdpt, pdpt_index(VADDR_1G)),
            huge_raw_before
        );
        assert_eq!(
            translate_address(huge1g.root, VirtAddr(VADDR_1G), &huge1g.memory),
            Some(PhysAddr(PADDR_1G_BASE + VADDR_1G_OFFSET))
        );
        assert_eq!(huge1g.allocator.double_free_attempts, 0);
    }

    #[test]
    fn unmap_page_leaf_read_and_write_failures_do_not_mutate() {
        let mut harness = TestHarness::new();
        map_test_page(&mut harness, VADDR_4K_PAGE, PADDR_4K_BASE);
        let owned = harness.allocator.owned_count();

        harness.controller.arm(&[(FailureOp::Read, 2)]);
        let result = unmap_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(
            result,
            Err(PagingError::Backend(harness.controller.read_error()))
        );
        assert_eq!(harness.allocator.owned_count(), owned);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 0);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        let read = harness.controller.operation(FailureOp::Read);
        assert_eq!(read.attempts, 3);
        assert_eq!(read.successes, 2);
        assert!(read.triggered);
        assert_eq!(read.successful_before_failure, Some(2));
        assert_eq!(harness.controller.triggered_ops(), vec![FailureOp::Read]);
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(PhysAddr(PADDR_4K_BASE + VADDR_4K_OFFSET))
        );

        harness.controller.arm(&[(FailureOp::Write, 0)]);
        let result = unmap_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(
            result,
            Err(PagingError::Backend(harness.controller.write_error()))
        );
        assert_eq!(harness.allocator.owned_count(), owned);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        let write = harness.controller.operation(FailureOp::Write);
        assert_eq!(write.attempts, 1);
        assert_eq!(write.successes, 0);
        assert!(write.triggered);
        assert_eq!(write.successful_before_failure, Some(0));
        assert_eq!(harness.controller.triggered_ops(), vec![FailureOp::Write]);
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            Some(PhysAddr(PADDR_4K_BASE + VADDR_4K_OFFSET))
        );
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    #[test]
    fn unmap_page_release_failure_preserves_cleanup_and_continues_reclamation() {
        let mut harness = TestHarness::new();
        map_test_page(&mut harness, VADDR_4K_PAGE, PADDR_4K_BASE);
        let (pdpt, pd, pt, _) = walk_mapped_4k(&harness, VADDR_4K_PAGE);
        harness.controller.arm(&[(FailureOp::Release, 1)]);
        let result = unmap_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            &mut harness.memory,
            &mut harness.allocator,
        );
        let release_error = harness.controller.release_error();
        match result {
            Err(PagingError::CleanupFailed(cleanup)) => {
                assert_eq!(
                    cleanup.original,
                    PagingErrorKind::FrameFreeFailed(release_error)
                );
                assert_eq!(cleanup.kind, CleanupKind::FreeFrame(pd));
                assert_eq!(cleanup.detail, release_error as u64);
                assert_eq!(cleanup.frame, Some(pd));
            }
            other => panic!("expected CleanupFailed, got {other:?}"),
        }
        assert_eq!(harness.allocator.owned_count(), 2);
        assert!(harness.allocator.is_owned(harness.root));
        assert!(harness.allocator.is_owned(pd));
        assert!(!harness.allocator.is_owned(pdpt));
        assert!(!harness.allocator.is_owned(pt));
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(VADDR_4K_PAGE)),
            0,
            "cleanup continued past the failed release and reclaimed empty ancestors"
        );
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            None
        );
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 3);
        assert_eq!(release.successes, 2);
        assert!(release.triggered);
        assert_eq!(release.successful_before_failure, Some(1));
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 4);
        assert_eq!(harness.controller.triggered_ops(), vec![FailureOp::Release]);
        assert_eq!(harness.allocator.double_free_attempts, 0);

        // A retry sees the cleared root and is a no-op; it must not free the
        // still-owned orphaned frame a second time.
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_page(
                harness.root,
                VirtAddr(VADDR_4K_PAGE),
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 2);
        assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 1);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    #[test]
    fn unmap_page_cleanup_read_and_parent_write_failures_are_reported() {
        // Read failure while scanning the empty PT after the leaf was cleared.
        let mut harness = TestHarness::new();
        map_test_page(&mut harness, VADDR_4K_PAGE, PADDR_4K_BASE);
        let (_, _, pt, _) = walk_mapped_4k(&harness, VADDR_4K_PAGE);
        harness.controller.arm(&[(FailureOp::Read, 4)]);
        let result = unmap_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            &mut harness.memory,
            &mut harness.allocator,
        );
        let read_error = harness.controller.read_error();
        match result {
            Err(PagingError::CleanupFailed(cleanup)) => {
                assert_eq!(cleanup.original, PagingErrorKind::Backend(read_error));
                assert_eq!(cleanup.kind, CleanupKind::ReadEntry(pt, 0));
                assert_eq!(cleanup.detail, read_error as u64);
                assert_eq!(cleanup.frame, Some(pt));
            }
            other => panic!("expected CleanupFailed, got {other:?}"),
        }
        assert_eq!(harness.allocator.owned_count(), 4);
        assert!(harness.allocator.is_owned(pt));
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 1);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        let read = harness.controller.operation(FailureOp::Read);
        assert_eq!(read.attempts, 5);
        assert_eq!(read.successes, 4);
        assert!(read.triggered);
        assert_eq!(read.successful_before_failure, Some(4));
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            None,
            "leaf was cleared before cleanup read failed"
        );
        assert_eq!(harness.allocator.double_free_attempts, 0);

        // Write failure clearing the parent entry after the empty PT was
        // detected.
        let mut harness = TestHarness::new();
        map_test_page(&mut harness, VADDR_4K_PAGE, PADDR_4K_BASE);
        let (_, pd, pt, _) = walk_mapped_4k(&harness, VADDR_4K_PAGE);
        harness.controller.arm(&[(FailureOp::Write, 1)]);
        let result = unmap_page(
            harness.root,
            VirtAddr(VADDR_4K_PAGE),
            &mut harness.memory,
            &mut harness.allocator,
        );
        let write_error = harness.controller.write_error();
        match result {
            Err(PagingError::CleanupFailed(cleanup)) => {
                assert_eq!(cleanup.original, PagingErrorKind::Backend(write_error));
                assert_eq!(
                    cleanup.kind,
                    CleanupKind::WriteEntry(pd, pd_index(VADDR_4K_PAGE))
                );
                assert_eq!(cleanup.detail, write_error as u64);
                assert_eq!(cleanup.frame, Some(pt));
            }
            other => panic!("expected CleanupFailed, got {other:?}"),
        }
        assert_eq!(harness.allocator.owned_count(), 4);
        assert!(harness.allocator.is_owned(pt));
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        let write = harness.controller.operation(FailureOp::Write);
        assert_eq!(write.attempts, 2);
        assert_eq!(write.successes, 1);
        assert!(write.triggered);
        assert_eq!(write.successful_before_failure, Some(1));
        assert_eq!(
            translate_address(harness.root, VirtAddr(VADDR_4K), &harness.memory),
            None
        );
        assert_ne!(
            harness.memory.setup_read_raw(pd, pd_index(VADDR_4K_PAGE)),
            0,
            "failed parent clear leaves the empty PT still linked"
        );
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    // --- unmap_range ---

    #[test]
    fn unmap_range_reclaims_multi_page_spanning_tables() {
        let mut harness = TestHarness::new();
        let vaddr_start = 0x001f_f000usize;
        let paddr_start = 0x0000_0000_0500_0000usize;
        let size = 4 * PAGE_SIZE;
        map_test_range(&mut harness, vaddr_start, paddr_start, size);
        assert_eq!(harness.allocator.owned_count(), 5);
        harness.controller.arm(&[]);
        assert_eq!(
            unmap_range(
                harness.root,
                VirtAddr(vaddr_start),
                size,
                &mut harness.memory,
                &mut harness.allocator
            ),
            Ok(())
        );
        assert_eq!(harness.allocator.owned_count(), 1);
        assert!(harness.allocator.is_owned(harness.root));
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(vaddr_start)),
            0
        );
        assert_eq!(harness.controller.operation(FailureOp::Read).attempts, 2071);
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 8);
        assert_eq!(
            harness.controller.operation(FailureOp::Allocate).attempts,
            0
        );
        assert_eq!(harness.controller.operation(FailureOp::Zero).attempts, 0);
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 4);
        assert_eq!(
            harness.controller.operation(FailureOp::Release).successes,
            4
        );
        assert!(harness.controller.triggered_ops().is_empty());
        assert_eq!(harness.allocator.double_free_attempts, 0);
        for page in 0..4usize {
            assert_eq!(
                translate_address(
                    harness.root,
                    VirtAddr(vaddr_start + page * PAGE_SIZE),
                    &harness.memory
                ),
                None
            );
        }
    }

    #[test]
    fn unmap_range_rejects_invalid_inputs_without_mutation() {
        let mut harness = TestHarness::new();
        let vaddr = 0x0000_0000_0040_0000usize;
        let paddr = 0x0000_0000_0030_0000usize;
        map_test_page(&mut harness, vaddr, paddr);
        let owned = harness.allocator.owned_count();
        let root_raw = harness
            .memory
            .setup_read_raw(harness.root, pml4_index(vaddr));
        let root = harness.root;

        assert_rejected_unmap_range(
            &mut harness,
            PhysAddr(0x1001),
            vaddr,
            PAGE_SIZE,
            PagingError::InvalidRoot,
        );
        assert_rejected_unmap_range(
            &mut harness,
            PhysAddr(MAX_PHYS_ADDR),
            vaddr,
            PAGE_SIZE,
            PagingError::InvalidRoot,
        );
        assert_rejected_unmap_range(&mut harness, root, vaddr, 0, PagingError::ZeroSize);
        assert_rejected_unmap_range(
            &mut harness,
            root,
            vaddr,
            PAGE_SIZE + 1,
            PagingError::MisalignedSize,
        );
        assert_rejected_unmap_range(
            &mut harness,
            root,
            vaddr + 1,
            PAGE_SIZE,
            PagingError::MisalignedAddress,
        );
        assert_rejected_unmap_range(
            &mut harness,
            root,
            0x0000_8000_0000_0000,
            PAGE_SIZE,
            PagingError::NonCanonicalAddress,
        );
        assert_rejected_unmap_range(
            &mut harness,
            root,
            0x0000_7fff_ffff_f000,
            2 * PAGE_SIZE,
            PagingError::NonCanonicalAddress,
        );
        assert_rejected_unmap_range(
            &mut harness,
            root,
            0xffff_ffff_ffff_f000,
            2 * PAGE_SIZE,
            PagingError::AddressOverflow,
        );
        assert_eq!(harness.allocator.owned_count(), owned);
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(vaddr)),
            root_raw
        );
        assert_eq!(
            translate_address(harness.root, VirtAddr(vaddr + 0x81), &harness.memory),
            Some(PhysAddr(paddr + 0x81))
        );
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    #[test]
    fn unmap_range_continues_after_partial_failure() {
        let mut harness = TestHarness::new();
        let vaddr = 0x0000_0000_0040_0000usize;
        let paddr = 0x0000_0000_0030_0000usize;
        let size = 3 * PAGE_SIZE;
        map_test_range(&mut harness, vaddr, paddr, size);
        harness.controller.arm(&[(FailureOp::Write, 1)]);
        let result = unmap_range(
            harness.root,
            VirtAddr(vaddr),
            size,
            &mut harness.memory,
            &mut harness.allocator,
        );
        assert_eq!(
            result,
            Err(PagingError::Backend(harness.controller.write_error()))
        );
        assert_eq!(harness.allocator.owned_count(), 4);
        assert_eq!(harness.allocator.double_free_attempts, 0);
        assert_eq!(
            translate_address(harness.root, VirtAddr(vaddr), &harness.memory),
            None
        );
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(vaddr + PAGE_SIZE + 0x44),
                &harness.memory
            ),
            Some(PhysAddr(paddr + PAGE_SIZE + 0x44)),
            "page whose leaf clear failed remains mapped"
        );
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(vaddr + 2 * PAGE_SIZE),
                &harness.memory
            ),
            None,
            "third page is still attempted after the failure"
        );
        let write = harness.controller.operation(FailureOp::Write);
        assert_eq!(write.attempts, 3);
        assert_eq!(write.successes, 2);
        assert!(write.triggered);
        assert_eq!(write.successful_before_failure, Some(1));
        assert_eq!(harness.controller.operation(FailureOp::Release).attempts, 0);
        assert_eq!(harness.controller.triggered_ops(), vec![FailureOp::Write]);
    }

    #[test]
    fn unmap_range_cleanup_only_failure_is_reported_with_consistent_state() {
        let mut harness = TestHarness::new();
        let vaddr = 0x0000_0000_0040_0000usize;
        let paddr = 0x0000_0000_0030_0000usize;
        let size = 2 * PAGE_SIZE;
        map_test_range(&mut harness, vaddr, paddr, size);
        let (_, _, pt, _) = walk_mapped_4k(&harness, vaddr);
        harness.controller.arm(&[(FailureOp::Release, 0)]);
        let result = unmap_range(
            harness.root,
            VirtAddr(vaddr),
            size,
            &mut harness.memory,
            &mut harness.allocator,
        );
        let release_error = harness.controller.release_error();
        match result {
            Err(PagingError::CleanupFailed(cleanup)) => {
                assert_eq!(
                    cleanup.original,
                    PagingErrorKind::FrameFreeFailed(release_error)
                );
                assert_eq!(cleanup.kind, CleanupKind::FreeFrame(pt));
                assert_eq!(cleanup.detail, release_error as u64);
                assert_eq!(cleanup.frame, Some(pt));
            }
            other => panic!("expected CleanupFailed, got {other:?}"),
        }
        assert_eq!(harness.allocator.owned_count(), 2);
        assert!(harness.allocator.is_owned(harness.root));
        assert!(harness.allocator.is_owned(pt));
        assert_eq!(
            harness
                .memory
                .setup_read_raw(harness.root, pml4_index(vaddr)),
            0
        );
        assert_eq!(
            translate_address(harness.root, VirtAddr(vaddr), &harness.memory),
            None
        );
        assert_eq!(
            translate_address(harness.root, VirtAddr(vaddr + PAGE_SIZE), &harness.memory),
            None
        );
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 3);
        assert_eq!(release.successes, 2);
        assert!(release.triggered);
        assert_eq!(release.successful_before_failure, Some(0));
        assert_eq!(harness.controller.operation(FailureOp::Write).attempts, 5);
        assert_eq!(harness.controller.triggered_ops(), vec![FailureOp::Release]);
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    #[test]
    fn unmap_range_combines_regular_and_cleanup_failures() {
        let mut harness = TestHarness::new();
        let vaddr_start = 0x001f_f000usize;
        let paddr_start = 0x0000_0000_0500_0000usize;
        let size = 2 * PAGE_SIZE;
        map_test_range(&mut harness, vaddr_start, paddr_start, size);
        let (_, _, pt0, _) = walk_mapped_4k(&harness, vaddr_start);
        let (_, pd, pt1, _) = walk_mapped_4k(&harness, vaddr_start + PAGE_SIZE);
        assert_ne!(pt0, pt1);
        assert_eq!(harness.allocator.owned_count(), 5);
        harness
            .controller
            .arm(&[(FailureOp::Release, 0), (FailureOp::Write, 2)]);
        let result = unmap_range(
            harness.root,
            VirtAddr(vaddr_start),
            size,
            &mut harness.memory,
            &mut harness.allocator,
        );
        let write_error = harness.controller.write_error();
        let release_error = harness.controller.release_error();
        match result {
            Err(PagingError::RangeFailed(combined)) => {
                assert_eq!(combined.first, PagingErrorKind::Backend(write_error));
                assert_eq!(combined.first_cleanup, None);
                assert_eq!(
                    combined.second,
                    PagingErrorKind::FrameFreeFailed(release_error)
                );
                let cleanup = combined
                    .second_cleanup
                    .expect("cleanup failure must be preserved");
                assert_eq!(
                    cleanup.original,
                    PagingErrorKind::FrameFreeFailed(release_error)
                );
                assert_eq!(cleanup.kind, CleanupKind::FreeFrame(pt0));
                assert_eq!(cleanup.detail, release_error as u64);
                assert_eq!(cleanup.frame, Some(pt0));
            }
            other => panic!("expected RangeFailed, got {other:?}"),
        }
        assert_eq!(harness.allocator.owned_count(), 5);
        assert!(harness.allocator.is_owned(harness.root));
        assert!(harness.allocator.is_owned(pt0));
        assert!(harness.allocator.is_owned(pd));
        assert!(harness.allocator.is_owned(pt1));
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(vaddr_start + VADDR_4K_OFFSET),
                &harness.memory
            ),
            None,
            "first page leaf was cleared before its frame release failed"
        );
        assert_eq!(
            translate_address(
                harness.root,
                VirtAddr(vaddr_start + PAGE_SIZE + VADDR_4K_OFFSET),
                &harness.memory
            ),
            Some(PhysAddr(paddr_start + PAGE_SIZE + VADDR_4K_OFFSET)),
            "second page leaf clear failed and remains mapped"
        );
        let release = harness.controller.operation(FailureOp::Release);
        assert_eq!(release.attempts, 1);
        assert_eq!(release.successes, 0);
        assert!(release.triggered);
        assert_eq!(release.successful_before_failure, Some(0));
        let write = harness.controller.operation(FailureOp::Write);
        assert_eq!(write.attempts, 3);
        assert_eq!(write.successes, 2);
        assert!(write.triggered);
        assert_eq!(write.successful_before_failure, Some(2));
        assert_eq!(
            harness.controller.triggered_ops(),
            vec![FailureOp::Release, FailureOp::Write]
        );
        assert_eq!(harness.controller.last_failed(), Some(FailureOp::Write));
        assert_eq!(harness.allocator.double_free_attempts, 0);
    }

    // --- MemoryType safety and production allocator availability ---

    #[test]
    fn memory_type_safety_and_allocator_availability_contract() {
        assert_eq!(MemoryType::Usable.try_to_raw(), Some(0));
        assert_eq!(MemoryType::Available.try_to_raw(), Some(0));
        assert_eq!(MemoryType::Available.to_raw(), 0);
        assert!(MemoryType::Available.is_available());
        assert!(!MemoryType::Available.is_unknown());
        assert!(!MemoryType::Available.is_reclaimable());

        // DeviceMemory has no valid Limine discriminant and can never silently
        // become usable RAM through raw conversion or availability checks.
        assert_eq!(MemoryType::DeviceMemory.try_to_raw(), None);
        assert_eq!(MemoryType::DeviceMemory.to_raw(), 0);
        assert_eq!(MemoryType::from_raw(0), MemoryType::Usable);
        assert_ne!(MemoryType::from_raw(0), MemoryType::DeviceMemory);
        assert!(!MemoryType::DeviceMemory.is_available());
        assert!(!MemoryType::DeviceMemory.is_reclaimable());
        assert!(!MemoryType::DeviceMemory.is_unknown());

        assert_eq!(MemoryType::Unknown(42).try_to_raw(), Some(42));
        assert_eq!(MemoryType::Unknown(42).to_raw(), 42);
        assert!(MemoryType::Unknown(42).is_unknown());
        assert!(!MemoryType::Unknown(42).is_available());
        assert!(!MemoryType::Unknown(42).is_reclaimable());

        for reclaimable in [
            MemoryType::AcpiReclaimable,
            MemoryType::BootloaderReclaimable,
        ] {
            assert!(reclaimable.is_reclaimable());
            assert!(!reclaimable.is_available());
        }
        for reserved in [
            MemoryType::Reserved,
            MemoryType::AcpiNvs,
            MemoryType::BadMemory,
            MemoryType::ExecutableAndModules,
            MemoryType::Framebuffer,
            MemoryType::ReservedMapped,
            MemoryType::DeviceMemory,
        ] {
            assert!(!reserved.is_available());
            assert!(!reserved.is_reclaimable());
        }

        // Production allocator mapping: only Available/Usable frames become
        // allocatable. Device, reserved, reclaimable, and unknown frames stay
        // permanently reserved.
        let regions = [
            MemoryRegion::new(PhysAddr(0), PAGE_SIZE, MemoryType::Available),
            MemoryRegion::new(PhysAddr(PAGE_SIZE), PAGE_SIZE, MemoryType::DeviceMemory),
            MemoryRegion::new(PhysAddr(2 * PAGE_SIZE), PAGE_SIZE, MemoryType::Reserved),
            MemoryRegion::new(
                PhysAddr(3 * PAGE_SIZE),
                PAGE_SIZE,
                MemoryType::AcpiReclaimable,
            ),
            MemoryRegion::new(
                PhysAddr(4 * PAGE_SIZE),
                PAGE_SIZE,
                MemoryType::BootloaderReclaimable,
            ),
            MemoryRegion::new(PhysAddr(5 * PAGE_SIZE), PAGE_SIZE, MemoryType::Unknown(99)),
            MemoryRegion::new(PhysAddr(6 * PAGE_SIZE), PAGE_SIZE, MemoryType::Usable),
        ];
        let mut allocator =
            FrameAllocator::<1>::from_memory_map(&regions, PhysAddr(0), PhysAddr(0))
                .expect("valid memory map");
        assert_eq!(allocator.total_frame_count(), 7);
        assert_eq!(allocator.free_frame_count(), 2);
        assert_eq!(allocator.reserved_frame_count(), 5);
        for frame in 1..=5usize {
            assert!(
                allocator.is_frame_reserved(frame),
                "frame {frame} must be reserved"
            );
            assert!(!allocator.is_frame_free(frame));
            assert!(allocator.is_frame_allocated(frame));
        }
        assert!(allocator.is_frame_free(0));
        assert!(allocator.is_frame_free(6));
        assert_eq!(allocator.allocate_phys_frame(), Some(PhysAddr(0)));
        assert_eq!(
            allocator.allocate_phys_frame(),
            Some(PhysAddr(6 * PAGE_SIZE))
        );
        assert_eq!(allocator.allocate_phys_frame(), None);
        assert_eq!(allocator.free_frame_count(), 0);
        assert_eq!(allocator.free_phys_frame(PhysAddr(0)), Ok(()));
        assert_eq!(
            allocator.free_phys_frame(PhysAddr(0)),
            Err(AllocError::DoubleFree)
        );
        assert_eq!(
            allocator.free_phys_frame(PhysAddr(PAGE_SIZE)),
            Err(AllocError::ReservedFrame)
        );
        assert_eq!(allocator.free_frame_count(), 1);
    }

    // --- Phase 4.4: Limine boot memory bootstrap ---

    use auralis_memory::limine::{
        compute_kernel_physical_range, convert_limine_entry, convert_region, initialize_allocator,
        validate_base_revision_tag, validate_entry_array, validate_entry_count,
        validate_entry_pointer, validate_response_pointer, BootMemoryMap, BootstrapError,
        LimineExecutableAddressResponse, LimineMemmapEntry, LIMINE_EXECUTABLE_ADDRESS_REQUEST_ID,
        LIMINE_MEMMAP_REQUEST_ID,
    };
    use auralis_memory::{LIMINE_BASE_REVISION, LIMINE_COMMON_MAGIC_0, LIMINE_COMMON_MAGIC_1};

    fn limine_entry(base: u64, length: u64, entry_type: u64) -> LimineMemmapEntry {
        LimineMemmapEntry {
            base,
            length,
            entry_type,
        }
    }

    fn usable_entry(base: u64, length: u64) -> LimineMemmapEntry {
        limine_entry(base, length, auralis_memory::types::LIMINE_MEMMAP_USABLE)
    }

    #[test]
    fn limine_abi_constants_and_layouts_match_vendored_v12_12_0() {
        assert_eq!(core::mem::size_of::<LimineMemmapEntry>(), 24);
        assert_eq!(
            core::mem::size_of::<auralis_memory::limine::LimineMemmapResponse>(),
            24
        );
        assert_eq!(
            core::mem::size_of::<auralis_memory::limine::LimineMemmapRequest>(),
            48
        );
        assert_eq!(core::mem::size_of::<LimineExecutableAddressResponse>(), 24);
        assert_eq!(
            core::mem::size_of::<auralis_memory::limine::LimineExecutableAddressRequest>(),
            48
        );
        assert_eq!(
            LIMINE_MEMMAP_REQUEST_ID,
            [
                LIMINE_COMMON_MAGIC_0,
                LIMINE_COMMON_MAGIC_1,
                0x67cf3d9d378a806f,
                0xe304acdfc50c3c62,
            ]
        );
        assert_eq!(
            LIMINE_EXECUTABLE_ADDRESS_REQUEST_ID,
            [
                LIMINE_COMMON_MAGIC_0,
                LIMINE_COMMON_MAGIC_1,
                0x71ba76863cc55f63,
                0xb2644a48c516a487,
            ]
        );
        assert_eq!(
            LIMINE_BASE_REVISION,
            [0xf9562b2d5c95a6c8, 0x6a7b384944536bdc, 6,]
        );
    }

    #[test]
    fn limine_conversion_preserves_types_and_marks_only_usable_memory_available() {
        let cases = [
            (0u64, MemoryType::Usable),
            (1, MemoryType::Reserved),
            (2, MemoryType::AcpiReclaimable),
            (3, MemoryType::AcpiNvs),
            (4, MemoryType::BadMemory),
            (5, MemoryType::BootloaderReclaimable),
            (6, MemoryType::ExecutableAndModules),
            (7, MemoryType::Framebuffer),
            (8, MemoryType::ReservedMapped),
            (0xdead_beef, MemoryType::Unknown(0xdead_beef)),
        ];
        for (raw_type, expected_type) in cases {
            let entry = limine_entry(2 * PAGE_SIZE as u64, PAGE_SIZE as u64, raw_type);
            let region = convert_limine_entry(&entry).expect("aligned entry converts");
            assert_eq!(region.base, PhysAddr(2 * PAGE_SIZE));
            assert_eq!(region.length, PAGE_SIZE);
            assert_eq!(region.memory_type, expected_type);
            assert_eq!(region.is_available(), raw_type == 0);
            assert_eq!(region.frame_range(), Ok((2, 3)));
        }

        // DeviceMemory has no Limine raw discriminator but must remain
        // unavailable and conservatively outward-aligned when supplied to the
        // production converter directly.
        let device = convert_region(0x3001, 1, MemoryType::DeviceMemory).expect("converts");
        assert_eq!(device.base, PhysAddr(0x3000));
        assert_eq!(device.length, PAGE_SIZE);
        assert_eq!(device.memory_type, MemoryType::DeviceMemory);
        assert!(!device.is_available());
        assert_eq!(device.frame_range(), Ok((3, 4)));

        for reclaimable_raw in [2u64, 5] {
            assert!(
                !convert_limine_entry(&limine_entry(0x1000, PAGE_SIZE as u64, reclaimable_raw))
                    .expect("converts")
                    .is_available(),
                "reclaimable Limine memory must stay unavailable until deliberate reclamation"
            );
        }
    }

    #[test]
    fn limine_conversion_handles_unaligned_boundaries_without_exposing_partial_frames() {
        // Usable [0x1001, 0x3fff) is rounded inward to exactly frame 2.
        let usable = convert_limine_entry(&limine_entry(0x1001, 0x2ffe, 0)).expect("converts");
        assert_eq!(usable.base, PhysAddr(0x2000));
        assert_eq!(usable.length, PAGE_SIZE);
        assert_eq!(usable.frame_range(), Ok((2, 3)));
        assert!(usable.is_available());

        // A usable byte range that contains no complete frame is reduced to
        // an empty aligned region and exposes no partial frame.
        let tiny = convert_limine_entry(&limine_entry(0x4001, 1, 0)).expect("converts");
        assert_eq!(tiny.base, PhysAddr(0x4000));
        assert_eq!(tiny.length, 0);
        assert_eq!(tiny.frame_range(), Ok((4, 4)));
        assert!(tiny.is_available());

        // Non-usable ranges are rounded outward so every touched frame stays
        // protected.
        let one_byte_reserved =
            convert_limine_entry(&limine_entry(0x5001, 1, 1)).expect("converts");
        assert_eq!(one_byte_reserved.base, PhysAddr(0x5000));
        assert_eq!(one_byte_reserved.length, PAGE_SIZE);
        assert_eq!(one_byte_reserved.frame_range(), Ok((5, 6)));
        assert!(!one_byte_reserved.is_available());

        let spanning_reserved =
            convert_limine_entry(&limine_entry(0x7001, 0x1ffe, 7)).expect("converts");
        assert_eq!(spanning_reserved.base, PhysAddr(0x7000));
        assert_eq!(spanning_reserved.length, 2 * PAGE_SIZE);
        assert_eq!(spanning_reserved.frame_range(), Ok((7, 9)));
        assert!(!spanning_reserved.is_available());

        // Initialize the allocator with a tiny usable entry next to a real
        // usable frame; the frame containing only the partial usable bytes
        // must not become allocatable.
        let entries = [
            limine_entry(0x4001, 1, 0),
            usable_entry(8 * PAGE_SIZE as u64, PAGE_SIZE as u64),
        ];
        let map = BootMemoryMap::<4>::from_raw_entries(&entries).expect("map validates");
        assert_eq!(map.available_frames(), 1);
        let mut allocator = FrameAllocator::<1>::new(0).expect("fits");
        let report =
            initialize_allocator(&mut allocator, &map, PhysAddr(0), PhysAddr(0)).expect("inits");
        assert_eq!(report.usable_region_count, 2);
        assert_eq!(report.available_frames, 1);
        assert_eq!(report.allocatable_frames, 1);
        assert_eq!(report.total_tracked_frames, 9);
        assert!(!allocator.is_frame_free(4));
        assert!(allocator.is_frame_allocated(4));
        assert!(allocator.is_frame_free(8));
        assert_eq!(allocator.allocate_frame(), Some(8));
        assert_eq!(allocator.allocate_frame(), None);
    }

    #[test]
    fn limine_conversion_rejects_malformed_entries_and_inconsistent_overlaps() {
        assert_eq!(
            convert_limine_entry(&limine_entry(0x1000, 0, 0)),
            Err(BootstrapError::ZeroLengthEntry)
        );
        assert_eq!(
            convert_limine_entry(&limine_entry(u64::MAX - 0xfff, 0x2000, 0)),
            Err(BootstrapError::AddressOverflow)
        );
        assert_eq!(
            convert_limine_entry(&limine_entry(MAX_PHYS_ADDR as u64, PAGE_SIZE as u64, 0)),
            Err(BootstrapError::EntryOutOfRange)
        );
        assert_eq!(
            convert_limine_entry(&limine_entry(
                (MAX_PHYS_ADDR - PAGE_SIZE) as u64,
                2 * PAGE_SIZE as u64,
                0
            )),
            Err(BootstrapError::EntryOutOfRange)
        );
        assert_eq!(
            convert_limine_entry(&limine_entry(
                (MAX_PHYS_ADDR - PAGE_SIZE) as u64,
                2 * PAGE_SIZE as u64,
                1
            )),
            Err(BootstrapError::EntryOutOfRange)
        );

        let empty: [LimineMemmapEntry; 0] = [];
        assert_eq!(
            BootMemoryMap::<4>::from_raw_entries(&empty).err(),
            Some(BootstrapError::EmptyMemoryMap)
        );
        assert_eq!(
            BootMemoryMap::<4>::from_raw_entries(&[
                usable_entry(0x1000, PAGE_SIZE as u64),
                usable_entry(0x2000, PAGE_SIZE as u64),
                usable_entry(0x3000, PAGE_SIZE as u64),
                usable_entry(0x4000, PAGE_SIZE as u64),
                usable_entry(0x5000, PAGE_SIZE as u64),
            ])
            .err(),
            Some(BootstrapError::EntryCapacityExceeded)
        );
        assert_eq!(
            BootMemoryMap::<4>::from_raw_entries(&[
                usable_entry(0x1000, PAGE_SIZE as u64),
                limine_entry(0x2000, 0, 0),
            ])
            .err(),
            Some(BootstrapError::ZeroLengthEntry)
        );

        for entries in [
            [
                usable_entry(0x1000, 2 * PAGE_SIZE as u64),
                usable_entry(0x2000, PAGE_SIZE as u64),
            ],
            [
                usable_entry(0x2000, PAGE_SIZE as u64),
                usable_entry(0x1000, 2 * PAGE_SIZE as u64),
            ],
            [
                usable_entry(0x1000, 3 * PAGE_SIZE as u64),
                usable_entry(0x2001, 2 * PAGE_SIZE as u64),
            ],
        ] {
            assert_eq!(
                BootMemoryMap::<4>::from_raw_entries(&entries).err(),
                Some(BootstrapError::OverlappingUsableRegions)
            );
        }

        for entries in [
            [
                usable_entry(0x1000, 2 * PAGE_SIZE as u64),
                limine_entry(0x2000, PAGE_SIZE as u64, 1),
            ],
            [
                limine_entry(0x2000, PAGE_SIZE as u64, 1),
                usable_entry(0x1000, 2 * PAGE_SIZE as u64),
            ],
            [
                usable_entry(0x3000, PAGE_SIZE as u64),
                limine_entry(0x3001, 1, 5),
            ],
        ] {
            assert_eq!(
                BootMemoryMap::<4>::from_raw_entries(&entries).err(),
                Some(BootstrapError::ContradictoryMemoryMapOverlap)
            );
        }

        // Non-usable entries are explicitly allowed to overlap each other and
        // may be unsorted.
        let non_usable_overlap = [
            limine_entry(0x3000, 2 * PAGE_SIZE as u64, 7),
            limine_entry(0x1000, 2 * PAGE_SIZE as u64, 5),
            limine_entry(0x2000, PAGE_SIZE as u64, 1),
            usable_entry(0x5000, PAGE_SIZE as u64),
        ];
        let map = BootMemoryMap::<8>::from_raw_entries(&non_usable_overlap).expect("valid overlap");
        assert_eq!(map.raw_entries(), &non_usable_overlap);
        assert_eq!(map.len(), 4);
        assert_eq!(map.usable_region_count(), 1);
        assert_eq!(map.reserved_region_count(), 3);
        assert_eq!(map.available_frames(), 1);
    }

    #[test]
    fn limine_boot_pointer_count_and_revision_validation_rejects_malformed_data() {
        let loaded_tag = [LIMINE_BASE_REVISION[0], LIMINE_BASE_REVISION[2], 0];
        assert_eq!(validate_base_revision_tag(loaded_tag), Ok(()));
        assert_eq!(
            validate_base_revision_tag(LIMINE_BASE_REVISION),
            Err(BootstrapError::UnsupportedBaseRevision)
        );
        assert_eq!(
            validate_base_revision_tag([LIMINE_BASE_REVISION[0], LIMINE_BASE_REVISION[1], 0]),
            Err(BootstrapError::UnsupportedBaseRevision)
        );
        assert_eq!(
            validate_base_revision_tag([LIMINE_BASE_REVISION[0], 5, 0]),
            Err(BootstrapError::UnsupportedBaseRevision)
        );
        assert_eq!(
            validate_base_revision_tag([LIMINE_BASE_REVISION[0], LIMINE_BASE_REVISION[2], 1]),
            Err(BootstrapError::UnsupportedBaseRevision)
        );
        assert_eq!(
            validate_base_revision_tag([0, LIMINE_BASE_REVISION[2], 0]),
            Err(BootstrapError::UnsupportedBaseRevision)
        );

        assert_eq!(
            validate_response_pointer(0, 24),
            Err(BootstrapError::NullPointer)
        );
        assert_eq!(
            validate_response_pointer(0x1004, 24),
            Err(BootstrapError::MisalignedPointer)
        );
        assert_eq!(
            validate_response_pointer(0x0000_8000_0000_0000, 24),
            Err(BootstrapError::NonCanonicalPointer)
        );
        assert_eq!(
            validate_response_pointer(0xffff_ffff_ffff_f000, 0x2000),
            Err(BootstrapError::PointerOverflow)
        );
        assert_eq!(
            validate_response_pointer(0x0000_7fff_ffff_f000, 0x1000),
            Ok(())
        );
        assert_eq!(
            validate_response_pointer(0x0000_7fff_ffff_f000, 0x1008),
            Err(BootstrapError::NonCanonicalPointer)
        );
        assert_eq!(validate_response_pointer(0x1000, 24), Ok(()));
        assert_eq!(validate_response_pointer(0xffff_8000_0000_1000, 24), Ok(()));

        assert_eq!(
            validate_entry_count(0, 4),
            Err(BootstrapError::EmptyMemoryMap)
        );
        assert_eq!(validate_entry_count(4, 4), Ok(4));
        assert_eq!(
            validate_entry_count(5, 4),
            Err(BootstrapError::EntryCapacityExceeded)
        );
        assert_eq!(
            validate_entry_count(u64::MAX, 4),
            Err(BootstrapError::EntryCapacityExceeded)
        );

        assert_eq!(
            validate_entry_array(0, 1, 4),
            Err(BootstrapError::NullPointer)
        );
        assert_eq!(
            validate_entry_array(0x1004, 1, 4),
            Err(BootstrapError::MisalignedPointer)
        );
        assert_eq!(
            validate_entry_array(0x0000_8000_0000_0000, 1, 4),
            Err(BootstrapError::NonCanonicalPointer)
        );
        assert_eq!(
            validate_entry_array(0xffff_ffff_ffff_fff8, 2, 4),
            Err(BootstrapError::PointerOverflow)
        );
        assert_eq!(
            validate_entry_array(0, 0, 4),
            Err(BootstrapError::EmptyMemoryMap)
        );
        assert_eq!(
            validate_entry_array(0x1000, 5, 4),
            Err(BootstrapError::EntryCapacityExceeded)
        );
        assert_eq!(validate_entry_array(0x1000, 2, 4), Ok(2));
        assert_eq!(validate_entry_array(0xffff_8000_0000_1000, 4, 4), Ok(4));

        assert_eq!(validate_entry_pointer(0), Err(BootstrapError::NullPointer));
        assert_eq!(
            validate_entry_pointer(0x1004),
            Err(BootstrapError::MisalignedPointer)
        );
        assert_eq!(
            validate_entry_pointer(0x0000_8000_0000_0000),
            Err(BootstrapError::NonCanonicalPointer)
        );
        assert_eq!(
            validate_entry_pointer(0xffff_ffff_ffff_fff8),
            Err(BootstrapError::PointerOverflow)
        );
        assert_eq!(validate_entry_pointer(0x2000), Ok(()));
        assert_eq!(validate_entry_pointer(0xffff_8000_0000_2000), Ok(()));
    }

    #[test]
    fn limine_bootstrap_initializes_allocator_reserves_kernel_and_protects_unavailable_frames() {
        // Deliberately unsorted map with allowed overlapping non-usable entries.
        let entries = [
            limine_entry(22 * PAGE_SIZE as u64, PAGE_SIZE as u64, 0x99),
            limine_entry(16 * PAGE_SIZE as u64, 3 * PAGE_SIZE as u64, 7),
            usable_entry(4 * PAGE_SIZE as u64, 8 * PAGE_SIZE as u64),
            limine_entry(14 * PAGE_SIZE as u64, 4 * PAGE_SIZE as u64, 5),
            limine_entry(2 * PAGE_SIZE as u64, PAGE_SIZE as u64, 1),
        ];
        let map = BootMemoryMap::<8>::from_raw_entries(&entries).expect("map validates");
        assert_eq!(map.raw_entries(), &entries);
        assert_eq!(map.len(), 5);
        assert_eq!(map.usable_region_count(), 1);
        assert_eq!(map.reserved_region_count(), 4);
        assert_eq!(map.available_frames(), 8);

        let virtual_base = 0xffff_ffff_8000_0000u64;
        let executable = LimineExecutableAddressResponse {
            revision: 0,
            physical_base: 6 * PAGE_SIZE as u64,
            virtual_base,
        };
        let (kernel_start, kernel_end) = compute_kernel_physical_range(
            virtual_base,
            virtual_base + 2 * PAGE_SIZE as u64,
            &executable,
        )
        .expect("kernel range valid");
        assert_eq!(kernel_start, PhysAddr(6 * PAGE_SIZE));
        assert_eq!(kernel_end, PhysAddr(8 * PAGE_SIZE));

        let mut allocator = FrameAllocator::<1>::new(0).expect("fits");
        let report = initialize_allocator(&mut allocator, &map, kernel_start, kernel_end)
            .expect("allocator initializes");
        assert_eq!(report.entry_count, 5);
        assert_eq!(report.usable_region_count, 1);
        assert_eq!(report.reserved_region_count, 4);
        assert_eq!(report.capacity_frames, 64);
        assert_eq!(report.total_tracked_frames, 23);
        assert_eq!(report.available_frames, 8);
        assert_eq!(report.reserved_frames, 17);
        assert_eq!(report.allocatable_frames, 6);
        assert_eq!(report.kernel_start, PhysAddr(6 * PAGE_SIZE));
        assert_eq!(report.kernel_end, PhysAddr(8 * PAGE_SIZE));

        let reserved_frames = [
            2usize, 6, 7, 14, 15, 16, 17, 18, 22, 0usize, 1, 3, 12, 13, 19, 20, 21,
        ];
        for frame in reserved_frames {
            assert!(
                allocator.is_frame_reserved(frame),
                "frame {frame} must be permanently reserved"
            );
            assert!(allocator.is_frame_allocated(frame));
            assert!(!allocator.is_frame_free(frame));
            assert_eq!(allocator.free_frame(frame), Err(AllocError::ReservedFrame));
        }
        for hole in [0usize, 1, 3, 12, 13, 19, 20, 21] {
            assert!(
                allocator.is_frame_reserved(hole),
                "hole {hole} must be permanently reserved after fix"
            );
            assert!(allocator.is_frame_allocated(hole));
            assert!(!allocator.is_frame_free(hole));
        }

        let mut allocated = Vec::new();
        while let Some(frame) = allocator.allocate_frame() {
            allocated.push(frame);
        }
        assert_eq!(allocated, vec![4, 5, 8, 9, 10, 11]);
        assert_eq!(allocator.free_frame_count(), 0);
        assert_eq!(allocator.allocate_frame(), None);
        assert_eq!(allocator.free_frame(4), Ok(()));
        assert_eq!(allocator.free_frame(4), Err(AllocError::DoubleFree));
        assert_eq!(allocator.free_frame(6), Err(AllocError::ReservedFrame));
    }

    #[test]
    fn limine_allocator_aligns_unaligned_kernel_ranges_and_zero_length_range() {
        let entries = [usable_entry(0, 8 * PAGE_SIZE as u64)];
        let map = BootMemoryMap::<2>::from_raw_entries(&entries).expect("valid map");

        let mut allocator = FrameAllocator::<1>::new(0).expect("fits");
        let report = initialize_allocator(
            &mut allocator,
            &map,
            PhysAddr(PAGE_SIZE + 1),
            PhysAddr(4 * PAGE_SIZE - 1),
        )
        .expect("initializes");
        assert_eq!(report.kernel_start, PhysAddr(PAGE_SIZE));
        assert_eq!(report.kernel_end, PhysAddr(4 * PAGE_SIZE));
        assert_eq!(report.reserved_frames, 3);
        assert_eq!(report.allocatable_frames, 5);
        for frame in 1..=3 {
            assert!(allocator.is_frame_reserved(frame));
            assert_eq!(allocator.free_frame(frame), Err(AllocError::ReservedFrame));
        }
        for frame in [0usize, 4, 5, 6, 7] {
            assert!(allocator.is_frame_free(frame));
        }

        let mut empty_kernel = FrameAllocator::<1>::new(0).expect("fits");
        let report = initialize_allocator(&mut empty_kernel, &map, PhysAddr(0), PhysAddr(0))
            .expect("initializes");
        assert_eq!(report.kernel_start, PhysAddr(0));
        assert_eq!(report.kernel_end, PhysAddr(0));
        assert_eq!(report.reserved_frames, 0);
        assert_eq!(report.allocatable_frames, 8);
    }

    #[test]
    fn limine_allocator_capacity_boundaries_and_failed_init_leave_state_uncorrupted() {
        let entries = [
            limine_entry(PAGE_SIZE as u64, PAGE_SIZE as u64, 1),
            usable_entry(2 * PAGE_SIZE as u64, 4 * PAGE_SIZE as u64),
        ];
        let map = BootMemoryMap::<4>::from_raw_entries(&entries).expect("valid map");
        let mut allocator = FrameAllocator::<1>::new(0).expect("fits");
        let report = initialize_allocator(
            &mut allocator,
            &map,
            PhysAddr(4 * PAGE_SIZE),
            PhysAddr(5 * PAGE_SIZE),
        )
        .expect("initializes");
        assert_eq!(report.total_tracked_frames, 6);
        // Frame 0 is an uncovered tracked hole, frame 1 is the Reserved
        // entry, and frame 4 is the kernel image: all three are permanently
        // reserved.
        assert_eq!(report.reserved_frames, 3);
        assert_eq!(report.allocatable_frames, 3);
        assert!(allocator.is_frame_reserved(0));
        assert_eq!(allocator.free_frame(0), Err(AllocError::ReservedFrame));
        assert_eq!(allocator.allocate_frame(), Some(2));
        assert_eq!(allocator.free_frame_count(), 2);

        let snapshot = (
            allocator.total_frame_count(),
            allocator.reserved_frame_count(),
            allocator.free_frame_count(),
            allocator.is_frame_free(2),
            allocator.is_frame_free(3),
            allocator.is_frame_allocated(2),
            allocator.is_frame_reserved(1),
            allocator.is_frame_reserved(4),
            allocator.is_frame_reserved(0),
        );
        assert_eq!(snapshot, (6, 3, 2, false, true, true, true, true, true));

        let overflow_entries = [usable_entry(0, 65 * PAGE_SIZE as u64)];
        let overflow_map =
            BootMemoryMap::<2>::from_raw_entries(&overflow_entries).expect("valid conversion");
        assert_eq!(
            initialize_allocator(&mut allocator, &overflow_map, PhysAddr(0), PhysAddr(0)),
            Err(BootstrapError::Allocator(AllocError::CapacityExceeded))
        );
        assert_eq!(
            (
                allocator.total_frame_count(),
                allocator.reserved_frame_count(),
                allocator.free_frame_count(),
                allocator.is_frame_free(2),
                allocator.is_frame_free(3),
                allocator.is_frame_allocated(2),
                allocator.is_frame_reserved(1),
                allocator.is_frame_reserved(4),
                allocator.is_frame_reserved(0),
            ),
            snapshot
        );

        assert_eq!(
            initialize_allocator(
                &mut allocator,
                &map,
                PhysAddr(5 * PAGE_SIZE),
                PhysAddr(4 * PAGE_SIZE),
            ),
            Err(BootstrapError::InvalidKernelRange)
        );
        assert_eq!(
            initialize_allocator(
                &mut allocator,
                &map,
                PhysAddr(MAX_PHYS_ADDR - PAGE_SIZE),
                PhysAddr(MAX_PHYS_ADDR + PAGE_SIZE),
            ),
            Err(BootstrapError::InvalidKernelRange)
        );
        assert_eq!(
            initialize_allocator(
                &mut allocator,
                &map,
                PhysAddr(63 * PAGE_SIZE),
                PhysAddr(65 * PAGE_SIZE),
            ),
            Err(BootstrapError::Allocator(AllocError::CapacityExceeded))
        );
        assert_eq!(
            (
                allocator.total_frame_count(),
                allocator.reserved_frame_count(),
                allocator.free_frame_count(),
                allocator.is_frame_free(2),
                allocator.is_frame_free(3),
                allocator.is_frame_allocated(2),
                allocator.is_frame_reserved(1),
                allocator.is_frame_reserved(4),
                allocator.is_frame_reserved(0),
            ),
            snapshot
        );
        assert_eq!(allocator.free_frame(2), Ok(()));

        let full_entries = [usable_entry(0, 64 * PAGE_SIZE as u64)];
        let full_map = BootMemoryMap::<2>::from_raw_entries(&full_entries).expect("valid");
        let mut exact = FrameAllocator::<1>::new(0).expect("fits");
        let report = initialize_allocator(&mut exact, &full_map, PhysAddr(0), PhysAddr(0))
            .expect("exact capacity fits");
        assert_eq!(report.capacity_frames, 64);
        assert_eq!(report.total_tracked_frames, 64);
        assert_eq!(report.allocatable_frames, 64);
        for expected in 0..64usize {
            assert_eq!(exact.allocate_frame(), Some(expected));
        }
        assert_eq!(exact.allocate_frame(), None);
        assert_eq!(exact.free_frame_count(), 0);
    }

    #[test]
    fn limine_kernel_physical_range_uses_bootloader_response_and_rejects_invalid_ranges() {
        let virtual_base = 0xffff_ffff_8000_0000u64;
        let physical_base = 0x20_0000u64;
        let executable = LimineExecutableAddressResponse {
            revision: 0,
            physical_base,
            virtual_base,
        };
        assert_eq!(
            compute_kernel_physical_range(
                virtual_base + 0x1000,
                virtual_base + 0x5000,
                &executable,
            ),
            Ok((
                PhysAddr((physical_base + 0x1000) as usize),
                PhysAddr((physical_base + 0x5000) as usize),
            ))
        );

        let above_limit = LimineExecutableAddressResponse {
            revision: 0,
            physical_base: MAX_PHYS_ADDR as u64 + 1,
            virtual_base,
        };
        assert_eq!(
            compute_kernel_physical_range(virtual_base, virtual_base + 0x1000, &above_limit),
            Err(BootstrapError::InvalidExecutableAddress)
        );

        assert_eq!(
            compute_kernel_physical_range(virtual_base, virtual_base, &executable),
            Err(BootstrapError::InvalidKernelRange)
        );
        assert_eq!(
            compute_kernel_physical_range(
                virtual_base + 0x2000,
                virtual_base + 0x1000,
                &executable
            ),
            Err(BootstrapError::InvalidKernelRange)
        );
        assert_eq!(
            compute_kernel_physical_range(
                virtual_base - PAGE_SIZE as u64,
                virtual_base + PAGE_SIZE as u64,
                &executable
            ),
            Err(BootstrapError::InvalidKernelRange)
        );

        let near_top = LimineExecutableAddressResponse {
            revision: 0,
            physical_base: (MAX_PHYS_ADDR - PAGE_SIZE) as u64,
            virtual_base,
        };
        assert_eq!(
            compute_kernel_physical_range(
                virtual_base,
                virtual_base + 2 * PAGE_SIZE as u64,
                &near_top
            ),
            Err(BootstrapError::InvalidKernelRange)
        );

        let overflow = LimineExecutableAddressResponse {
            revision: 0,
            physical_base: MAX_PHYS_ADDR as u64,
            virtual_base: 0,
        };
        assert_eq!(
            compute_kernel_physical_range(0xffff_ffff_8000_0000, 0xffff_ffff_8000_1000, &overflow),
            Err(BootstrapError::AddressOverflow)
        );
    }
}
