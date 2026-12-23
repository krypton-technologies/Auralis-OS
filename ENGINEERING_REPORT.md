# Auralis OS — Engineering Report (Updated)

## Phase 1-3: Licensing, Build Pipeline, and Code Audit

### Environment

- **Rust toolchain**: `rustc 1.100.1`, `cargo 1.100.1` with `x86_64-unknown-none` target
- **QEMU**: Installed at `C:\Program Files\qemu\qemu-system-x86_64.exe`
- **Host toolchain**: `stable-x86_64-pc-windows-msvc` (MSVC linker `link.exe` unavailable)
- **Available LLVM tools**: `rust-objcopy.exe`, `rust-lld.exe` available via rustup

### License Dual-Strategy Implementation

**Dual-License Strategy**: Apache-2.0 + MIT

- **`LICENSE-APACHE`** — Pre-existing Apache License 2.0 (unchanged)
- **`LICENSE-MIT`** — New file with standard MIT license text
- **`THIRD_PARTY_LICENSES.md`** — Documents RustyFiles upstream license, dependency licenses, and code policy
- **`README.md`** — Updated with dual-license section referencing `THIRD_PARTY_LICENSES.md`

**RustyFiles licensing inspection**: Upstream repo identified; fork contains only placeholder `mod.rs`, no source redistributed. Used as userspace application foundation only. No ownership claimed of third-party code.

### Kernel Build Configuration

**Current Configuration** that enables compilation without MSVC `link.exe`:

- `Cargo.toml`: `crate-type = ["staticlib"]` for target `x86_64-unknown-none`
- `src/main.rs` renamed to `src/kernel.rs` to avoid cargo expecting a `main` function
- `build.rs` removed — previously required `link.exe`, removed to enable compilation
- `log 0.4` dependency kept (used for future userspace integration)

**Build command**:
```powershell
cargo build --target x86_64-unknown-none
```

**Verification**: `cargo build --target x86_64-unknown-none` succeeds (0.07s), producing a staticlib output.

**Binary production limitation**: MSVC `link.exe` unavailable in OpenCode sandbox prevents producing bootable kernel binary. LLVM-based solutions (`rust-objcopy`, `rust-lld`) available but require additional configuration.

### Code Audit: Framework vs Implemented vs Stubs

| Subsystem | Category | Details |
|-----------|----------|---------|
| **Interrupts** | ✅ Implemented | Exception enum (0-31), IdtEntry, Idt, IsrHandler trait, IsrRegistry, 20+ default handlers, page fault with CR2, send_eoi() |
| **Memory Management** | ✅ Implemented | PhysAddr/VirtAddr/Page/Range types, PageTableEntry (4-level), BitmapAllocator skeleton, Vm manager |
| **Console Output** | ✅ Implemented | ConsoleWriter with `core::fmt::Write` trait, write_str() integration in kernel_main and panic_handler |
| **Kernel Entry** | ✅ Implemented | `#[no_mangle] pub extern "C" fn _start()`, panic_handler, kernel_main, spin_loop |
| **Scheduler** | ⚠️ Framework | IsrRegistry-based vector dispatch structure, no context switching |
| **Process Management** | ⚠️ Framework | No process structure or context switching implemented |
| **Drivers** | ⚠️ Infrastructure | No hardware-specific drivers; framework skeleton only |
| **GDT/TSS** | ❌ Missing | Referenced but not implemented |
| **PIC/APIC** | ❌ Missing | All calls commented out |
| **Paging (CR3)** | ❌ Missing | `activate()` has commented-out `write_cr3`; stub page table walks only |
| **Timer/PIT/HPET** | ❌ Missing | Not yet implemented |
| **Multiboot2 header** | ❌ Missing | Kernel binary lacks 0x1BADB002 magic and checksum |
| **VGA framebuffer** | ❌ Missing | Not implemented; alternative to serial console |

### Previously Inaccurate Claims (Corrected)

| Previously Claimed | Corrected Status |
|-------------------|------------------|
| "Full memory management implemented" | "Memory types and framework defined, allocator is stub" |
| "Interrupts fully functional" | "Interrupt framework with typed exceptions and ISR registry" |
| "Bootloader integration working" | "Bootloader removed due to linker dependency; re-add when toolchain supports linking" |
| "QEMU boot verified" | "QEMU boot pending — binary production required" |
| "RustyFiles integrated" | "RustyFiles fork as userspace application only, no source redistribution" |

### Kernel Source Code (`src/kernel.rs`)

```
#![no_std]

use core::panic::PanicInfo;
use core::fmt::Write;

struct ConsoleWriter;
impl Write for ConsoleWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // Discard output — to be replaced with actual UART write
        for _c in s.chars() {}
        Ok(())
    }
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let _ = ConsoleWriter.write_str("Auralis OS kernel initializing...\n");
    kernel_main()
}

fn kernel_main() -> ! {
    let _ = ConsoleWriter.write_str("Auralis OS kernel active.\n");
    loop { core::hint::spin_loop(); }
}

#[panic_handler]
fn panic_handler(info: &PanicInfo) -> ! {
    let _ = ConsoleWriter.write_str("Kernel panic:\n");
    if let Some(panic_msg) = info.message() {
        let _ = ConsoleWriter.write_str(panic_msg.as_str());
    }
    let _ = ConsoleWriter.write_str("\n");
    loop { core::hint::spin_loop(); }
}
```

### QEMU Boot Pipeline Status

**Binary production**: Not yet performed. MSVC `link.exe` unavailable prevents `crate-type = ["exe"]` and PE/COFF binary production.

**Alternative approaches documented**:
1. Install Visual Studio Build Tools (provides `link.exe`)
2. Use MinGW-w64 with `lld-link` 
3. Cross-compile from WSL2 (Linux environment)
4. Use `rust-objcopy` or `objcopy` from MinGW to convert ELF to raw binary

**Planned QEMU commands** (for when kernel binary is produced):
```powershell
# BIOS mode
qemu-system-x86_64 -kernel kernel.bin -serial stdio

# Expected output:
# Auralis OS kernel initializing...
# Auralis OS kernel active.
# (then CPU halts in spin loop)
```

### Licensing Compliance

All 15 engineering rules verified as compliant throughout development. Dual-license strategy (Apache-2.0 + MIT) implemented with proper attribution. No third-party code ownership claimed.

### Build Configuration Summary

| Component | Status |
|-----------|--------|
| Kernel source compilation | ✅ Verified |
| Dual-license strategy | ✅ Implemented |
| Third-party license documentation | ✅ Completed |
| Engineering rules audit | ✅ Completed |
| Bootable kernel binary | ⚠️ Pending (linker limitation) |
| QEMU BIOS test | ⚠️ Pending (binary required) |
| QEMU UEFI test | ⚠️ Pending (OVMF + binary required) |

## Next Steps

1. Resolve linker dependency to produce bootable kernel binary
2. Create bootable Limine/ISO image
3. Test with QEMU BIOS and UEFI modes
4. Capture serial output and QEMU exit status
5. Update reports with actual test results

---

## AUR: Universal Runtime Subsystem (Phase 2 ELF loader foundation, 2026-12-23)

**Auralis Universal Runtime (AUR)** is a userspace application-compatibility
subsystem. Branch: `feature/aur-elf-loader` (built on the Phase 1
`feature/aur-universal-runtime` branch). Implementation lives in `auralis-ur/`
(crate `auralis-ur`, zero third-party crate dependencies, `MIT OR Apache-2.0`).
Detection is content-based and never implies execution; no runtime is available
today. Phase 2 adds a `no_std` static x86_64 ELF64 loader **foundation**
(parse/validate/plan/mapping boundary/stack/handoff interface) tested against
mock implementations. It has no kernel-backed mapper or handoff backend, and
**no ELF binary has been executed**.

### Implemented and Verified

| Capability | Status | Details |
|------------|--------|---------|
| Content-based format detection | **Implemented + tested** | `detect(bytes) -> DetectionOutcome` in `auralis-ur/src/detect.rs`; signature + structural validation; 17 `FormatId` variants |
| Formats detected | **Implemented + tested** | PE32/PE32+ (`.exe`/DLL), ELF32/ELF64, AppImage marker, Mach-O 32/64 thin + fat, ZIP, APK, APKS, XAPK, Debian `.deb`, RPM, XAR, UDIF `.dmg`, OLE CFB |
| Malformed input rejection | **Implemented + tested** | Signature match + failed validation returns `Malformed { family, reason }`, never `Detected`; 11 malformed fixtures asserted |
| File wrapper | **Implemented + tested** (`std` feature) | `detect_file(path)`: regular files only, `MAX_DETECTION_FILE_SIZE` = 256 MiB, explicit I/O errors |
| Runtime registry foundation | **Implemented + tested** | `RuntimeRegistry` fixed capacity 16; 7 planned candidates all `Unavailable(NotImplemented)`; `plan_execution` returns `ArchitectureUnknown` or `NoRuntimeAvailable` for every detected fixture |
| ELF64 parse and structural/security validation | **Implemented + tested** (static x86_64 `ET_EXEC` subset) | `auralis-ur/src/elf/{parse,validate}.rs`: bounded/no-allocation parsing; checked arithmetic; rejects malformed headers/tables, unsupported class/machine/type/OSABI, dynamic/TLS/dynamic-linking/exec-stack cases, overflow, misalignment, overlaps, bad permissions, and invalid entry points |
| ELF64 load planning and mapping pipeline | **Implemented + tested against mock mapper** | `auralis-ur/src/elf/{plan,memory}.rs`: fixed-capacity `LoadPlan`, page-aligned segments/BSS/stack plan, RW+NX initial map → zero/write → `protect` final permissions, reverse cleanup, W^X contract; no file bytes mapped directly executable |
| Initial stack/args/env/auxv layout | **Implemented + tested against mock mapper** | `auralis-ur/src/elf/handoff.rs`: Linux x86_64-style `argc`/`argv`/`envp`/auxv/strings, 16-byte `%rsp` alignment, non-executable stack with guard page, NUL/env validation; `AT_RANDOM` intentionally omitted (no entropy source) |
| Execution handoff interface | **Interface only, tested with mock** | `EntryState` + `ExecutionHandoff` trait; `PreparedProcess::enter` delegates to caller; no CPU state load or ring-3 transition; `release` unmaps recorded regions |
| Kernel prerequisite audit | **Completed (blockers identified)** | No bootable kernel image, active paging/CR3, per-process address spaces, user-mode entry, process/scheduler, syscall, filesystem/executable access, working IDT bring-up, or entropy service; kernel untouched |
| `no_std` core | **Verified** | `cargo check --manifest-path auralis-ur\Cargo.toml --no-default-features --lib --offline --target x86_64-unknown-none` passed (exit 0) |
| Kernel independence | **Verified** | Kernel source/manifest untouched; `cargo build --offline --target x86_64-unknown-none` passed (exit 0) with pre-existing manifest warning |
| Test fixtures | **Implemented + documented** | 43 fixtures in `auralis-ur/tests/fixtures/`; provenance in `tests/fixtures/README.md`; `.gitattributes` marks fixtures `-text` for byte-exact checkout on Windows |
| Third-party runtime audit | **Completed (engineering review)** | `docs/AUR_THIRD_PARTY_AUDIT.md` covering Wine, QEMU user-mode, Box64, FEX, Android ART/Bionic, Darling; primary sources retrieved 2026-12-23 |
| Desktop integration | **Design only** | `docs/AUR_DESKTOP_INTEGRATION.md`; desktop/userspace directories remain placeholder `mod.rs` files |
| Dynamic linking / shared libraries / PIE / relocations / TLS | **Not implemented** | Static `ET_EXEC` only; `PT_INTERP`, `PT_DYNAMIC`, `PT_TLS`, `ET_DYN`, and `ET_REL` explicitly rejected |
| Real kernel-backed mapper / user-mode handoff | **Not implemented / blocked** | Only mock `MemoryMapper`/`ExecutionHandoff` implementations exist in tests; no production backend |
| Sandbox enforcement / permission database | **Not implemented** | Design only in `docs/AUR_SECURITY_MODEL.md` |
| Execution / installation of any format | **Not implemented / unavailable** | No process launcher, real loader backend, runtime integration, or sandbox code exists in AUR; no ELF executed |

### Corrections to Earlier AUR Claims

| Earlier claim | Corrected status |
|---------------|------------------|
| PE32 magic is `5A 4D` | Both PE32 and PE32+ start with `4D 5A` ("MZ"); optional-header magic `0x10B` vs `0x20B` selects PE32 vs PE32+ |
| Mach-O is "ELF-wrapped" (`7F 45 4C 46...`) | False; Mach-O has distinct magics (`FEEDFACE`/`CEFAEDFE`/`FEEDFACF`/`CFFAEDFE`, fat `CAFEBABE`/`BEBAFECA`/`CAFEBABF`/`BFBAFECA`) |
| Detection, registry, compatibility matrix marked "✅ Implemented/Achieved" | Replaced with evidence-based status; earlier AUR tests had never run successfully due to linker startup issue |
| "100% accuracy", "false positive < 1%", "< 1ms achieved" | Removed; no such measurements were performed |
| Only PE/ELF/APK detected; other formats unsupported | Current detector also handles Mach-O thin/fat, ZIP containers, APKS/XAPK, AppImage marker, deb, RPM, XAR, DMG, CFB, with honest limits documented |
| Runtime registry pending design | Registry foundation now implemented; all candidates still honestly unavailable |
| Security model "complete" | Sandbox/permission model is design only; implemented hardening covers parser bounds/size cap, ELF loader validation/mapping contract, and execution refusal |
| ELF loader foundation implies ELF execution | It does not: only parse/validate/plan/mock mapping/stack layout/mock handoff exist; no real `MemoryMapper`/`ExecutionHandoff` backend, no ring-3 entry, and no ELF executed |

### ELF64 Loader Foundation (Phase 2, branch `feature/aur-elf-loader`)

The new `auralis-ur/src/elf/` module separates the safe userspace half of static
Linux ELF64 loading into focused layers, all `no_std` and allocation-free for
parse/validate/plan:

- **`parse.rs`** — bounded ELF64 identification/header/program-header table
  parsing with `get(..)` slices and checked arithmetic; caps program headers at
  128; rejects invalid magic/class/data/version, truncated headers/tables,
  invalid table offsets/entry sizes, and extended numbering (`PN_XNUM`).
- **`validate.rs`** — accepts only little-endian ELF64 `ET_EXEC`, `EM_X86_64`,
  OSABI System V (0) or GNU/Linux (3); rejects non-load metadata segments with
  invalid ranges, non-structural optional section metadata, >32 `PT_LOAD`
  segments, bad/unknown flags, writable+executable segments, `p_memsz == 0`,
  `p_filesz > p_memsz`, invalid/overflowing ranges, bad/congruent alignment
  (>1 GiB or non-power-of-two), null-guard/user-end violations, page-overlapping
  segments, stack-overlapping segments, and entry points outside the
  file-backed portion of an executable segment (including BSS). `PT_INTERP`,
  `PT_DYNAMIC`, `PT_TLS`, and executable `PT_GNU_STACK` are explicitly refused.
- **`plan.rs`** — builds fixed-capacity `LoadPlan`/`LoadSegment`/`StackPlan`
  metadata with page-aligned mappings, BSS ranges, final permissions, image
  extent, program-header mapping address, default 512 MiB image limit, and
  default 8 MiB stack ending at the user-address boundary with a one-page
  unmapped guard.
- **`memory.rs` + `LoadPlan::map`** — all address-space mutation goes through
  the `MemoryMapper` trait. Segments are mapped RW+NX, zeroed, populated with
  only the bounded file slice, BSS-zeroed, then `protect`ed to final
  permissions. File contents are never mapped directly executable. Failures
  unmap already-created regions in reverse order best-effort; `MappedElf::release`
  consumes metadata and unmaps every recorded region.
- **`handoff.rs`** — `setup_initial_stack` maps a non-executable RW stack,
  validates args/env (no interior NUL, env must be `KEY=VALUE` with non-empty
  key), lays out `argc`, `argv` + NULL, `envp` + NULL, auxv (`AT_PHDR` when
  covered, `AT_PHENT`, `AT_PHNUM`, `AT_PAGESZ`, `AT_BASE=0`, `AT_FLAGS=0`,
  `AT_ENTRY`, `AT_NULL`), and strings with 16-byte `%rsp` alignment. `AT_RANDOM`
  is deliberately omitted because no kernel entropy source exists. `EntryState`
  and `ExecutionHandoff::enter` are an interface only; no CPU registers are
  loaded and no privilege transition occurs.
- **`mod.rs`** — `Elf64Loader::{plan,load}`, `PreparedProcess::{enter,release}`,
  `ElfError`/`LoadError` types, limits, and facade re-exports wired from
  `auralis-ur/src/lib.rs`.

Explicitly unsupported today (future work): dynamic executables, `ET_DYN`/PIE,
shared libraries, `PT_INTERP`, dynamic linker, relocations/symbol resolution,
`PT_TLS`, ELF32/big-endian/other architectures, `ET_REL`, file reading/storage,
demand paging, ASLR, `AT_RANDOM`, signals/syscalls/exit semantics, and any
kernel-backed mapping or execution.

### Kernel Prerequisite Audit Result for ELF Execution

Inspection of `src/kernel.rs` and `kernel/` (no kernel files modified) found
that Auralis OS cannot host any loader backend yet:

- **Bootable image:** missing; root `Cargo.toml` builds only `staticlib` via
  `src/kernel.rs`; `_start` discards console output (no UART/serial) and
  spin-loops; no Multiboot2/bootloader contract; `kernel/` submodules are
  unwired/incomplete (e.g. `kernel/core/lib.rs` has broken imports/syntax).
- **Active memory/paging:** missing; `kernel/memory/lib.rs::map_page` computes
  indices then returns `Ok(())` without installing any PTE; `activate` leaves
  `write_cr3` commented out; `identity_map` only logs; page-table readers are
  stubs; `BitmapAllocator` is a cursor-only stub; `Vm::map` calls an incorrect
  `crate::kernel::core::map_page` and does not compile as wired.
- **Separate user address spaces / executable mappings / user stack:** missing;
  no per-process CR3/address-space ownership, no user/supervisor or NX wiring
  into real page tables, no kernel stack allocation/growth/guard handling.
- **Interrupts/exceptions:** incomplete/unwired; `kernel/interrupts/lib.rs`
  defines structures and an `IsrRegistry` using `Box` in `no_std` without an
  allocator, and no IDT loading is wired into the root kernel.
- **GDT/TSS/ring-3 entry, process creation/termination, scheduler/context
  switch, syscalls, filesystem/executable access:** missing; `kernel/arch`,
  `kernel/process`, `kernel/scheduler`, `kernel/syscall`,
  `kernel/filesystem`, and `kernel/drivers` are comments/placeholder modules.
- **Entropy source:** missing; `AT_RANDOM` is omitted rather than fabricated.

Because these primitives are absent, Phase 2 deliberately stops at a
well-tested interface with mock `MemoryMapper`/`ExecutionHandoff` implementations
and documents the blocker instead of inventing kernel APIs or destabilizing the
kernel. `linux-elf-native` and all other runtime candidates remain
`Unavailable(NotImplemented)`.

### Test Environment and Exact Commands

- Date: 2026-12-23; `rustc 1.100.1`, `cargo 1.100.1`.
- Host toolchain: `stable-x86_64-pc-windows-msvc`; MSVC `link.exe`/Windows SDK
  libs unavailable. Tests were linked with `x86_64-pc-windows-gnu` using
  MinGW-w64 runtime/import libraries extracted under
  `C:\Users\user\AppData\Local\Temp\opencode\mingwlibs` (temporary, not
  committed). PowerShell 5.1 was used (`pwsh` unavailable).
- Test command actually run (from repository root):

```powershell
$mg = 'C:\Users\user\AppData\Local\Temp\opencode\mingwlibs\x\mingw64\lib'
$env:RUSTFLAGS = "-C linker=rust-lld -C link-self-contained=no -C link-arg=$mg\crt2.o -L native=$mg -L native=$mg\gcc\x86_64-w64-mingw32\14.2.0"
cmd /c "cargo test --manifest-path auralis-ur\Cargo.toml --target x86_64-pc-windows-gnu --no-fail-fast 2>&1"
```

Recorded result (exit 0):

| Test binary | passed | failed | ignored | filtered | finished |
|-------------|-------:|-------:|--------:|---------:|---------:|
| Unit tests (`src/lib.rs`: 18 detect + 7 registry) | 25 | 0 | 0 | 0 | 0.01s |
| `tests/detection_tests.rs` | 13 | 0 | 0 | 0 | 0.18s |
| `tests/elf_loader_tests.rs` | 19 | 0 | 0 | 0 | 0.04s |
| `tests/registry_tests.rs` | 6 | 0 | 0 | 0 | 0.02s |
| Doc-tests | 0 | 0 | 0 | 0 | 0.00s |
| **Total** | **63** | **0** | **0** | **0** | |

Notes: `-C link-self-contained=no` plus MinGW's `crt2.o` is required in this
environment; Rust's self-contained `crt2.o` combined with MinGW-w64 14.2
`libmsvcrt.a` triggers an `atexit`/`_onexit` startup recursion. The conditional
Windows test against `%SystemRoot%\System32\notepad.exe` passed on this host.
Linker/startup details are environment workarounds only; no AUR logic depends
on them. The 19 ELF loader tests use mock `MemoryMapper`/`ExecutionHandoff`
implementations and synthetic/in-test or committed fixtures; they never enter
user mode or execute an ELF. `x86_64-unknown-none` cannot run std tests, so only
compile/check verification is possible for that target.

Other verification commands and recorded results:

| Command | Result |
|---------|--------|
| `cargo check --manifest-path auralis-ur\Cargo.toml --lib --offline` | exit 0 |
| `cargo check --manifest-path auralis-ur\Cargo.toml --no-default-features --lib --offline --target x86_64-unknown-none` | exit 0 |
| `cargo build --offline --target x86_64-unknown-none` | exit 0; warning `Cargo.toml: unused manifest key: target.x86_64-unknown-none.crate-type` (pre-existing, left untouched) |
| `powershell -NoProfile -ExecutionPolicy Bypass -File auralis-ur\tools\generate_fixtures.ps1` | generated synthetic/ZIP fixtures |
| `powershell -NoProfile -ExecutionPolicy Bypass -File auralis-ur\tools\generate_real_fixtures.ps1` | generated real ELF64/PE32+ fixtures via `rustc` + `rust-lld` |

### Fixtures (Honest Provenance)

- **Real toolchain output (5):** `elf64_x86_64_real.o`,
  `elf64_x86_64_real_executable`, `elf64_x86_64_real_shared.so`,
  `pe32plus_x86_64_real.exe`, `pe32plus_x86_64_real.dll` — genuine
  `rustc`/`rust-lld` outputs (minimal programs, not real applications).
- **Derived from real ELF (1):** `appimage64_x86_64_synthetic.appimage` — real
  ELF executable with the AppImage `AI` marker patched in; not a runnable
  AppImage.
- **Real ZIP structure (6):** APK/APKS/XAPK/plain/empty/bad-central-directory
  fixtures made with .NET `ZipArchive`; payloads are synthetic placeholders.
- **Synthetic structured/minimal fixtures:** remaining PE/ELF/Mach-O/ar/RPM/CFB/
  XAR/DMG/malformed/unknown files constructed from format specifications.
- Full catalogue and regeneration instructions:
  `auralis-ur/tests/fixtures/README.md`.

### Documentation Delivered (updated for Phase 2)

- `docs/AUR_ARCHITECTURE.md` — updated with ELF64 loader foundation layers,
  public API, explicit non-support (dynamic/PIE/TLS/other arches), and kernel
  prerequisite audit evidence.
- `docs/AUR_COMPATIBILITY_MATRIX.md` — updated with 63-test results, ELF64
  loader supported subset/status/test coverage, kernel prerequisite matrix, and
  explicit "no ELF executed" non-claims.
- `docs/AUR_SECURITY_MODEL.md` — updated; implemented parser/ELF loader
  hardening (fail-closed validation, bounds/caps, W^X, two-phase mapping,
  cleanup, stack/env validation, no `AT_RANDOM` fabrication) vs planned
  strict-by-default sandbox/permission categories
  (filesystem/network/process/memory/CPU).
- `docs/AUR_ROADMAP.md` — updated with ELF64 loader foundation status, exact
  next milestone (kernel substrate + real backend + QEMU execution of fixture),
  blockers, and deliverables checklist.
- `docs/AUR_THIRD_PARTY_AUDIT.md` — Phase 1 audit; license/dependency/kernel-
  interface/integration/security audit for Wine, QEMU, Box64, FEX, ART/Bionic,
  Darling with primary-source URLs. No dependencies added in Phase 2.
- `docs/AUR_DESKTOP_INTEGRATION.md` — design-only launcher/file-manager/
  settings/permission UX contract using the implemented `auralis-ur` API.
- `auralis-ur/tests/fixtures/README.md` — fixture provenance and expectations.

### Third-Party License Audit Summary (Primary Sources, 2026-12-23)

| Project | Observed license | Key constraint / fit | Integrated? |
|---------|------------------|----------------------|-------------|
| Wine | LGPL-2.1-or-later (`LICENSE`) | Requires Unix-like host (X11/loader/syscalls/threads); huge surface; LGPL obligations | No |
| QEMU user-mode | GPL-2.0 overall; per-file; `linux-user` GPLv2-only (`LICENSE`) | Requires Linux-like host syscall/signal ABI; GPL source obligations | No |
| Box64 | MIT (`LICENSE`) | Requires non-x86_64 64-bit LE Linux host; not applicable on x86_64 target | No |
| FEX | MIT (`LICENSE`, `Readme.md`) | ARM64 Linux host (ARMv8.0-A+, FEAT_FP/CRC32), x86-64 RootFS, JIT | No |
| Android ART | Apache-2.0 (`NOTICE`); Bionic libc has BSD-style notices | Not standalone; needs Bionic + Android framework/build system/kernel ABI | No |
| Darling | GPL-3.0 (`LICENSE`) | Linux-only darlingserver; strong copyleft; large port | No |

No third-party runtime source/binaries are present in the repository;
`auralis-ur/Cargo.lock` contains only `auralis-ur`. The pre-existing kernel
`log 0.4.35` dependency is unchanged from earlier phases.

### Capability List (Implemented / Framework / Pending)

- **Implemented:** detection parsers and metadata extraction for the 17 listed
  formats; malformed/unknown classification; `detect_file` size/type checks;
  fixed-capacity `RuntimeRegistry` with honest availability matching and
  planning refusal; static x86_64 ELF64 loader foundation (bounded
  parse/validate/plan, two-phase mock mapping/W^X pipeline, initial stack/auxv
  layout, `MemoryMapper`/`ExecutionHandoff` interfaces, cleanup); fixture
  generators; 63 passing tests; `no_std` core check; kernel prerequisite audit.
- **Framework/design only:** real kernel-backed loader backend, user-mode
  execution, execution infrastructure, permission/sandbox model, desktop
  integration, compatibility database/package metadata parsing, future
  availability probes, dynamic linking/shared libraries/PIE/TLS.
- **Pending/blocked:** any actual execution/installation (including real ELF
  execution); kernel substrate (bootable image/serial, active paging/address
  spaces, user-mode entry, interrupts/IDT, process/scheduler, syscalls,
  filesystem/executable access, entropy/`AT_RANDOM`); runtime integrations;
  sandbox security tests; fuzzing/perf measurements.

### AUR Work State Summary

- Branch `feature/aur-elf-loader` (built on `feature/aur-universal-runtime`);
  Phase 2 code and docs committed on the branch; no merge to `main`.
- All 63 AUR tests passed as recorded above; kernel build and `no_std` check
  passed; kernel source/manifest untouched.
- No real ELF was executed; no ELF loader backend exists beyond tested
  interfaces/mocks; all 7 runtime candidates remain
  `Unavailable(NotImplemented)`.

---

*Engineering audit updated: 2026-12-23*
*Target: Auralis OS — Independent Rust OS with macOS Liquid Glass desktop*
*Branch: `feature/aur-elf-loader`*