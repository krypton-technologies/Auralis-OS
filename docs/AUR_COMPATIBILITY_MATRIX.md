# Auralis Universal Runtime — Compatibility Matrix

**Status date:** 2026-12-23
**Branch:** `feature/aur-universal-runtime`

This matrix records what AUR can actually do today, supported by tests that were
actually executed. Status words are used strictly:

| Term | Meaning |
|------|---------|
| **Detection — implemented/tested** | `detect()`/`detect_file()` recognizes the format via magic bytes and structural validation; covered by committed fixture tests that passed. |
| **Inspection — partial** | Only header metadata listed here is extracted. No payload, manifest, signature, or decompression analysis. |
| **Installation** | Not implemented for any format. |
| **Execution** | Not implemented for any format. Every runtime candidate reports `Unavailable(NotImplemented)`. |

Detection never implies execution. A file detected as `Executable` still cannot
be run on Auralis OS today.

## 1. Recorded Test Environment and Results

Run on 2026-12-23 on the Windows development host.

- `rustc 1.100.1`, `cargo 1.100.1`
- Host toolchain: `stable-x86_64-pc-windows-msvc` (MSVC `link.exe`/Windows SDK
  libs unavailable, so tests are linked with the `x86_64-pc-windows-gnu` target
  using MinGW-w64 runtime/import libraries in a temporary directory)
- Test fixtures regenerated with `auralis-ur/tools/generate_fixtures.ps1` and
  `auralis-ur/tools/generate_real_fixtures.ps1`

### 1.1 Test run (44 tests + 0 doc-tests, all passed)

PowerShell command actually used (from repository root):

```powershell
$mg = 'C:\Users\user\AppData\Local\Temp\opencode\mingwlibs\x\mingw64\lib'
$env:RUSTFLAGS = "-C linker=rust-lld -C link-self-contained=no -C link-arg=$mg\crt2.o -L native=$mg -L native=$mg\gcc\x86_64-w64-mingw32\14.2.0"
cmd /c "cargo test --manifest-path auralis-ur\Cargo.toml --target x86_64-pc-windows-gnu 2>&1"
```

Recorded results:

| Test binary | Passed | Failed | Ignored | Filtered | Time |
|-------------|-------:|-------:|--------:|---------:|-----:|
| Unit tests (`src/lib.rs`: 17 detect + 8 registry) | 25 | 0 | 0 | 0 | 0.28s |
| `tests/detection_tests.rs` | 13 | 0 | 0 | 0 | 0.10s |
| `tests/registry_tests.rs` | 6 | 0 | 0 | 0 | 0.04s |
| Doc-tests | 0 | 0 | 0 | 0 | 0.00s |
| **Total** | **44** | **0** | **0** | **0** | |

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

### 1.2 Build/check verification (all passed)

| Command | Scope | Result |
|---------|-------|--------|
| `cargo check --manifest-path auralis-ur\Cargo.toml --lib --offline` | Detection + registry with default `std` feature on host | Passed (exit 0) |
| `cargo check --manifest-path auralis-ur\Cargo.toml --no-default-features --lib --target x86_64-unknown-none` | `no_std`, allocation-free core | Passed (exit 0) |
| `cargo build --target x86_64-unknown-none` | Kernel package unchanged | Passed (exit 0); emits pre-existing warning `unused manifest key: target.x86_64-unknown-none.crate-type` |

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

## 3. Runtime Availability Matrix

The built-in registry (`RuntimeRegistry::with_builtin_candidates()` and
`Default`) contains exactly these candidates. **Every one is
`Unavailable(NotImplemented)` today.** `plan_execution` fails for every
detected fixture (tested by `no_detected_fixture_can_be_planned_for_execution`).

| Runtime id | Design intent | Formats list | Guest architectures list | Availability |
|------------|---------------|--------------|--------------------------|--------------|
| `linux-elf-native` | Planned native ELF64 loader | `elf64` | x86_64 | `Unavailable(NotImplemented)` |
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

| Capability | Detected formats | Installable? | Executable on Auralis OS? |
|------------|------------------|--------------|---------------------------|
| Identification (`DetectionOutcome::Detected`) | 17 `FormatId` variants listed above | No | No |
| Inspection | Header metadata subset listed in §2 | No | No |
| Sandboxed execution | None | No | No |
| Desktop UI | None (design only: `docs/AUR_DESKTOP_INTEGRATION.md`) | No | No |

## 4. Validation Details and Known Limits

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

## 5. Malformed Fixture Results (all safely rejected)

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

## 6. Explicitly Not Claimed / Not Tested

- No format is executable on Auralis OS. No installation flow exists.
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

*Compatibility matrix version: 0.2 (evidence-based rewrite)*
*Last updated: 2026-12-23*
