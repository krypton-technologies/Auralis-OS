# Auralis Universal Runtime — Compatibility Matrix

**Status date:** 2026-12-23
**Branch:** `feature/aur-elf-loader` (built on `feature/aur-universal-runtime`)

This matrix records what AUR can actually do today, supported by tests that were
actually executed. Status words are used strictly:

| Term | Meaning |
|------|---------|
| **Detection — implemented/tested** | `detect()`/`detect_file()` recognizes the format via magic bytes and structural validation; covered by committed fixture tests that passed. |
| **Inspection — partial** | Only header metadata listed here is extracted. No payload, manifest, signature, or decompression analysis. |
| **ELF64 loader foundation — implemented/tested (interfaces + mocks only)** | `elf` parses/validates/plans static x86_64 ELF64 `ET_EXEC` executables, maps through caller-supplied `MemoryMapper`, and prepares initial stack/entry state. No real kernel-backed mapper/handoff exists and no ELF is executed. |
| **Installation** | Not implemented for any format. |
| **Execution** | Not implemented for any format. Every runtime candidate reports `Unavailable(NotImplemented)`. |

Detection never implies execution. A file detected as `Executable` still cannot
be run on Auralis OS today. A successful ELF validation/load plan likewise
never implies execution.

## 1. Recorded Test Environment and Results

Run on 2026-12-23 on the Windows development host.

- `rustc 1.100.1`, `cargo 1.100.1`
- Host toolchain: `stable-x86_64-pc-windows-msvc` (MSVC `link.exe`/Windows SDK
  libs unavailable, so tests are linked with the `x86_64-pc-windows-gnu` target
  using MinGW-w64 runtime/import libraries in a temporary directory)
- Test fixtures regenerated with `auralis-ur/tools/generate_fixtures.ps1` and
  `auralis-ur/tools/generate_real_fixtures.ps1` (fixtures are marked `-text` in
  `.gitattributes` so Windows checkout/CRLF conversion cannot alter byte-exact
  inputs such as `malformed_ar_partial_header.a`)

### 1.1 Test run (63 tests + 0 doc-tests, all passed)

PowerShell command actually used (from repository root):

```powershell
$mg = 'C:\Users\user\AppData\Local\Temp\opencode\mingwlibs\x\mingw64\lib'
$env:RUSTFLAGS = "-C linker=rust-lld -C link-self-contained=no -C link-arg=$mg\crt2.o -L native=$mg -L native=$mg\gcc\x86_64-w64-mingw32\14.2.0"
cmd /c "cargo test --manifest-path auralis-ur\Cargo.toml --target x86_64-pc-windows-gnu --no-fail-fast 2>&1"
```

Recorded results (latest run; wall times vary slightly between runs):

| Test binary | Passed | Failed | Ignored | Filtered | Time |
|-------------|-------:|-------:|--------:|---------:|-----:|
| Unit tests (`src/lib.rs`: 18 detect + 7 registry) | 25 | 0 | 0 | 0 | 0.01s |
| `tests/detection_tests.rs` | 13 | 0 | 0 | 0 | 0.18s |
| `tests/elf_loader_tests.rs` | 19 | 0 | 0 | 0 | 0.04s |
| `tests/registry_tests.rs` | 6 | 0 | 0 | 0 | 0.02s |
| Doc-tests | 0 | 0 | 0 | 0 | 0.00s |
| **Total** | **63** | **0** | **0** | **0** | |

Notes:

- `link-self-contained=no` plus MinGW's own `crt2.o` is required in this
  environment; Rust's bundled self-contained `crt2.o` combined with MinGW-w64
  14.2 `libmsvcrt.a` caused an `atexit`/`_onexit` recursion at startup.
- The Windows-only `host_notepad_pe_detected_when_available` test passed on this
  host (`%SystemRoot%\System32\notepad.exe` exists). It returns early on hosts
  without that file; that conditional behavior is intentional.
- Stderr progress output from Cargo caused PowerShell to flag native-command
  output in some shells, so the command is wrapped in `cmd /c` for a clean exit
  code. The test process itself reported `test result: ok`.
- All 19 ELF loader tests use a mock in-memory `MemoryMapper` and a mock
  `ExecutionHandoff`. They prove parsing/validation/planning/mapping/stack
  behavior and cleanup; **no test enters user mode or executes an ELF file**.

### 1.2 Build/check verification (all passed)

| Command | Scope | Result |
|---------|-------|--------|
| `cargo check --manifest-path auralis-ur\Cargo.toml --lib --offline` | Detection + registry + ELF loader foundation with default `std` feature on host | Passed (exit 0) |
| `cargo check --manifest-path auralis-ur\Cargo.toml --no-default-features --lib --offline --target x86_64-unknown-none` | `no_std`, allocation-free detection/registry/ELF loader core | Passed (exit 0) |
| `cargo build --target x86_64-unknown-none --offline` | Kernel package unchanged | Passed (exit 0); emits pre-existing warning `unused manifest key: target.x86_64-unknown-none.crate-type` |

No kernel source or manifest changes were part of AUR work.

## 2. Detection Matrix (implemented and tested)

All formats below use content detection only; file extensions are ignored.
Fixtures marked *real* are genuine `rustc`/`rust-lld` output; ZIP containers use
real .NET `ZipArchive` structure; the remaining structural examples are
synthetic. See `auralis-ur/tests/fixtures/README.md` for exact provenance.

| `FormatId` | Ecosystem | Signature anchor | Extracted metadata | Fixtures exercised | Status |
|------------|-----------|------------------|--------------------|--------------------|--------|
| `pe32` | Windows | `4D 5A` at 0; `PE\0\0` at `e_lfanew`; optional magic `0x10B` | architecture, machine raw, entry RVA, kind | `pe32_x86.exe` (synthetic) | Detection implemented/tested; inspection partial |
| `pe32plus` | Windows | `4D 5A` at 0; `PE\0\0` at `e_lfanew`; optional magic `0x20B` | architecture, machine raw, entry RVA, kind (DLL/EXE) | `pe32plus_x86_64_synthetic.exe`, `pe32plus_arm64_dll.dll`, `pe32plus_x86_64_real.exe` (real), `pe32plus_x86_64_real.dll` (real), host `notepad.exe` | Detection implemented/tested; inspection partial |
| `elf32` | Linux/generic | `7F 45 4C 46 01` | architecture, machine raw, entry VA, kind | `elf32_arm` (synthetic) | Detection implemented/tested; inspection partial |
| `elf64` | Linux/generic | `7F 45 4C 46 02` | architecture, machine raw, entry VA, kind | `elf64_ppc64_be.o` (synthetic), `elf64_x86_64_real.o`, `elf64_x86_64_real_executable`, `elf64_x86_64_real_shared.so` (real) | Detection implemented/tested; inspection partial |
| `appimage` | Linux | ELF + `"AI"` + type byte 1/2 at bytes 8..11 | architecture, machine raw, entry VA, `Package` kind | `appimage64_x86_64_synthetic.appimage` (real ELF with marker patched) | Detection implemented/tested for marker; not a runnable AppImage fixture |
| `macho32` | macOS | `FEEDFACE` (BE) / `CEFAEDFE` (LE) | architecture, machine raw, kind | `macho32_ppc_be.o` (synthetic) | Detection implemented/tested; inspection partial |
| `macho64` | macOS | `FEEDFACF` (BE) / `CFFAEDFE` (LE) | architecture, machine raw, kind, `LC_MAIN` entry offset | `macho64_x86_64_exec_synthetic`, `macho64_arm64_dylib_synthetic` (synthetic) | Detection implemented/tested; inspection partial |
| `machofat` | macOS | `CAFEBABE`/`BEBAFECA` (fat32), `CAFEBABF`/`BFBAFECA` (fat64) | slice count, kind from first slice; architecture intentionally `None` | `macho_fat_universal` (synthetic) | Detection implemented/tested; per-slice metadata not exposed |
| `zip` | Generic | `PK\x03\x04` / empty `PK\x05\x06` | container entry count, `Container` kind | `zip_plain.zip`, `zip_empty.zip` (real ZIP) | Detection implemented/tested |
| `apk` | Android | ZIP + root `AndroidManifest.xml` entry | entry count, `Package` kind; architecture `None` | `apk_valid.apk` (real ZIP, placeholder manifest) | Detection implemented/tested; no manifest/signature parsing |
| `apkset` | Android | ZIP + `toc.pb` + at least one `.apk` entry | entry count, `Package` kind; architecture `None` | `apks_valid.apks` (real ZIP) | Detection implemented/tested |
| `xapk` | Android | ZIP + `manifest.json` + at least one `.apk` entry | entry count, `Package` kind; architecture `None` | `xapk_valid.xapk` (real ZIP) | Detection implemented/tested |
| `deb` | Linux | `!<arch>\n`, first member `debian-binary` = `2.0\n`, tar members present | member count, `Package` kind | `deb_valid.deb` (synthetic ar) | Detection implemented/tested; no tar/control parsing |
| `rpm` | Linux | `ED AB EE DB`, lead + `8E AD E8 01` header | index entry count, `Package` kind | `rpm_valid.rpm` (synthetic) | Detection implemented/tested; no payload/tag parsing |
| `xar` | macOS | `xar!` | `Package` kind | `xar_valid.pkg` (synthetic header) | Detection implemented/tested; no TOC XML/decompression |
| `dmg` | macOS | trailing 512-byte `koly` trailer | `Package` kind | `dmg_valid.dmg` (synthetic) | Detection implemented/tested; no filesystem/partition parsing |
| `cfb` | Generic (e.g. MSI) | `D0 CF 11 E0 A1 B1 1A E1` | `Container` kind | `cfb_valid.cfb` (synthetic) | Detection implemented/tested; MSI identity not extracted |

Explicitly not detected / intentionally rejected:

- Plain DOS `MZ` files without `PE\0\0` → `Unknown` (unit test
  `dos_mz_without_pe_signature_is_unknown`).
- Java class files (`CAFEBABE` + class version) → `Unknown` (unit test and
  `java_class.cafebabe` fixture).
- Valid non-Debian `ar` archives and empty `ar` archives → `Unknown`.
- ZIP64, multi-disk ZIPs, non-zero entry disk numbers → `Malformed(Zip,
  UnsupportedVariant)` or `InvalidZipStructure`, never accepted.
- Files with unrecognized signatures, empty files, random data, plain text with
  `.exe` extension → `Unknown`.

## 3. ELF64 Loader Foundation Matrix (implemented and tested)

The `auralis-ur/src/elf/` module implements a static x86_64 ELF64 loader
**foundation**. It is `no_std`, fixed-capacity during parse/validate/plan, and
never performs I/O or executes code. Integration tests use a mock in-memory
mapper and mock handoff; no real kernel mapper/handoff backend exists.

### 3.1 Supported input subset

| Input property | Accepted | Evidence |
|----------------|----------|----------|
| ELF class/data/version | ELF64 little-endian, identification version 1, header version 1 | Real fixture `elf64_x86_64_real_executable`; synthetic cases |
| Type / machine / OSABI | `ET_EXEC`, `EM_X86_64`, OSABI System V (0) or GNU/Linux (3) | Real fixture accepted; `ET_DYN`/`ET_REL`/ARM/PPC BE/unknown OSABI rejected |
| Program headers | 1–128 headers; standard 56-byte entries (or larger stride, bounded); extended numbering rejected | Parser/validator tests |
| Loadable segments | 1–32 `PT_LOAD`, non-empty `p_memsz`, `p_filesz <= p_memsz`, in-bounds file range, page-congruent `p_vaddr`/`p_offset`, non-overlapping page mappings, within `[0x1000, 0x0000_8000_0000_0000)`, no overlap with stack reservation | Real fixture plan + synthetic rejection tests |
| Alignment | `p_align` 0/1 or power of two ≤ 1 GiB; congruence enforced; file-backed segments page-congruent | Alignment tests |
| Permissions | `PF_R/W/X` flags with at least one bit; W+X refused; `PT_GNU_STACK` executable refused | Permission/stack tests |
| Entry point | Non-zero, inside file-backed portion of an executable `PT_LOAD` (not its BSS tail) | Entry-point tests + real fixture |
| Unsupported features | `PT_INTERP`, `PT_DYNAMIC`, `PT_TLS`, dynamic linking, shared objects, PIE/relocations, TLS, other architectures rejected | Fixture + synthetic tests |
| Section headers | Optional; if present, table metadata must be structurally valid; extended numbering refused | Section-metadata tests + real fixture (no section table) |
| File size limits | Image segment mappings capped by `max_image_bytes` (default 512 MiB); stack args/env must fit configured 8 MiB stack by default | Config/size tests |

### 3.2 Implemented behavior status

| Feature | Status | Details |
|---------|--------|---------|
| Bounded ELF64 header/program-header parsing | **Implemented + tested** | `parse.rs`; checked arithmetic, `get(..)`, no allocation |
| Structural/security validation | **Implemented + tested** | `validate.rs`; rejects malformed/overflowing/overlapping/W+X/dynamic/TLS/invalid-entry inputs with specific `ElfError` |
| Load-plan generation | **Implemented + tested** | `plan.rs`; page-aligned `LoadSegment`s, BSS ranges, stack plan, image-size limit |
| Mapping pipeline + permissions | **Implemented + tested against mock** | `LoadPlan::map` maps all segments RW+NX, zeroes page range, copies bounded file slice, zeroes BSS, then `protect`s final permissions; failure cleanup unmaps reverse-order; no direct file→executable mapping |
| Mapped-image metadata/cleanup | **Implemented + tested against mock** | `MappedElf` tracks fixed max 33 regions; `release` consumes metadata and unmaps everything best-effort |
| Initial stack layout | **Implemented + tested against mock** | `setup_initial_stack`: argc, argv/envp pointers + NULLs, auxv, strings, 16-byte RSP alignment; default stack 8 MiB + one-page guard; non-executable RW mapping; rejects NUL/malformed env/overflow/duplicate setup |
| Execution handoff interface | **Interface only + tested with mock** | `EntryState` + `ExecutionHandoff::enter`; `PreparedProcess::enter` delegates to caller; no real ring-3 transition |
| Real kernel-backed mapper/handoff | **Not implemented** | No production `MemoryMapper` or `ExecutionHandoff`; registry stays `Unavailable(NotImplemented)` |
| Dynamic linking / shared libraries / PIE / relocations / TLS | **Not implemented** | Explicitly rejected today; future work |
| `AT_RANDOM` and entropy-dependent auxv | **Not implemented** | Intentionally omitted rather than fabricated; requires kernel entropy service |
| Actual ELF execution on Auralis OS | **Not implemented / impossible today** | No bootable kernel execution substrate; no real ELF was executed |

### 3.3 Loader test coverage (19 tests)

- Real fixture: parse → validate → plan → mock map → stack setup → mock
  handoff → release for `elf64_x86_64_real_executable` (entry `0x201130`,
  two `PT_LOAD` pages, `AT_PHDR=0x200040`, no `AT_RANDOM`, mock handoff records
  state but never runs code).
- Synthetic valid ELF64 with BSS: verifies file bytes, BSS zeroing, and page
  padding zeroing.
- Rejections: magic/truncation/class/endian/version/header size; program-header
  table offset/entry size/overflow/unbounded table/count/extended numbering;
  section-header metadata; unsupported machine/type/OSABI (including real
  ELF32 ARM, PPC64 BE object, real ELF64 `.o` and `.so`); dynamic linking
  (`PT_INTERP`/`PT_DYNAMIC`), `PT_TLS`, executable `PT_GNU_STACK`; out-of-bounds
  file ranges, integer overflow in offsets/sizes/addresses/page rounding; null
  guard and user-address end; invalid flags/W+X/`p_filesz > p_memsz`;
  alignment values/congruence; overlapping segment pages; entry point zero/
  outside executable/file-backed range/BSS/data; config/stack overlap; invalid
  args/env and stack overflow; double stack setup; mock mapper failures at
  map/zero/protect with complete region cleanup; permission contract (W+X
  rejected); truncation between plan and map.

### 3.4 Kernel prerequisites for execution (audit result)

Audit of `src/kernel.rs` and `kernel/` found no usable execution substrate. See
`docs/AUR_ARCHITECTURE.md` §4.1.1 for evidence; summary:

| Capability | Status |
|------------|--------|
| Bootable kernel/bootloader | Missing (root builds staticlib; `_start` discards output and spin-loops; submodules unwired/incomplete) |
| Active paging / PTE installation / CR3 activation | Missing (`map_page` no-op; CR3 write commented; stub readers; allocator is cursor stub) |
| Separate user address spaces | Missing |
| Executable/non-executable mappings | Missing in active page tables |
| User stack mapping | Missing in kernel |
| Ring-3 entry (GDT/TSS/iret) | Missing |
| Process creation/termination | Missing (stub comments) |
| Scheduler/context switch | Missing (stub comments) |
| Syscall interface | Missing (stub comments) |
| Interrupts/IDT bring-up | Incomplete/unwired (`IsrRegistry` uses `Box` in `no_std`, no IDT loading) |
| Filesystem/executable access | Missing (stub comments) |
| Entropy source (`AT_RANDOM`) | Missing |

## 4. Runtime Availability Matrix

The built-in registry (`RuntimeRegistry::with_builtin_candidates()` and
`Default`) contains exactly these candidates. **Every one is
`Unavailable(NotImplemented)` today.** `plan_execution` fails for every
detected fixture (tested by `no_detected_fixture_can_be_planned_for_execution`).

| Runtime id | Design intent | Formats list | Guest architectures list | Availability |
|------------|---------------|--------------|--------------------------|--------------|
| `linux-elf-native` | Planned native ELF64 loader (static loader foundation exists; kernel-backed backend/probe missing) | `elf64` | x86_64 | `Unavailable(NotImplemented)` |
| `wine` | Planned Windows PE compatibility layer | `pe32`, `pe32plus` | x86_64, x86 | `Unavailable(NotImplemented)` |
| `box64` | Planned x86_64 translator on non-x86_64 hosts | `elf64` | x86_64 (guest) | `Unavailable(NotImplemented)` |
| `fex` | Planned x86/x86_64 translator on ARM64 hosts | `elf32`, `elf64` | x86, x86_64 (guest) | `Unavailable(NotImplemented)` |
| `qemu-user` | Planned user-mode emulation | `elf32`, `elf64` | x86, x86_64, arm, aarch64, riscv32, riscv64, mips, mips64, powerpc, powerpc64 | `Unavailable(NotImplemented)` |
| `android-art` | Planned Android runtime / ART | `apk`, `apkset`, `xapk` | aarch64, arm, x86_64, x86 | `Unavailable(NotImplemented)` |
| `darling` | Planned macOS compatibility layer | `macho64`, `machofat` | x86_64 | `Unavailable(NotImplemented)` |

Key limits of the current registry:

- `architectures` on an entry means target/guest binary architectures handled by
  the runtime, not the host CPU it runs on. Host requirements (Box64/FEX/ART/
  Darling/QEMU all assume Linux-like hosts today) are documented in
  `docs/AUR_THIRD_PARTY_AUDIT.md` and are not probed yet.
- No runtime is installed, bundled, linked, or launched by this crate.
- Container formats with no architecture metadata (`apk`, `apkset`, `xapk`,
  `machofat`, `zip`, `deb`, `rpm`, `xar`, `dmg`, `cfb`) produce
  `ExecutionError::ArchitectureUnknown` before runtime matching.
- A mock `Available` entry injected in tests proves the matching/planning code
  works; it is not production availability.
- The ELF64 loader foundation (§3) is not a real execution backend; it cannot
  make `linux-elf-native` available until a kernel-backed mapper/handoff and
  sandbox exist.

| Capability | Scope | Installable? | Executable on Auralis OS? |
|------------|-------|--------------|---------------------------|
| Identification (`DetectionOutcome::Detected`) | 17 `FormatId` variants listed above | No | No |
| Inspection | Header metadata subset listed in §2 | No | No |
| Static ELF64 loader foundation | ELF64 `ET_EXEC` x86_64 static subset; mock mapper/handoff only | No | No |
| Sandboxed execution | None | No | No |
| Desktop UI | None (design only: `docs/AUR_DESKTOP_INTEGRATION.md`) | No | No |

## 5. Validation Details and Known Limits

### PE32 / PE32+

- Both PE32 and PE32+ begin with `4D 5A` ("MZ"). The optional-header magic
  selects `pe32` (`0x10B`, minimum optional-header size 96) vs `pe32plus`
  (`0x20B`, minimum 112); the earlier `5A 4D` claim in repository docs was
  wrong and has been removed.
- Checks COFF header presence, optional-header size, non-zero section count,
  section table bounds, and each section's raw-data range when present.
- `BinaryKind::DynamicLibrary` when COFF characteristic `0x2000` is set;
  otherwise `Executable` when characteristic `0x0002` or entry RVA is non-zero;
  otherwise `Unknown` kind.
- Does not parse data directories, imports/exports, resources, signatures,
  Rich header, or section contents.

### ELF32 / ELF64

- Requires valid class (1/2), data encoding (1/2), and identification version 1;
  header size 52/64; `e_type` 1–4; program-header table bounds and each
  non-null segment's `p_offset + p_filesz` in bounds; section-header table
  bounds; `e_ehsize` sanity.
- `ET_EXEC` → `Executable`; `ET_DYN` → `Executable` if `PT_INTERP` exists, else
  `DynamicLibrary`; `ET_REL` → `Object`.
- AppImage marker detection only checks `EI_PAD`; it does not verify SquashFS
  payload or runtime.
- Extended numbering (`PN_XNUM`/`SHN_XINDEX`) is only sanity-checked, not fully
  parsed. Dynamic section, symbols, relocations, interpreter path, and ABI
  metadata are not extracted.

### Mach-O

- Thin headers validate load-command iteration exactly to `sizeofcmds`;
  `LC_MAIN` is extracted only for 64-bit. `Object`/`Executable`/
  `DynamicLibrary` mapped from `filetype` 1/2/6/8; other values yield
  `Unknown` kind.
- Fat headers validate up to 32 slices, alignment ≤ 15, slice ranges, slice
  magic, and matching `cputype`. Slices are not exposed individually and no
  per-slice architecture list is returned.
- No code-signature, encryption, dyld chained-fixup, or symbol inspection.
- Java class files with the shared `CAFEBABE` magic are returned as `Unknown`.

### ZIP / Android containers

- ZIP64 and multi-disk archives are explicitly refused as unsupported, not
  as valid containers.
- Entry names are read from the central directory, but entry data, compression,
  CRCs, and external attributes are not parsed or validated.
- APK classification only checks for a root entry named exactly
  `AndroidManifest.xml`; APKS checks `toc.pb` plus non-directory names ending
  in `.apk`; XAPK checks `manifest.json` plus `.apk` entries. A ZIP with those
  names is classified accordingly even if payloads are placeholders.
- No package name, version, permissions, signing certificate, DEX/ABI, or
  manifest content is extracted. Detection requires the file to start with a
  PK signature (prepended self-extracting stubs are not recognized as ZIP).

### `ar` / Debian, RPM, XAR, DMG, CFB

- All are header-level validations only; payloads are not decompressed or
  verified, and no package metadata fields are extracted.
- DMG is recognized only by the trailing 512-byte UDIF trailer, not by a
  leading signature; a file starting with `koly` shorter than 512 bytes is
  reported malformed/truncated.
- CFB validates header/FAT/directory-root basics, not FAT chains or streams.
- RPM fixture has zero index entries (valid minimal header); index type range is
  validated when entries exist.

## 6. Malformed Fixture Results (all safely rejected)

| Fixture | Outcome expected and asserted |
|---------|-------------------------------|
| `malformed_pe_truncated_header.exe` | `Malformed(Pe, Truncated)` |
| `malformed_pe_bad_optional_magic.exe` | `Malformed(Pe, InvalidHeader)` |
| `malformed_pe_section_out_of_bounds.exe` | `Malformed(Pe, OutOfBounds)` |
| `malformed_elf_bad_class` | `Malformed(Elf, InvalidHeader)` |
| `malformed_elf_truncated_program_headers` | `Malformed(Elf, OutOfBounds)` |
| `malformed_macho_bad_load_commands` | `Malformed(MachO, InvalidLoadCommands)` |
| `malformed_zip_truncated.apk` | `Malformed(Zip, Truncated)` |
| `malformed_zip_bad_central_directory.zip` | `Malformed(Zip, InvalidZipStructure)` |
| `malformed_ar_partial_header.a` | `Malformed(Ar, Truncated)` |
| `malformed_deb_bad_version.deb` | `Malformed(Deb, UnsupportedVariant)` |
| `malformed_dmg_bad_version.dmg` | `Malformed(Dmg, InvalidHeader)` |

Registry integration tests additionally assert that:

- all 7 built-in candidates are unavailable;
- none of the 25 detected fixtures can be planned for execution;
- files whose detected `kind` is `Executable` still fail planning with
  `NoRuntimeAvailable`;
- containers with `architecture == None` fail with `ArchitectureUnknown`;
- `DetectionOnly` and unavailable mock runtimes are never planned.

## 7. Explicitly Not Claimed / Not Tested

- No format is executable on Auralis OS. No installation flow exists.
- **No ELF binary was executed**, including `elf64_x86_64_real_executable`.
  Loader tests stop at mock mapping/stack preparation and mock handoff; no
  kernel process or ring-3 transition exists.
- No dynamic linking, shared-library loading, PIE/relocation processing, TLS,
  interpreter loading, `AT_RANDOM`, ASLR, or syscall/exit path was tested or
  implemented.
- No real kernel-backed `MemoryMapper` or `ExecutionHandoff` implementation was
  added; kernel paging, user-mode entry, interrupts, process, scheduler, syscall,
  filesystem, and entropy prerequisites are missing (see §3.4).
- No real-world Android APK/APKS/XAPK, real Debian/RPM distribution package, real
  XAR package, real UDIF DMG, real Apple Mach-O binary, or real Windows
  application was tested in committed fixtures. Host `notepad.exe` is the only
  real-world application tested, conditionally on Windows.
- No fuzzing, differential testing, or performance benchmarking has been
  performed. Earlier docs claimed "100% accuracy", "false positive < 1%", and
  "achieved" performance without evidence; those claims were removed.
- No ZIP64, APK signature verification, manifest parsing, code signing, or
  adversarial archive tests beyond the listed malformed fixtures.
- No sandbox enforcement exists, so no sandbox security test is claimed as
  passed.

---

*Compatibility matrix version: 0.3 (adds ELF64 loader foundation evidence)*
*Last updated: 2026-12-23*
