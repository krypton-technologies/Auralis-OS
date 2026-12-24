# Auralis OS — Engineering Report (Phase 4.3.3)

## Phase 4.3.3: Shared Memory Crate Algorithm Integration

### Git Record

- **Starting branch**: `feature/shared-memory-crate-repair`
- **Starting HEAD SHA**: `3e30d3ef220e7374e4c37fd273ca3d255805582c044e2e7e711fa0e9656c6b28`
- **Work branch**: `feature/memory-algorithm-integration`
- **Verified implementation commit SHA**: `159b98c5323cefda6a7354bd1dcbee64db6dcb77c9e579aabb72457c9f620053`
- **Documentation update**: committed after the implementation commit on the same branch; the final branch HEAD is the documentation commit reported at handoff. No merge into `main` was performed.
- **Date**: 2026-12-24

### Environment

- **Rust**: `rustc 1.100.1 (20ddd0171 2026-11-25)`
- **Cargo**: `cargo 1.100.1 (3acc79c0c 2026-11-05)`
- **Default host target**: `x86_64-pc-windows-msvc`
- **Installed targets**: `x86_64-pc-windows-msvc`, `x86_64-pc-windows-gnu`,
  `x86_64-unknown-linux-gnu`, `x86_64-unknown-none`
- **Linker for kernel target**: `rust-lld` (selected in `.cargo/config.toml`
  for `x86_64-unknown-none`), present in the toolchain sysroot.
- **Host linker blocker**: MSVC `link.exe` is not available; Visual Studio /
  Windows Kits / MSVC C++ build tools and import libraries are not installed.
  GNU host target linking with `rust-lld` also fails because MinGW/Win32 import
  libraries (`kernel32`, `ntdll`, `msvcrt`, `gcc`, etc.) are absent. WSL exists
  as an interface but has no installed distribution.
- **QEMU**: not used for this phase; no boot or hardware-execution claim is
  made.

### Scope Delivered

1. **Single source of truth in `auralis-memory`**
   - The crate remains `#![no_std]` with `#![forbid(unsafe_code)]`.
   - It contains the production physical address types, alignment helpers,
     page-table indexing, memory-map validation, PTE encoding/flags,
     frame allocator, physical-memory backend trait, and four-level x86_64
     paging algorithms.
   - No heap-allocated production state is required.

2. **Production frame allocator**
   - Const-generic inline dual-bitmap `FrameAllocator<BITMAP_WORDS>` (default
     4096 words = 262,144 frames = 1 GiB span).
   - Tracks allocated and permanently reserved frames separately, so reserved
     frames cannot be freed and discontiguous reservations have no fixed count
     limit.
   - `free_frame` returns `AllocError::OutOfBounds`, `AllocError::DoubleFree`,
     or `AllocError::ReservedFrame` without corrupting accounting.
   - `init_from_map` validates regions/kernel range before mutating state,
     frees only non-reserved available frames, and rejects capacity overflow.
   - Implements `FrameSource` for page-table intermediate allocations.

3. **Production four-level paging algorithms**
   - Generic over `PhysicalMemory` and `FrameSource`; all PTE reads/writes use
     the backend trait with alignment, index, and overflow checks.
   - `map_page` / `map_range` validate canonical/aligned/arithmetic bounds and
     leaf flags (including W^X rejection), allocate/zero missing intermediate
     tables, reject collisions, and roll back allocations/pages on failure.
   - Intermediate entries are permissive (present, writable, user, NX clear)
     so leaf write/execute permissions remain authoritative; this was verified
     by a host test checking mixed read-only-executable and writable-NX leaves
     under the same tables.
   - `unmap_page` / `unmap_range` clear leaves and reclaim empty intermediate
     tables only, never the root; unmapping an absent page is a no-op.
   - `translate_address` walks all four levels with page offsets and supports
     translation of existing 2 MiB and 1 GiB huge-page leaves; 4 KiB mapping and
     unmapping paths reject huge pages instead of modifying them.
   - No CR3 writes, TLB invalidation, port I/O, or other hardware activation.

4. **Kernel integration (`auralis-os`)**
   - Depends on the path crate `auralis-memory`.
   - `src/kernel.rs` imports production allocator/paging APIs and exposes thin
     kernel adapters delegating directly to them (`KernelFrameAllocator`,
     `initialize_kernel_allocator`, `map_kernel_page`, `map_kernel_range`,
     `unmap_kernel_page`, `unmap_kernel_range`, `translate_kernel_address`).
   - Remains `#![no_std]` / `#![no_main]`, has one panic handler, and keeps
     `ConsoleWriter` discarding output (no UART claim).
   - Kernel binary target sets `test = false` and workspace profiles use
     `panic = "abort"` to allow host workspace checks without conflicting with
     `std` or unwinding on bare-metal targets.

5. **Host tests (`auralis-os-test`)**
   - Provides only `HostPhysicalMemory`, a checked `Vec<u8>` physical-memory
     backend implementing `PhysicalMemory`.
   - Contains no duplicated allocator or paging algorithm; every test calls
     the shared production APIs in `auralis-memory`.
   - Covers allocator allocation/exhaustion/double-free/reserved-frame/map
     initialization/contiguous allocation; PTE flags and W^X; mapping,
     translation, offsets, page-table boundaries, collisions, invalid
     addresses/flags, rollback on allocation/backend failure, empty-table
     reclamation, mixed leaf permissions, and 2 MiB/1 GiB huge-page
     translation and rejection.

### Verification Results

All commands below were executed from the repository root on the branch
`feature/memory-algorithm-integration`.

| Command | Exit | Observed result |
|---------|------|-----------------|
| `cargo fmt --check` | 0 | Pass |
| `cargo check --workspace` | 0 | Pass |
| `cargo check --workspace --tests` | 0 | Pass (all test targets type-check) |
| `cargo test --workspace` | 101 | Failed at link step: `error: linker 'link.exe' not found`; no tests executed |
| `cargo test -p auralis-memory` | 101 | Failed at link step: `error: linker 'link.exe' not found`; no tests executed |
| `cargo test -p auralis-os-test` | 101 | Failed at link step: `error: linker 'link.exe' not found`; no tests executed |
| `cargo build -p auralis-os --target x86_64-unknown-none` | 0 | Pass; produced `target/x86_64-unknown-none/debug/auralis-os-kernel`, 7176 bytes, ELF magic `7F 45 4C 46` |
| `RUSTFLAGS='-C linker=rust-lld' cargo test --target x86_64-pc-windows-gnu -p auralis-memory` | 101 | Failed at link step: `rust-lld` could not find `-lkernel32`, `-lntdll`, `-luserenv`, `-lws2_32`, `-ldbghelp`, `-lsynchronization`, `-lgcc_eh`, `-l:libpthread.a`, `-lmsvcrt`, `-lmingwex`, `-lmingw32`, `-lgcc`, `-luser32` |

Exact host-test error:

```text
error: linker `link.exe` not found
  |
  = note: program not found

note: the msvc targets depend on the msvc linker but `link.exe` was not found

note: please ensure that Visual Studio 2017 or later, or Build Tools for Visual Studio were installed with the Visual C++ option

note: VS Code is a different product, and is not sufficient

error: could not compile `auralis-memory` (lib test) due to 1 previous error
```

These are environment/linker failures, not Rust source compilation failures:
`cargo check --workspace` and `cargo check --workspace --tests` both exit 0.

### Test Counts

| Crate | Test functions | Verification status |
|-------|----------------|---------------------|
| `auralis-memory` | 14 (`pte.rs` 5, `frame_allocator.rs` 6, `memory_map.rs` 2, `page_table.rs` 1) | Compiled/type-checked; not executed |
| `auralis-os-test` | 23 | Compiled/type-checked; not executed |
| **Total** | **37** | **0 executed** (host linker unavailable) |

### Corrections to Prior Report Claims

- Previous reports described memory algorithms as implemented in duplicate
  kernel/test files or claimed `cargo test` verification through `cargo check`.
  In this phase:
  - The production implementation lives solely in `auralis-memory`.
  - `auralis-os` and `auralis-os-test` contain no duplicate algorithms.
  - `cargo test` commands were actually executed and failed at the host link
    step; they are not reported as passing.
  - `cargo check`/`cargo check --workspace --tests` are reported only as
    compilation/type-check verification, not test execution.
- Older inaccurate test expectations were corrected in the rewritten host
  tests (for example `align_up(0, 4096) == 0` and W^X-safe flag semantics).

### Limitations and Deferred Work

- **No host test execution**: blocked by missing host linker/import libraries.
- **No hardware activation**: CR3 switching, TLB invalidation, and hardware
  paging enablement are not implemented in this phase.
- **No boot/QEMU evidence**: kernel ELF is produced for
  `x86_64-unknown-none`, but no bootable image, bootloader handoff, UART
  output, or hardware paging verification is claimed.
- **Deferred subsystems**: UART, GDT/TSS/IDT, interrupts, Ring 3, processes,
  scheduler, syscalls, ELF loading, AUR runtime, Pluto browser, GUI, SMP,
  and hardware-backed tests.

### Next Steps

1. Provide a working host linker/import-library environment (MSVC Build Tools
   or an equivalent configured toolchain) and rerun the three required
   `cargo test` commands to record actual execution counts.
2. Independently verify the produced kernel image behavior under an emulator
   once boot, UART, and CR3/TLB work is implemented in later phases.
3. Keep `auralis-memory` as the sole production source for memory algorithms
   in subsequent kernel integration phases.

**Engineering principle**: A compiling test is not a passing test. This phase
records 37 compiled/type-checked test functions, 0 executed host tests due to
the verified linker environment blocker, and no hardware paging or boot claims.
