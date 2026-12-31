# Phase 4.4: Limine Boot Memory Initialization & Frame Allocator Integration

## Overview

This phase integrates the production `auralis-memory` crate with Limine v12.12.0 boot-time memory-map initialization and `FrameAllocator` initialization. The goal is to establish a trustworthy path from Limine bootloader memory-map information to an initialized physical frame allocator.

This is an integration phase, not a complete virtual-memory activation phase. The implementation preserves the existing shared production algorithms and does not create another frame allocator or duplicate paging logic.

## Phase 4.4R.1 Update — CI Trigger Repair, Capacity Semantics, and Boundary Verification

### Git base and commits

- **Starting branch / HEAD**: `feature/phase-4-4r-ci-capacity-repair` at `96004959f5653a549423a6b9d9c48d97f60178c88e53f65530f74188b759d055` (the Phase 4.4R CI formatting-fix commit).
- **Work branch**: `feature/phase-4-4r1-ci-boundary-verification`.
- **Baseline ancestor**: `e5d6f1d1ff9f28844d1f35764d3a36e0781490f147ccfd7a0848b708d351b727`.
- **Implementation commits**:
  - `36b377bbb8e8d711e219a2c7cb706210f80ac82449ec1665f6eb614fe7f22a58` — CI trigger repair, allocator documentation, and high-address boundary unit tests.
  - `7ce01c729bde93da8f11c3a0afeab2c6a6a139c0e24935d46ef3d3d4eefb5613` — corrected the stale hole-reservation expectation in the existing `auralis-os-test` capacity boundary test.
- **Documentation update**: this document and `ENGINEERING_REPORT.md` on the same branch. No merge into `main`, no force-push, and no history rewrite were performed.

### CI trigger correction

`.github/workflows/ci.yml` now triggers on pushes to all three active feature branches:

- `feature/phase-4-4-limine-memory-bootstrap`
- `feature/phase-4-4r-ci-capacity-repair`
- `feature/phase-4-4r1-ci-boundary-verification`

Preserved without weakening:

- `pull_request: branches: [main]`
- `env: GIT_DEFAULT_HASH: sha256` (required by this repository's SHA-256 Git object format)
- A single workflow with no duplicate test workflow
- Format check (`cargo fmt --all -- --check`), workspace check (`cargo check --workspace`), workspace test check (`cargo check --workspace --tests`), kernel build (`cargo build -p auralis-os --target x86_64-unknown-none`)
- Actual test execution steps: `cargo test -p auralis-memory` and `cargo test -p auralis-os-test` (not compile-only).

### Exact capacity and physical frame-index semantics

- `DEFAULT_BITMAP_WORDS = 4096`.
- `FrameAllocator::<4096>::capacity_frames() = BITMAP_WORDS * 64 = 262,144` frames.
- Each frame is 4 KiB (`PAGE_SIZE = 4096`), so the tracked physical span is `262,144 * 4096 = 1,073,741,824` bytes = 1 GiB, covering physical addresses `[0, 1 GiB)`.
- Storage is two inline `[u64; 4096]` bitmaps (allocated + reserved): `2 * 4096 * 8 = 65,536` bytes = 64 KiB combined. The bitmap was not enlarged and allocator state remains heap-free.
- Physical frame-index semantics: frame index `i` corresponds to physical address `i * 4096`; tracked indices begin at 0. High physical addresses are not supported merely because the usable RAM size is small: a usable region located at a high physical address still requires frame indices up to its end.
- `init_from_map` boundary behavior (verified against the production code):
  - Usable/available region ending exactly at capacity (`end == 262,144` frames): accepted and fully tracked.
  - Usable region starting exactly at capacity or above: rejected with `AllocError::CapacityExceeded` (its end frame is greater than capacity).
  - Usable region crossing the capacity boundary: rejected with `AllocError::CapacityExceeded`; it is never silently clipped.
  - Unavailable region entirely above capacity (`start >= capacity`): ignored; it does not extend the tracked span and is never allocatable.
  - Unavailable region straddling capacity: clipped to the tracked span; it must not fail initialization.
  - Gaps/holes inside the tracked span and all unavailable/kernel frames are permanently reserved; `free_frame` returns `ReservedFrame` for them and `OutOfBounds` for frames at or above the tracked total.
  - Malformed, unaligned, overflowing, or out-of-physical-range entries are rejected (`InvalidAlignment`, `InvalidAddress`, `InvalidMemoryMap`); kernel ranges above capacity return `CapacityExceeded`.
  - All validation occurs before allocator state is mutated, so a failed `init_from_map` preserves a previously initialized allocator's exact state.
- High-address limitation: a memory map with usable RAM extending beyond the tracked 1 GiB span fails initialization explicitly with `CapacityExceeded`. There is no sparse/high-memory allocator, no enlarged bitmap, and no silent truncation of usable regions. Unavailable entries above capacity alone do not fail initialization.

### Boundary tests added and results

`auralis-memory/src/frame_allocator.rs` gained 15 new unit tests (joining the 6 existing allocator tests, for 21 in the allocator module and 32 in `auralis-memory` overall):

1. `allocator_default_capacity_and_storage_match_documented_values` — exact 4096 words, 262,144 frames, 1 GiB span, 64 KiB storage, frame-index-to-physical-address mapping.
2. `allocator_usable_region_ending_at_capacity_succeeds` — usable region ending exactly at the 64-frame test capacity initializes fully; also verifies lower uncovered frames become reserved holes.
3. `allocator_usable_region_starting_at_capacity_is_rejected` — `CapacityExceeded`, state unchanged.
4. `allocator_usable_region_starting_above_capacity_is_rejected` — `CapacityExceeded`, state unchanged.
5. `allocator_usable_region_crossing_capacity_is_rejected` — `CapacityExceeded`, no partial/clipped span.
6. `allocator_unavailable_region_above_capacity_is_handled_safely` — above-capacity unavailable entry ignored; straddling unavailable entry clipped to capacity without failing.
7. `allocator_fragmented_map_reserves_gaps_and_unavailable_types` — fragmented available regions, uncovered holes, reserved region, and every non-available memory type remain non-allocatable.
8. `allocator_allocates_immediately_below_capacity_boundary` — top-of-capacity frames allocate, free, and reallocate exactly; holes and out-of-range free are rejected.
9. `allocator_free_rejects_outside_capacity_and_untracked_frames` — freeing at/above tracked total or capacity returns `OutOfBounds`; double free returns `DoubleFree`.
10. `allocator_rejects_overflowing_and_malformed_ranges` — unaligned base/length, `usize` overflow, above-`MAX_PHYS_ADDR`, invalid kernel ordering/range, and oversized kernel range errors; state remains empty.
11. `allocator_failed_reinitialization_preserves_previous_state` — failed init via capacity, alignment, kernel, overflow, and kernel-capacity errors leaves prior counts and all per-frame flags unchanged and allocator usable.
12. `allocator_reinitialization_replaces_previous_state` — successful reinitialization discards old availability and reserves new holes.
13. `allocator_adjacent_usable_and_reserved_region_boundaries` — adjacent usable descriptors form a contiguous free run across descriptor boundaries while reserved boundaries remain protected.
14. `allocator_accepts_zero_length_regions_and_empty_map` — zero-length regions and empty map initialize with no tracked frames.
15. `allocator_kernel_reservation_at_capacity_boundary` — kernel ending exactly at capacity reserves only its frames; kernel above capacity is rejected without mutation.

In `auralis-os-test/src/lib.rs`, `limine_allocator_capacity_boundaries_and_failed_init_leave_state_uncorrupted` was corrected to expect `reserved_frames == 3` (frame 0 is an uncovered hole reserved by hole protection, frame 1 is the `Reserved` entry, and frame 4 is the kernel image) and now explicitly asserts frame 0 reservation and includes it in failed-init snapshots. The first CI run caught this stale expectation (`2` vs actual `3`); it was not a production failure.

### Verification status (levels kept distinct)

- **Compiled**: yes. Locally on Windows: `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo check --workspace --tests`, and `cargo build -p auralis-os --target x86_64-unknown-none` all exit 0. CI also passed all compile/format checks.
- **Host-tested (executed)**: yes, executed on Linux GitHub Actions; local Windows host execution remains blocked by missing MSVC `link.exe` and MinGW import libraries.
  - First run `52926145556` (commit `36b377b`) failed at the stale `auralis-os-test` expectation: `auralis-memory` `32 passed; 0 failed`, `auralis-os-test` `48 passed; 1 failed` (`assertion left: 3, right: 2` at `auralis-os-test/src/lib.rs:4090`).
  - Successful run `52926453888` (commit `7ce01c7`, push, job `163858622625`, 2026-12-31T07:50:25Z–07:50:50Z): **all steps success**; `cargo test -p auralis-memory`: **32 passed; 0 failed; 0 ignored**; `cargo test -p auralis-os-test`: **49 passed; 0 failed; 0 ignored**; combined **81 passed, 0 failed**; both doc-test runs 0 tests. Log confirms `GIT_DEFAULT_HASH: sha256`.
  - Run URL: `https://github.com/krypton-technologies/Auralis-OS/actions/runs/52926453888`.
- **CI-tested**: yes — push-triggered Linux CI ran the exact commands and reported the counts above with all 10 substantive steps green.
- **QEMU-tested**: no. No bootable image or QEMU run was performed.
- **Hardware-tested**: no.

### Remaining limits

- Tracked physical span is limited to 1 GiB (262,144 frames); usable memory beyond that fails explicitly with `CapacityExceeded` (no sparse allocator or high-memory support).
- Default bitmaps require 64 KiB inline storage; `BootMemoryMap` retains `MAX_ENTRIES = 256` (roughly 14 KiB static/stack construction).
- No CR3, TLB, HHDM, heap, process management, scheduler, ACPI, DMA, SMP, drivers, or Phase 4.5 work is included.
- No QEMU or hardware boot evidence is claimed; CI verification is Linux host userspace only.
- Local Windows host test execution remains unavailable due to missing linker/import libraries; GitHub Actions Linux supplies executed host-test verification.

## Base

- **Base commit**: `e5d6f1d1ff9f28844d1f35764d3a36e0781490f147ccfd7a0848b708d351b727`
- **Branch**: `feature/phase-4-4-limine-memory-bootstrap` (Phase 4.4 implementation branch; Phase 4.4R.1 work is on `feature/phase-4-4r1-ci-boundary-verification`)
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

Updated push-branch trigger from `feature/phase-4-3-10v-verified-paging-tests` to `feature/phase-4-4-limine-memory-bootstrap`, preserving `env: GIT_DEFAULT_HASH: sha256` and all required steps (format check, workspace check, workspace test check, kernel build, auralis-memory tests, auralis-os-test tests). Phase 4.4R.1 later expanded the push triggers to include `feature/phase-4-4r-ci-capacity-repair` and `feature/phase-4-4r1-ci-boundary-verification` (see the Phase 4.4R.1 update above).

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
11. **CI triggers** — GitHub Actions CI triggers on `feature/phase-4-4-limine-memory-bootstrap` with `GIT_DEFAULT_HASH: sha256`; executes checkout, Rust toolchain, `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo check --workspace --tests`, kernel build for `x86_64-unknown-none`, `cargo test -p auralis-memory`, `cargo test -p auralis-os-test`; logs show actual test counts/success. (Phase 4.4R.1 expanded push triggers to all three feature branches and verified `81 passed, 0 failed` in run `52926453888`.)
12. **Documentation** — `docs/kernel/phase-4-4-memory-bootstrap.md` created; `ENGINEERING_REPORT.md` updated; relevant READMEs updated; `.gitignore` updated if needed; licenses/notices preserved; tree clean with no generated artifacts/logs/binaries committed.
13. **Final commit/report** — Focused commits; branch pushed; Linux Actions verified with authenticated logs showing test counts; 13-field final report produced.

## Known Limitations

- Out of scope: CR3 switching, TLB invalidation, page-table activation, kernel heap, process/user address spaces, SMP, ACPI discovery, DMA allocation, reclaimable-memory reclamation.
- Default `FrameAllocator` bitmap tracks only the physical span `[0, 1 GiB)` (262,144 frames; 64 KiB of inline bitmap state). Usable regions at or crossing the 1 GiB boundary fail initialization explicitly with `CapacityExceeded`; high-memory/sparse allocation is not supported.
- Fixed `BootMemoryMap` capacity (`MAX_ENTRIES = 256`, ~14 KiB construction) may limit very large memory maps.
- Local Windows host linking remains blocked (missing MSVC `link.exe` and MinGW import libraries); GitHub Actions Linux is the executed host-test environment.
- `free_frame()` on holes/non-usable/kernel frames returns `AllocError::ReservedFrame`; frames at or above the tracked total return `OutOfBounds`.

## References

- Vendored Limine v12.12.0: `build/tools/limine-v12.12.0/limine-12.12.0/`
- Protocol: `build/tools/limine-v12.12.0/limine-12.12.0/common/protos/limine.c` (lines 734-755), `PROTOCOL.md` (lines 165-206)
- Base revision: `LIMINE_BASE_REVISION` sub-revision `6`; tag format `[magic0, magic1, requested/revision]`
- `auralis-memory` types: `MemoryType`, `MemoryRegion`, `FrameAllocator`, `AllocError`, `BootstrapReport`
- `auralis-os` boot: `_start`, `read_boot_information`, Limine markers/requests