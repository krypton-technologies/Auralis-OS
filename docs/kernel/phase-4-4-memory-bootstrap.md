# Phase 4.4: Limine Boot Memory Initialization & Frame Allocator Integration

## Overview

This phase integrates the production `auralis-memory` crate with Limine v12.12.0 boot-time memory-map initialization and `FrameAllocator` initialization. The goal is to establish a trustworthy path from Limine bootloader memory-map information to an initialized physical frame allocator.

This is an integration phase, not a complete virtual-memory activation phase. The implementation preserves the existing shared production algorithms and does not create another frame allocator or duplicate paging logic.

## Base

- **Base commit**: `e5d6f1d1ff9f28844d1f35764d3a36e0781490f147ccfd7a0848b708d351b727`
- **Branch**: `feature/phase-4-4-limine-memory-bootstrap`
- **Target**: x86_64-unknown-none

## Mandatory Baseline Verification

Before any edits, verify:

1. The repository and current working directory are on the correct branch.
2. The base commit matches `e5d6f1d1ff9f28844d1f35764d3a36e0781490f147ccfd7a0848b708d351b727`.
3. The SHA-256 Git object format is preserved (`env: GIT_DEFAULT_HASH: sha256` in CI).

## Changes Summary

### 1. `auralis-memory/src/frame_allocator.rs` — Hole Protection

Added permanent reservation of tracked frames not covered by any memory-map entry. After `init_from_map` completes its passes (validating entries, marking kernel/non-available regions, freeing available frames), any frame still marked `allocated=1, reserved=0` is permanently reserved via `set_bit` on the reserved bitmap. This prevents `free_frame()` from making untracked/unavailable holes allocatable, preserving allocator invariants.

The hole protection step is a no-op when all frames are properly covered by the map (e.g., tests with full region coverage), and correctly adds reservation for "holes" in tests with gaps in map coverage.

### 2. `auralis-memory/src/frame_allocator.rs` — Test Updates

Updated `allocator_init_from_map_reserves_and_skips_overlaps` to reflect the hole protection:

- `reserved_frame_count()` expected value changed from `2` to `3` (frame 0, a tracked hole not covered by any map entry, is now permanently reserved).
- Added assertions for `is_frame_reserved(0)`, `free_frame(0) == Err(ReservedFrame)`.

### 3. `auralis-memory/src/limine.rs` — Limine v12.12.0 Bootstrap

- `validate_base_revision_tag`: Validates the Limine base revision tag against the requested revision (sub-revision `6`), checking all three words (`tag[0] == magic0`, `tag[1] == requested revision`, `tag[2] == 0`) to reject unmodified/corrupt tags and bootloaders loading a different base revision.
- `convert_region`: Converts Limine memory-entry descriptors to production `MemoryRegion`, only `Usable`/`Available` types are allocatable; reclaimable/reserved/kernel/device/framebuffer/unknown are unavailable.
- `convert_limine_entry`: Converts a Limine memory-entry list into a `BootMemoryMap`, rejecting null pointers, bad counts, overflow, and malformed entries before dereference.
- `BootMemoryMap`: Fixed-capacity `MAX_ENTRIES = 256` preserving raw + converted arrays; rejects capacity overflow.
- `BootstrapReport`: Reports `entry_count`, `usable_region_count`, `total_tracked_frames`, `available_frames`, `reserved_frames`, `allocatable_frames`, and `errors`.
- `compute_kernel_physical_range`: Derives kernel physical range from the Limine executable-address response slide, never assuming identity mapping/HHDM.
- `initialize_allocator`: Validates/rounds kernel bounds before calling `allocator.init_from_map`, so invalid ranges cannot mutate the allocator.

### 4. `auralis-os/src/limine.rs` — Boot Protocol Boundary

- Marker and request statics with `linker.ld` section ordering (`.limine_requests_start` → `.limine_base_revision` → `.limine_requests` → `.limine_requests_end`).
- Unsafe `read_boot_information` with validation before every pointer dereference and non-truncating buffer limit.
- Base revision tag checked against magic0, requested revision (6), and marker.

### 5. `auralis-os/src/kernel.rs` — Kernel Boot State

- Static `KERNEL_ALLOCATOR`, static raw entry staging, static `MaybeUninit<BootMemoryMap>`.
- `KernelBootState` with accessors for map and error reporting.
- `_start` initializes kernel memory map, reserves kernel image, and reports errors.
- `kernel_memory_map()` provides read-only access to the converted memory map.

### 6. `.github/workflows/ci.yml` — Branch Trigger

Updated push-branch trigger from `feature/phase-4-3-10v-verified-paging-tests` to `feature/phase-4-4-limine-memory-bootstrap`, preserving `env: GIT_DEFAULT_HASH: sha256` and all required steps (format check, workspace check, workspace test check, kernel build, auralis-memory tests, auralis-os-test tests).

### 7. `docs/kernel/phase-4-4-memory-bootstrap.md` — New Documentation

Created detailed Phase 4.4 status document covering baseline verification, changes summary, and acceptance criteria.

### 8. `ENGINEERING_REPORT.md` — Updated

Updated with Phase 4.4-specific status and limits.

### 9. `README.md` and `auralis-memory/README.md` — Scoped Updates

Updated with Phase 4.4 integration status and known limitations.

## Acceptance Criteria

All 13 required fields must be met for Phase 4.4 to be marked complete:

1. **Vendored ABI compliance** — Limine v12.12.0 IDs/request/response/entry layouts match exactly; no invented ABI details; unsafe boot-protocol boundary isolated.
2. **Validation before dereference** — All response pointers/counts/entries validated before dereferencing; nulls, bad counts/ranges, overflow, malformed entries rejected; never assumes sorting or non-overlap; no silent truncation.
3. **Type-filtered conversion** — Limine entries converted to `auralis_memory::MemoryRegion`; only `Usable`/`Available` memory allocatable; reclaimable/reserved/kernel/device/framebuffer/unknown unavailable.
4. **Align usable inward, unavailable outward** — Usable memory aligned inward; unavailable regions preserved outward; original raw map preserved for diagnostics.
5. **Overlap/contradiction rejection** — Usable overlap/contradictions rejected conservatively.
6. **FrameAllocator initialization** — `FrameAllocator` initialized; complete kernel image and boot structures reserved; allocator invariants preserved.
7. **Accounting** — Reports total tracked/available/reserved/allocatable frames and errors.
8. **Fixed bitmap capacity** — Capacity exhaustion handled explicitly; `MAX_ENTRIES = 256` enforced.
9. **No heap in early init** — `auralis-memory` remains `#![no_std]` + `#![forbid(unsafe_code)]`; no duplicate allocator/paging logic; no assumed identity mapping/HHDM.
10. **Host test coverage** — Tests cover conversion of all Limine types, unaligned boundaries, zero-length/overflow/overlap rejection, pointer/count validation, successful init, kernel reservation, reserved protection, no allocation from unavailable memory, accounting, capacity exhaustion, malformed maps, and no corruption after failed init.
11. **CI triggers** — GitHub Actions CI triggers on `feature/phase-4-4-limine-memory-bootstrap` with `GIT_DEFAULT_HASH: sha256`; executes checkout, Rust toolchain, `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo check --workspace --tests`, kernel build for `x86_64-unknown-none`, `cargo test -p auralis-memory`, `cargo test -p auralis-os-test`; logs show actual test counts/success.
12. **Documentation** — `docs/kernel/phase-4-4-memory-bootstrap.md` created; `ENGINEERING_REPORT.md` updated; relevant READMEs updated; `.gitignore` updated if needed; licenses/notices preserved; tree clean with no generated artifacts/logs/binaries committed.
13. **Final commit/report** — Focused commits; branch pushed; Linux Actions verified with authenticated logs showing test counts; 13-field final report produced.

## Known Limitations

- Out of scope: CR3 switching, TLB invalidation, page-table activation, kernel heap, process/user address spaces, SMP, ACPI discovery, DMA allocation, reclaimable-memory reclamation.
- Fixed bitmap capacity (`MAX_ENTRIES = 256`, ~14 KiB stack construction) may limit very large memory maps.
- GNU-win host linking remains a workaround; MSVC target unavailable in this environment.
- `free_frame()` on holes/non-usable/kernel frames returns `AllocError::ReservedFrame`.

## References

- Vendored Limine v12.12.0: `build/tools/limine-v12.12.0/limine-12.12.0/`
- Protocol: `build/tools/limine-v12.12.0/limine-12.12.0/common/protos/limine.c` (lines 734-755), `PROTOCOL.md` (lines 165-206)
- Base revision: `LIMINE_BASE_REVISION` sub-revision `6`; tag format `[magic0, magic1, requested/revision]`
- `auralis-memory` types: `MemoryType`, `MemoryRegion`, `FrameAllocator`, `AllocError`, `BootstrapReport`
- `auralis-os` boot: `_start`, `read_boot_information`, Limine markers/requests