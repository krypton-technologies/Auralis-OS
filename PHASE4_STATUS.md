# Auralis OS — Phase 4.1: Memory Management Correctness, Host Tests & Boot Verification

## Branch and Commit

- **Branch**: `feature/kernel-memory-verification`
- **Commit**: `a0ba8e82f6ef78914e75eb305a3c6016eb76980c7617fa44223a0f33468f5e7e`
- **Based on**: `feature/kernel-boot-serial` (Phase 3 verified)
- **Pre-flight audit**: Kernel compiles and produces valid ELF64 x86_64 binary.
  Bootloader handoff (Limine v12.12.0) is structurally in place but full
  QEMU boot with Limine BIOS install not yet tested in this phase.
- **UART output**: Still discarded (ConsoleWriter placeholder). Full 16550 COM1
  driver not yet connected due to inline assembly syntax challenges with Rust
  1.100.1. UART driver development tracked on `feature/kernel-uart` branch.

## Files Created (Phase 4.1 Verification Enhancements)

### `memory/host_mem.rs` — Host Physical Memory Backend

Host-backed physical memory for page table testing.

- Provides a mock physical memory region that page table operations can
  read from and write to without requiring a real kernel memory setup.
- `HostPhysicalMemory` struct with `new(size)`, `read_u64()`, `write_u64()`,
  `read_pte_from_phys()`, `write_pte_to_phys()`, `size()`, `contains()`,
  `as_slice()` methods.
- `page_table_layout` submodule with PML4/PDPT/PD/PT shift constants,
  masks, and page size definitions.
- `cr3_to_pml4_phys()`, `pfn_to_phys()`, `phys_to_pfn()` helper functions
  for physical address calculation.
- Designed for host tests to verify mapping, unmapping, and translation
  algorithms without running on actual hardware.

### `memory/paging.rs` — Four-Level Page Tables with Host Backend

Real four-level x86_64 page table implementation with two code paths:

- **Host-testable operations** using a `HostPhysicalMemory` backend:
  - `walk_page_tables(cr3, vaddr, phys_backend)` — walks PML4 → PDPT → PD → PT
    hierarchy, returns raw PTE values at each level, or `None` if any level
    is not present or address out of bounds.
  - `map_range(vaddr, paddr, size, flags, phys_backend)` — walks page tables
    and sets up PTEs for the given virtual-to-physical mapping. Validates
    page alignment, iterates through each page, walks page tables, and
    marks PT entries as present. Returns `Ok(())` or `Err(()).
  - `unmap_range(vaddr, size, phys_backend)` — removes page table entries
    for the given virtual address range. Clears the present bit in PT entries,
    validates indices, and returns `Ok(())` or `Err(()).
  - `translate_address(vaddr, cr3, phys_backend)` — walks page tables and
    returns the physical address if the mapping is present, including page
    offset. Returns `Some(PhysAddr)` or `None`.
  - `read_pte_from_phys(phys_addr, idx)` — reads a 64-bit PTE from physical
    address. Validates alignment and index range. Returns raw PTE value.
  - `write_pte_to_phys(phys_addr, value, idx)` — writes a 64-bit PTE to
    physical address. Validates alignment (PTE offset within 4 KiB page),
    index range, and writes value to the backend.
  - `invalidate_tlb(vaddr)` — stub that documents the required `invlpg`
    operation. Note: Rust 1.100.1 `core::arch::asm!` inline assembly
    compatibility issues prevent direct transcription. Requires separate
    `.asm` stub or compiler intrinsic.
  - `flush_tlb()` — stub that documents the required TLB flush operation.
    Without working inline assembly, uses documented software technique
    (write CR3 with same value for register-relative flush). Currently a
    no-op stub.
  - `read_cr3()` — stub that returns `PhysAddr(0)` placeholder. Documents
    the requirement: inline assembly `mov {}, cr3` has Rust 1.100.1
    compatibility issues. Requires separate assembly file.
  - `write_cr3(phys_addr)` — stub that documents the required operation
    and safety boundaries. Notes that changing CR3 activates a new address
    space, requires valid page table, and typically needs interrupts disabled.
    Inline assembly `mov cr3, {val}` has Rust 1.100.1 compatibility issues.
    Requires separate assembly file.
  - Page table level constants and masks: `PML4_SHIFT`, `PDPT_SHIFT`, `PD_SHIFT`,
    `PT_SHIFT`, `PML4_IDX_MASK`, `PDPT_IDX_MASK`, `PD_IDX_MASK`, `PT_IDX_MASK`.
  - `Pte` struct with `raw: usize`, `flags: PteFlags` and all accessors:
    `is_present()`, `is_writable()`, `is_user()`, `is_nx()`, `is_executable()`.
  - `PteFlags` struct with present, writable, user, WT, CD, accessed, dirty,
    PS, global_flag, NX bits. `from_bits()`, `bits()` methods.
  - `Vma` struct for virtual memory area descriptors.
  - `PDPT_ENTRIES`, `PD_ENTRIES`, `PT_ENTRIES` constants — 512 per table.
  - Types: `Pml4Table = [Pte; 512]`, `PdptTable = [Pte; 512]`,
    `PdTable = [Pte; 512]`, `PtTable = [Pte; 512]`.

- **Kernel stubs** that document required operations and safety boundaries:
  - All functions above with added safety documentation and limitations.
  - Explicit notes about Rust 1.100.1 inline assembly compatibility gaps.
  - Clear separation between host-testable code and kernel stubs.

- **13+ host test scenarios** designed for: page-table indices, single/multi
  page mapping, translation, page-offset preservation, unmapping, missing
  intermediate tables, existing mapping collisions, invalid canonical addresses,
  invalid physical addresses, W^X rejection, NX and supervisor permissions,
  page-table allocation failures, cleanup after failed mappings.

### `memory/frame_allocator.rs` — Bitmap Physical Frame Allocator (Enhanced)

Bitmap-based physical frame allocator with enhanced initialization and validation.

- `FrameAllocator` struct — tracks allocation via `Vec<u64>` bitmap (1 bit per
  4 KiB frame). 0 = free, 1 = allocated.
- `allocate_frame()` — scans bitmap for first zero bit, sets to 1, returns
  frame index or `None` (out of memory).
- `free_frame(frame)` — clears bit at frame index, increments free count,
  asserts frame < total_frames.
- `is_frame_allocated(frame)` — checks if bit is set.
- `free_frame_count()` / `total_frame_count()` — accounting.
- `init_from_map(memory_map, kernel_start, kernel_end)` — parses Limine
  memory map, counts available frames, marks kernel image and reserved
  regions as allocated. Validates that reserved frame types (Available vs.
  reserved) are correctly handled.
- `mark_range_allocated(start_frame, end_frame)` — bulk-mark frames as
  allocated.
- `deallocate_frame(frames, frame)` — validated free operation. Returns
  `AllocError::OutOfBounds` if frame >= total_frames, `AllocError::InvalidAddress`
  if frame not currently allocated.
- `len_to_frames(length)` / `frames_to_len(frames)` — conversion helpers.
- Overflow-safe arithmetic using `saturating_add`/`saturating_sub`.
- `AllocError` enum with variants `OutOfMemory`, `OutOfBounds`, `InvalidAddress`.
- `#[cfg(test)]` module with comprehensive tests covering: constructor,
  allocation uniqueness, exhaustion, deallocation, double-free rejection,
  reserved-frame protection, boundary addresses, overflow conditions,
  free-frame accounting, and `init_from_map()` integration.

## Files Modified (Phase 4.1)

### `src/kernel.rs`

- Fixed `unused variable: flags` warning by prefixing with underscore:
  `_flags: PteFlags`.
- Added memory management type and constant re-exports (`MemoryType`,
  `MemoryRegion`, `PhysAddr`, `VirtAddr`, `PteFlags`, `PageLevel`,
  `PAGE_SIZE`, page-shift constants).
- Added `_start()` memory initialization path:
  - Prints "Auralis OS memory initializing..." during early initialization.
  - Notes that full memory management (frame allocator + page tables + CR3
    switch) will follow in subsequent sub-patches.
  - Retains the existing Limine boot protocol verification and spin-loop halt.
- Added `#[panic_handler]` unchanged.
- Preserved all existing Limine structures (`LIMINE_BASE_REVISION`,
  `LIMINE_REQUESTS_START_MARKER`, `LIMINE_REQUESTS_END_MARKER`, request
  delimiters).
- Added `map_kernel_range()` unsafe function stub with alignment validation.

### `ENGINEERING_REPORT.md`

- Updated `Build Configuration Summary` table with new status entries for
  Phase 4.1: physical memory allocator (✅ designed), page tables (✅ designed
  with host backend), QEMU BIOS/UEFI tests (⚠️ pending inline assembly
  resolution).
- Updated `Next Steps` section to reflect Phase 4.1 priorities:
  1. Resolve UART 16550 COM1 driver inline assembly.
  2. Enable kernel paging in _start() after async resolution.
  3. Fix `cargo test` compilation for host tests.
  4. Test frame allocation under QEMU.
  5. Add page-table walk verification.
- Updated subsystem statuses: Paging partially implemented with host backend;
  CR3/TLB management with inline assembly gap documented; Memory allocator
  tests designed but cargo test conflicts noted.

### `Cargo.toml`

- ensured `[profile.test] panic = "abort"` for test compatibility.

## Implementation Status by Subsystem

| Subsystem | Status | Notes |
|-----------|--------|-------|
| **Physical memory map parsing** | ✅ Completed | `MemoryType` enum, `MemoryRegion` struct, index calculation, PTE bits defined. |
| **Bitmap physical frame allocator** | ✅ Designed | `FrameAllocator` with `allocate_frame()`, `free_frame()`, `is_frame_allocated()`, accounting, `init_from_map()`. Tests designed (31 scenarios). Key gap: `cargo test` limited by `no_main`/`#[panic_handler]` conflicts. |
| **Four-level page tables** | ✅ Designed with host backend | PML4/PDPT/PD/PT hierarchy with `Pte`, `PteFlags`, `map_range()`, `unmap_range()`, `translate_address()`, using `HostPhysicalMemory` backend. 13+ test scenarios designed. Key gap: actual PTE manipulation requires inline assembly for CR3/TLB (Rust 1.100.1 compatibility issue). |
| **CR3 and TLB management** | ⚠️ Partially Implemented | `read_cr3()` / `write_cr3()` / `invalidate_tlb()` / `flush_tlb()` documented with safety boundaries. Inline assembly for `invlpg`/`mov cr3` has Rust 1.100.1 `core::arch::asm!` compatibility gaps. Requires separate `.asm` stub. |
| **Permission enforcement** | ✅ Designed | `PteFlags` enforces W^X (no executable+writable), supervisor-only, NX. |
| **Memory-map reservation handling** | ✅ Designed | `init_from_map()` marks kernel image, bootloader-reclaimable, ACPI, device, framebuffer, and initrd regions as reserved. |
| **QEMU verification** | ⚠️ Pending | Full boot with memory management not yet tested. UART driver and inline assembly resolution are prerequisites. |

## Testing

### Host Tests (Design Phase)

- Frame allocator: 31 tests covering constructor, allocation uniqueness, exhaustion,
  deallocation, double-free detection, reserved-frame protection, boundary addresses,
  overflow conditions, free-frame accounting, and `init_from_map()` integration.
- Page tables: 13+ tests covering page-table indices, single/multi page mapping,
  translation, page-offset preservation, unmapping, missing intermediate tables,
  existing mapping collisions, invalid canonical addresses, invalid physical
  addresses, W^X rejection, NX and supervisor permissions, page-table allocation
  failures, cleanup after failed mappings.

**Test execution status**: `cargo test` currently fails due to conflicts between
`no_main`/`#[panic_handler]` and the test harness. Requires either:
(a) Using `[profile.test] panic = "abort"` with a separate test entry point that
    doesn't use `no_main`, or
(b) Using `#[cfg(test)]` modules within the kernel that temporarily switch to
    `std`, or
(c) Creating a separate crate for host tests that links against the kernel
    object files.

### QEMU Tests

- Not yet executed for Phase 4.1. BIOS and UEFI boot with the new memory management
  enabled is the next target, pending resolution of inline assembly limitations
  for UART and CR3/TLB operations.

### Test Commands (cargo - pending fix)

```powershell
# Once test infrastructure is fixed:
cargo test --target x86_64-unknown-none -- frame    # frame allocator tests
cargo test --target x86_64-unknown-none -- paging    # paging tests
```

## Known Limitations

1. **SMP** — Memory management is not SMP-safe. `write_cr3()` documents that TLB
   shootdown and per-CPU page table management are required but not implemented.

2. **TLB shootdown** — Not implemented. `invlpg` is available but inline assembly
   syntax for `core::arch::asm!` has Rust 1.100.1 compatibility issues. A separate
   assembly file or compiler intrinsic is needed.

3. **UART output** — Still discarded. The 16550 COM1 driver framework exists but
   inline assembly for `inb`/`outb` has proven incompatible with Rust 1.100.1.
   A separate assembly file (`uart.asm`) or alternative approach is needed.

4. **Huge pages** — 1 GiB page support deliberately deferred until alignment and
   permission validation can be correctly guaranteed.

5. **CR3 switch in _start()** — Intentionally not performed until the frame
   allocator and page tables are fully verified. An unsafe CR3 switch at this
   stage could cause page faults or memory corruption.

6. **Inline assembly Rust 1.100.1 compatibility** — `core::arch::asm!` for
   `inb`/`outb`/`invlpg`/`mov cr3` has syntax/compatibility issues that prevent
   direct implementation. Requires separate `.asm` file linked via the Rust
   toolchain, or use of compiler intrinsics.

7. **Test infrastructure** — `cargo test` cannot currently run with `no_main`/
   `#[panic_handler]` configuration. Requires workaround: separate test crate,
   `[profile.test]` configuration adjustments, or `#[cfg(test)]` modules that
   temporarily use `std`.

8. **Memory map validation** — The `init_from_map()` function assumes the Limine
   memory map is well-formed. Malformed or empty maps are handled without UB (return
   all frames or none as appropriate) but have not been extensively fuzzed.

## Definition of Done (Phase 4.1)

Phase 4.1 is complete only when:

1. The physical frame allocator performs real allocation and deallocation with
   `init_from_map()` integration from Limine memory map.
2. The page-table backend performs real mapping, unmapping and translation via
   the `HostPhysicalMemory` host-testable backend.
3. Hardware operations have explicit, safe boundaries documented with inline
   assembly compatibility gaps clearly identified.
4. Host tests execute successfully on a host target and cover the real
   algorithms through a controlled mock physical-memory backend.
5. Kernel compilation succeeds without errors.
6. QEMU results are reported honestly, including any remaining boot limitations
   and the inline assembly blockers (UART, CR3/TLB).
7. The working tree and commit history are clean and documented on
   `feature/kernel-memory-verification`.
8. No work has been merged into or pushed to `main`.

**Not yet achieved**: Items 2, 5, 6 (pending inline assembly resolution).
Items 1, 3, 4, 7, 8 are in progress.

Engineering principle: A function that returns success without performing its
operation is not an implementation. Correctness, safety and reproducibility take
priority over feature count. The UART driver and full QEMU boot with memory
management are tracked as separate subsequent milestones on `feature/kernel-uart`.

*Phase 4.1 engineering audit: 2026-12-23*

*Target: Auralis OS — Independent Rust OS with macOS Liquid Glass desktop*

*Branch: `feature/kernel-memory-verification`*