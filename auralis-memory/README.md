# auralis-memory

Shared `no_std` memory types, frame allocator, and four-level x86_64 paging
algorithms for Auralis OS.

This crate is the single production source of truth for memory management logic
used by both the `auralis-os` kernel and the `auralis-os-test` host test suite.
It uses `core` only (`#![no_std]`, `#![forbid(unsafe_code)]`) and contains no
heap-allocated backend or privileged hardware operations.

## Modules

- `address` — `PhysAddr`, `VirtAddr`, 4 KiB page constants, 48-bit canonical
  virtual-address validation, 52-bit physical-address bounds, checked
  frame/address conversions.
- `alignment` — checked power-of-two align up/down, legacy align helpers, and
  frame/length conversions.
- `types` — `PageLevel`, PML4/PDPT/PD/PT shifts/masks/index helpers,
  `MemoryType`, `AllocError`.
- `memory_map` — `MemoryRegion` with alignment/overflow/bounds validation.
- `pte` — `Pte`, `PteFlags`, architectural flag bits, and W^X policy helper
  `is_wx_safe()`.
- `frame_allocator` — `FrameSource` trait and fixed-capacity inline bitmap
  `FrameAllocator`.
- `backend` — `PhysicalMemory` trait, checked PTE read/write helpers, and
  `MemoryAccessError`.
- `page_table` — four-level `map_page`, `map_range`, `unmap_page`,
  `unmap_range`, `translate_address`, and `is_mapped`.

## Invariants and design

### Frame allocator

- `FrameAllocator<const BITMAP_WORDS: usize = 4096>` uses two inline bitmaps:
  `allocated` and `reserved`. Default capacity is 262,144 frames (1 GiB of
  4 KiB frames).
- No heap allocation or `Vec` is used for production state.
- Reserved regions are tracked as bits, so there is no fixed limit on the
  number of discontiguous reserved ranges.
- `free_frame` returns `OutOfBounds`, `DoubleFree`, or `ReservedFrame` errors
  and does not corrupt accounting on failure.
- `init_from_map` validates all input before mutating state, makes only
  `MemoryType::Available` frames allocatable, permanently reserves non-available
  regions and the outward-rounded kernel image, and rejects capacity overflow.

### Paging

- Algorithms are generic over `PhysicalMemory` (page-table memory access) and
  `FrameSource` (intermediate table frames); the kernel and host tests use the
  exact same production code.
- `map_page` / `map_range` validate root, addresses, alignment, canonicality,
  physical bounds, and leaf flags; allocate and zero missing intermediate
  tables; reject overwriting an existing present mapping; and roll back newly
  allocated tables/pages on failure.
- Intermediate entries are permissive (present, writable, user, NX clear) so
  leaf permissions remain authoritative across mixed writable/executable
  leaves. Leaf flags that are writable and executable are rejected with
  `WriteExecuteConflict`.
- `unmap_page` reclaims empty intermediate tables from the leaf upward and
  never frees the root; unmapping an unmapped page is a no-op.
- `translate_address` walks all four levels with page offsets and supports
  translating existing 2 MiB and 1 GiB huge-page leaves. The 4 KiB
  mapping/unmapping paths reject huge pages with `UnexpectedHugePage`.
- Page-table entries with reserved high bits or out-of-range physical bases
  are rejected as `InvalidTableEntry`.

## Host test integration

`auralis-os-test` supplies only `HostPhysicalMemory`, a checked `Vec<u8>`
implementation of `PhysicalMemory`, and test fixtures. It contains no
allocator or paging algorithm; all allocator and paging tests call the shared
`auralis-memory` APIs directly.

## Verification and known environment blocker

Verified from the repository root on branch
`feature/memory-algorithm-integration`:

- Starting HEAD SHA:
  `3e30d3ef220e7374e4c37fd273ca3d255805582c044e2e7e711fa0e9656c6b28`
- Verified implementation commit SHA:
  `159b98c5323cefda6a7354bd1dcbee64db6dcb77c9e579aabb72457c9f620053`
- Toolchain: `rustc 1.100.1 (20ddd0171 2026-11-25)`,
  `cargo 1.100.1 (3acc79c0c 2026-11-05)`, default target
  `x86_64-pc-windows-msvc`; `x86_64-unknown-none` installed and configured to
  use `rust-lld`.
- Test counts: 14 unit tests in `auralis-memory`, 23 tests in
  `auralis-os-test` (37 total).

| Command | Exit | Result |
|---------|------|--------|
| `cargo fmt --check` | 0 | Pass |
| `cargo check --workspace` | 0 | Pass |
| `cargo check --workspace --tests` | 0 | Pass; all 37 test functions type-check |
| `cargo test --workspace` | 101 | Blocked at link: `error: linker 'link.exe' not found` |
| `cargo test -p auralis-memory` | 101 | Blocked at link: `error: linker 'link.exe' not found` |
| `cargo test -p auralis-os-test` | 101 | Blocked at link: `error: linker 'link.exe' not found` |
| `cargo build -p auralis-os --target x86_64-unknown-none` | 0 | Pass; ELF output `target/x86_64-unknown-none/debug/auralis-os-kernel` |

The host MSVC linker and MSVC/Windows import libraries are not installed in
this environment; a `x86_64-pc-windows-gnu` attempt with `rust-lld` also failed
for missing `-lkernel32`, `-lmsvcrt`, `-lgcc`, and related libraries. WSL has
no installed distribution. Therefore 0 tests were executed; test compilation
is confirmed by `cargo check --workspace --tests`, but tests are not claimed to
pass.

## Scope and limitations

These algorithms manage page-table memory only. They do not write CR3,
invalidate TLB entries, enable hardware paging, configure interrupts, or
perform port I/O. Host-backend tests would validate algorithms against
simulated physical memory rather than real hardware page tables. UART,
GDT/TSS/IDT, Ring 3, processes, scheduler, syscalls, ELF loading, AUR runtime,
Pluto browser, GUI, SMP, and boot/hardware claims remain out of scope.

### Phase 4.4: Limine Boot Memory Initialization

- **Hole protection**: `init_from_map` permanently reserves tracked frames not
  covered by any memory-map entry, preventing `free_frame()` from making
  untracked/unavailable holes allocatable.
- **Limine v12.12.0 bootstrap**: `auralis-memory/src/limine.rs` provides safe
  ABI validation, pointer/count/array validators, `convert_region`,
  `convert_limine_entry`, `BootMemoryMap`, and `initialize_allocator`.
- **Base revision tag**: `validate_base_revision_tag` checks `tag[0] == magic0`,
  `tag[1] == requested revision (6)`, `tag[2] == 0`.
- **Kernel reservation**: complete kernel image and boot structures permanently
  reserved; overlapping/contradictory regions rejected conservatively.
- **Test expectations updated**: `allocator_init_from_map_reserves_and_skips_overlaps`
  expects `reserved_frame_count() == 3` (hole frame 0); `free_frame(0)`
  returns `AllocError::ReservedFrame`.
- **No heap in early init**: remaining `#![no_std]` + `#![forbid(unsafe_code)]`;
  no duplicate allocator/paging logic; no assumed identity mapping/HHDM.
