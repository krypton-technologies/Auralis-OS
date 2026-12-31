# Auralis OS — Engineering Report (Phase 4.4 / Phase 4.4R.1)

## Phase 4.4R.1: CI Trigger Repair, Capacity Semantics, and High-Address Boundary Verification

### Git Record

- **Starting branch**: `feature/phase-4-4r-ci-capacity-repair`
- **Starting HEAD**: `96004959f5653a549423a6b9d9c48d97f60178c88e53f65530f74188b759d055` (Phase 4.4R CI formatting fix)
- **Baseline ancestor**: `e5d6f1d1ff9f28844d1f35764d3a36e0781490f147ccfd7a0848b708d351b727`
- **Work branch**: `feature/phase-4-4r1-ci-boundary-verification`
- **Verified implementation commits**:
  - `36b377bbb8e8d711e219a2c7cb706210f80ac82449ec1665f6eb614fe7f22a58` — Phase 4.4R.1 CI trigger repair, allocator documentation, and high-address boundary unit tests.
  - `7ce01c729bde93da8f11c3a0afeab2c6a6a139c0e24935d46ef3d3d4eefb5613` — corrected stale hole-reservation expectation in `auralis-os-test`.
- **Documentation update**: this report and `docs/kernel/phase-4-4-memory-bootstrap.md` committed on the same branch after `7ce01c7`; the final branch HEAD is the documentation commit reported at handoff. No merge into `main`, force-push, or history rewrite was performed.
- **Date**: 2026-12-31
- **Remote**: `https://github.com/krypton-technologies/Auralis-OS.git`

### Environment

- **Repository format**: SHA-256 Git object format; CI preserves `env: GIT_DEFAULT_HASH: sha256`.
- **Local host**: Windows; default target `x86_64-pc-windows-msvc`. Host test linking is blocked locally because MSVC `link.exe` is absent and MinGW import libraries for the GNU target are absent. Local checks on this host are therefore compile/format/kernel-build checks only.
- **Kernel target**: `x86_64-unknown-none`; kernel build succeeds locally and in CI.
- **Executed host-test environment**: GitHub Actions `ubuntu-latest` (Linux), via the repository workflow.
- **QEMU / hardware**: not used; no QEMU or hardware boot claim is made.

### Scope Delivered

1. **CI push-trigger repair (`.github/workflows/ci.yml`)**
   - Push trigger now lists all three active branches:
     - `feature/phase-4-4-limine-memory-bootstrap`
     - `feature/phase-4-4r-ci-capacity-repair`
     - `feature/phase-4-4r1-ci-boundary-verification`
   - Preserved `pull_request: branches: [main]`, `env: GIT_DEFAULT_HASH: sha256`, a single workflow (no duplicate workflows), and all checks without weakening.
   - Workflow still executes `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo check --workspace --tests`, `cargo build -p auralis-os --target x86_64-unknown-none`, and actual test runs `cargo test -p auralis-memory` and `cargo test -p auralis-os-test` (not compile-only).

2. **Allocator capacity audit and documented semantics (`auralis-memory/src/frame_allocator.rs`)**
   - No allocator algorithm or API was redesigned in 4.4R.1; production code already implemented the audited behavior and only its `init_from_map` documentation was expanded to state it explicitly.
   - Exact default capacity: `DEFAULT_BITMAP_WORDS = 4096`; `capacity_frames() = 4096 * 64 = 262,144` frames; at 4 KiB per frame this is `1,073,741,824` bytes = 1 GiB, covering physical address space `[0, 1 GiB)`.
   - Storage: two inline `[u64; 4096]` bitmaps = `65,536` bytes (64 KiB) combined; no heap allocation; bitmap was not enlarged.
   - Physical frame-index semantics: frame index `i` maps to physical address `i * PAGE_SIZE` (`i * 4096`); tracked indices start at 0. High physical addresses are not supported merely because usable RAM size is small; a usable region at a high physical address still requires frame indices up to its end.
   - Verified boundary behavior:
     - usable region ending exactly at capacity: accepted and fully tracked;
     - usable region starting exactly at capacity or above: `AllocError::CapacityExceeded`;
     - usable region crossing capacity: `AllocError::CapacityExceeded`, never silently clipped;
     - unavailable region entirely above capacity: ignored (never allocatable, does not extend tracked span);
     - unavailable region straddling capacity: clipped to tracked span;
     - uncovered tracked frames/gaps/holes, unavailable regions, and kernel image frames are permanently reserved; `free_frame` returns `ReservedFrame`; frames outside tracked total/capacity return `OutOfBounds`;
     - malformed/unaligned/overflowing/out-of-physical-range regions and invalid kernel ranges are rejected before mutation (`InvalidAlignment`, `InvalidAddress`, `InvalidMemoryMap`); kernel range above capacity returns `CapacityExceeded`;
     - all validation happens before any allocator state mutation, so failed initialization preserves a previously initialized allocator's state.
   - High-address limitation: any usable region extending beyond the 1 GiB tracked span causes explicit `CapacityExceeded`; there is no sparse or high-memory allocator.

3. **Boundary and high-address tests (`auralis-memory/src/frame_allocator.rs`)**
   - Added 15 new unit tests (now 21 tests in the allocator module; 32 total in `auralis-memory`):
     - `allocator_default_capacity_and_storage_match_documented_values`
     - `allocator_usable_region_ending_at_capacity_succeeds`
     - `allocator_usable_region_starting_at_capacity_is_rejected`
     - `allocator_usable_region_starting_above_capacity_is_rejected`
     - `allocator_usable_region_crossing_capacity_is_rejected`
     - `allocator_unavailable_region_above_capacity_is_handled_safely`
     - `allocator_fragmented_map_reserves_gaps_and_unavailable_types`
     - `allocator_allocates_immediately_below_capacity_boundary`
     - `allocator_free_rejects_outside_capacity_and_untracked_frames`
     - `allocator_rejects_overflowing_and_malformed_ranges`
     - `allocator_failed_reinitialization_preserves_previous_state`
     - `allocator_reinitialization_replaces_previous_state`
     - `allocator_adjacent_usable_and_reserved_region_boundaries`
     - `allocator_accepts_zero_length_regions_and_empty_map`
     - `allocator_kernel_reservation_at_capacity_boundary`
   - Tests use the real production allocator with small const-generic bitmaps (typically 1 word / 64 frames) plus default-capacity constant/storage/frame-index assertions; no test-only allocator reimplementation exists.
   - Updated `auralis-os-test/src/lib.rs` test `limine_allocator_capacity_boundaries_and_failed_init_leave_state_uncorrupted`: `reserved_frames` expectation corrected from `2` to `3` because frame 0 is an uncovered hole permanently reserved by Phase 4.4 hole protection, in addition to the `Reserved` frame 1 and kernel frame 4. Added explicit assertion `is_frame_reserved(0)` / `free_frame(0) == Err(AllocError::ReservedFrame)` and included frame 0 in the failed-init state snapshot. The initial CI run exposed this stale expectation (`left: 3`, `right: 2`); the production allocator was correct.

4. **Regression recheck of protected areas**
   - `auralis-memory/src/limine.rs`: Limine v12.12.0 ABI constants/layouts, base revision tag validation (magic0, requested revision 6, marker 0), pointer/array/count validation before dereference, memory-type conversion (`Usable`/`Available` only allocatable), inward rounding for usable and outward rounding for unavailable regions, `MAX_ENTRIES = 256`, no silent truncation, kernel range validation preserved; untouched in 4.4R.1.
   - `auralis-os/src/limine.rs`: unsafe boot boundary, request/marker statics, base revision and pointer validation preserved; untouched.
   - `auralis-os/src/kernel.rs`: static allocator, kernel reservation, map accessors preserved; untouched.
   - `auralis-os-test/src/lib.rs`: only the stale hole-count expectation and its state assertions were corrected; no tests deleted or weakened.
   - `auralis-memory/src/frame_allocator.rs`: hole protection, reserved protection, capacity errors, no-heap inline bitmap, existing API signatures preserved.
   - `.github/workflows/ci.yml`: SHA-256 env and required checks preserved; branch trigger list corrected.

5. **Documentation**
   - Updated `docs/kernel/phase-4-4-memory-bootstrap.md` with Phase 4.4R.1 CI trigger correction, exact capacity and frame-index semantics, boundary tests/results, CI run/test counts, verification-level distinctions, and limitations.
   - Rewrote this report with verified facts and corrected prior stale claims.

### Verification Results

#### Local (Windows host, branch `feature/phase-4-4r1-ci-boundary-verification`)

| Command | Exit | Observed result |
|---------|------|-----------------|
| `cargo fmt --all -- --check` | 0 | Pass |
| `cargo check --workspace` | 0 | Pass |
| `cargo check --workspace --tests` | 0 | Pass (all test targets typecheck) |
| `cargo build -p auralis-os --target x86_64-unknown-none` | 0 | Pass; kernel ELF builds |
| `cargo test -p auralis-memory` / `cargo test -p auralis-os-test` | n/a | Not executed locally: Windows host linker/import libraries unavailable (`link.exe` missing, GNU MinGW import libs absent) |

#### GitHub Actions (executed Linux host tests)

First push-triggered run (exposed stale test expectation):

- **Run**: `52926145556`, workflow `CI Linux Test`, event `push`, branch `feature/phase-4-4r1-ci-boundary-verification`, commit `36b377bbb8e8d711e219a2c7cb706210f80ac82449ec1665f6eb614fe7f22a58`, created 2026-12-31T07:47:58Z, completed 2026-12-31T07:48:41Z.
- **Result**: failure in step `Run auralis-os-test tests`; format check, workspace check, workspace test check, kernel build, and `auralis-memory` tests succeeded.
- **Counts from logs**: `auralis-memory`: 32 passed, 0 failed; `auralis-os-test`: 48 passed, 1 failed (`limine_allocator_capacity_boundaries_and_failed_init_leave_state_uncorrupted`, line 4090: `left: 3, right: 2`); doc-tests 0 passed/0 failed.
- **Cause**: stale pre-hole-protection expectation in the existing host test; fixed in `7ce01c7`.

Second push-triggered run (final verified implementation commit):

- **Run**: `52926453888`, workflow `CI Linux Test`, event `push`, branch `feature/phase-4-4r1-ci-boundary-verification`, commit `7ce01c729bde93da8f11c3a0afeab2c6a6a139c0e24935d46ef3d3d4eefb5613`, job `163858622625` (`Test on Linux`), created 2026-12-31T07:50:25Z, completed 2026-12-31T07:50:50Z.
- **Result**: **success** — every step green:
  1. Set up job — success
  2. Checkout repository — success
  3. Set up Rust toolchain — success
  4. Cache Cargo — success
  5. Format check — success
  6. Workspace check — success
  7. Workspace test check — success
  8. Build kernel — success
  9. Run auralis-memory tests — success
  10. Run auralis-os-test tests — success
  - Post-job steps — success/skipped as expected.
- **Counts from fetched logs**:
  - `cargo test -p auralis-memory`: `test result: ok. 32 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` (unit tests); doc-tests `0 passed; 0 failed`.
  - `cargo test -p auralis-os-test`: `test result: ok. 49 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` (unit tests); doc-tests `0 passed; 0 failed`.
  - **Combined: 81 passed, 0 failed, 0 ignored.**
- **CI environment proof**: fetched log shows `GIT_DEFAULT_HASH: sha256` in test steps and the workflow triggered automatically on branch push.
- **Run URL**: `https://github.com/krypton-technologies/Auralis-OS/actions/runs/52926453888`.

### Verification Level Distinction

| Level | Status | Evidence |
|-------|--------|----------|
| Compiled | Yes (local + CI) | Local `cargo fmt --check`, `cargo check --workspace`, `cargo check --workspace --tests`, kernel build exit 0; CI format/check/build steps success in run `52926453888`. |
| Host-tested (executed) | Yes (CI Linux only) | Run `52926453888`: 32 `auralis-memory` tests + 49 `auralis-os-test` tests = 81 passed, 0 failed. Not executed locally due Windows linker blocker. |
| CI-tested | Yes | Push-triggered workflow run `52926453888` completed `success` with actual test execution and logged counts. |
| QEMU-tested | No | No QEMU boot or bootable image created/run. |
| Hardware-tested | No | No hardware boot or hardware paging activation. |

### Corrections to Prior Report Claims

- Prior report claimed 0 tests executed and left commit SHA "to be committed"; corrected: actual CI execution verified 32 `auralis-memory` and 49 `auralis-os-test` host tests (81 total, 0 failed) in run `52926453888`; implementation commits are `36b377b` and `7ce01c7`.
- Prior report estimated test counts as "~18"/"~101" for `auralis-memory` and "~680" for `auralis-os-test`; actual counts are 32 unit tests in `auralis-memory` (21 in `frame_allocator.rs`, including 15 new boundary tests) and 49 unit tests in `auralis-os-test` (the ~680 figure referred to approximate test-suite line count, not test count).
- The first triggered CI run exposed a stale hole-protection expectation in `limine_allocator_capacity_boundaries_and_failed_init_leave_state_uncorrupted` (`reserved_frames` expected 2, actual 3 including uncovered hole frame 0); fixed in `7ce01c7` with explicit hole assertions and snapshot coverage.
- CI push trigger previously matched only `feature/phase-4-4-limine-memory-bootstrap`, so pushes to Phase 4.4R/4.4R.1 branches did not run workflows; now all three active feature branches trigger CI.

### Limitations and Remaining Work

- **1 GiB tracked physical span**: default allocator tracks only `[0, 1 GiB)` (262,144 frames); usable memory at or crossing that boundary is rejected with `CapacityExceeded`. No sparse allocator, high-memory support, or bitmap enlargement was added; unavailable entries above capacity are ignored and straddling unavailable entries are clipped, without failing init.
- **Inline storage**: default two bitmaps use 64 KiB; no heap. `BootMemoryMap` keeps `MAX_ENTRIES = 256` (roughly 14 KiB construction).
- **Not implemented / out of scope**: CR3 switching, TLB invalidation, HHDM, kernel heap, process management, scheduler, ACPI discovery, DMA, SMP, drivers, reclaimable-memory reclamation, Phase 4.5.
- **No QEMU or hardware evidence**: only compile checks and Linux host-userland tests are verified; no bootable image, bootloader handoff, UART output, or hardware paging activation is claimed.
- **Local Windows host testing**: remains blocked by missing MSVC linker and MinGW import libraries; CI Linux is the executed test environment.
- **Documentation commit CI**: this documentation-only commit is pushed to the same branch and triggers the same workflow; verify its run at handoff (see final engineering report response).

### Final Status

- CI trigger repair: **complete and verified** (workflow triggered on branch push; all steps green in run `52926453888`).
- High-physical-address boundary behavior: **audited and verified with exact tests** (15 new production-code unit tests; stale host test expectation corrected; 81/81 CI tests passing).
- Documentation: **updated** with capacity, semantics, high-address limitations, test results, exact CI run/test counts, and verification-level distinctions.
- QEMU/hardware: **not tested / not claimed**.
- **Phase 4.4R.1 verdict: ACCEPTED** (implementation commit `7ce01c7` CI-verified; documentation-only follow-up commit triggers the same workflow on the same branch).
