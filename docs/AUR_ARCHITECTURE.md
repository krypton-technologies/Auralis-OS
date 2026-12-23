# Auralis Universal Runtime (AUR) — Architecture

**Status date:** 2026-12-23
**Branch:** `feature/aur-universal-runtime`
**Code location:** `auralis-ur/` (Rust crate `auralis-ur`)

AUR is the userspace application-compatibility subsystem for Auralis OS. Its
purpose is to identify foreign application/package formats accurately, report
runtime capability honestly, and eventually host modular, sandboxed execution
backends. This document separates what is **implemented and tested today** from
what is **planned design**, so the repository never overstates capability.

## 1. Design Principles

1. **Userspace only.** AUR is not part of the kernel. The kernel remains an
   independent `no_std` staticlib build (`x86_64-unknown-none`); no kernel source
   or ABI was changed for AUR.
2. **Detection never implies execution.** A successful detection only means the
   bytes passed the documented structural checks. Executability is decided
   separately by the runtime registry, which currently reports every runtime as
   unavailable.
3. **Content, not file names.** Detection uses magic bytes plus structural
   validation. File extensions are never consulted.
4. **Malformed input is rejected safely.** Inputs with a recognized signature
   but invalid structure produce `Malformed`, never a detection result.
5. **Strict-by-default sandboxing (planned).** No runtime will execute an
   application without an explicit, per-application permission profile once
   execution infrastructure exists.
6. **Modular, replaceable runtimes.** AUR Core, Format Handlers, Execution
   Infrastructure, and Desktop Integration are deliberately separate layers.
7. **No bundled runtime payloads.** No third-party runtime code is linked into
   `auralis-ur`; runtime candidates are registry descriptors only.
8. **Honest reporting.** Unknown or unavailable things are reported as unknown
   or unavailable, with a reason.

## 2. Layer Overview

```
+-------------------------------------------------------------------+
| Desktop Integration (DESIGN ONLY — docs/AUR_DESKTOP_INTEGRATION.md) |
| launcher / file manager / settings / permission dialogs          |
+--------------------------------+----------------------------------+
                                 | detect_file / registry API
+--------------------------------v----------------------------------+
| AUR Core — crate `auralis-ur` (IMPLEMENTED FOUNDATION)            |
|                                                                    |
|  Format Handlers (`detect.rs`)     Runtime Registry (`registry.rs`)|
|  - signature + validation          - fixed-capacity, no_std        |
|  - DetectionOutcome                - 7 candidates, all Unavailable |
|  - metadata extraction             - plan_execution -> error today |
|                                                                    |
|  File wrapper (`file.rs`, `std` feature only)                      |
+--------------------------------+----------------------------------+
                                 | future execution plans
+--------------------------------v----------------------------------+
| Execution Infrastructure (NOT IMPLEMENTED)                         |
| sandbox broker, per-app permissions, process/memory/CPU limits   |
+--------------------------------+----------------------------------+
                                 | future kernel primitives
+--------------------------------v----------------------------------+
| Auralis OS kernel (UNCHANGED, `no_std`, staticlib)                 |
+-------------------------------------------------------------------+
```

The only layers with code today are **AUR Core** (detection + registry) and a
small `std`-only file-reading wrapper. The execution layer, permission
enforcement, and desktop UI are designs only.

## 3. Implemented AUR Core (`auralis-ur`)

### 3.1 Crate layout

| File | Role | `no_std`? |
|------|------|-----------|
| `auralis-ur/src/lib.rs` | Public re-exports; `#![cfg_attr(not(test), no_std)]`; default `std` feature gates only `file` | yes |
| `auralis-ur/src/detect.rs` | Content detection, structural validation, metadata extraction | yes (`core` only) |
| `auralis-ur/src/registry.rs` | Fixed-capacity runtime registry and execution planning | yes (`core` only) |
| `auralis-ur/src/file.rs` | `detect_file(path)` convenience wrapper with size/type checks | no (`std` feature) |
| `auralis-ur/tests/` | Integration tests + generated fixtures + fixture provenance | tests use `std` |
| `auralis-ur/tools/` | PowerShell fixture generators and minimal Rust fixture sources | host tooling |

The crate has **zero third-party crate dependencies** (`auralis-ur/Cargo.lock`
contains only `auralis-ur` itself). It is dual-licensed `MIT OR Apache-2.0`.

### 3.2 Public API (actual)

```rust
// Detection (no I/O, never executes input)
pub fn detect(bytes: &[u8]) -> DetectionOutcome;

pub enum DetectionOutcome {
    Detected(DetectionResult),
    Malformed(Malformed),
    Unknown,
}

pub struct DetectionResult {
    pub format: FormatId,
    pub architecture: Option<Architecture>,
    pub machine_raw: Option<u32>,
    pub entry_point: Option<EntryPoint>,
    pub kind: BinaryKind,
    pub container_entries: Option<u32>,
}

// File wrapper (`std` feature, default on)
pub fn detect_file(path: &Path) -> std::io::Result<DetectionOutcome>;
pub const MAX_DETECTION_FILE_SIZE: u64 = 256 * 1024 * 1024;

// Runtime registry
pub struct RuntimeRegistry { /* fixed array of MAX_RUNTIMES = 16 */ }
pub fn RuntimeRegistry::with_builtin_candidates() -> RuntimeRegistry;
pub fn RuntimeRegistry::register(&mut self, entry: RuntimeEntry)
    -> Result<(), RegistryError>;
pub fn RuntimeRegistry::get(&self, id: &str) -> Option<RuntimeEntry>;
pub fn RuntimeRegistry::available_for(
    &self, format: FormatId, architecture: Option<Architecture>,
) -> Option<RuntimeEntry>;
pub fn RuntimeRegistry::plan_execution(
    &self, detection: &DetectionResult,
) -> Result<ExecutionPlan, ExecutionError>;
```

`DetectionOutcome` keeps the three outcomes distinct:

- `Detected(result)` — signature matched and structural validation passed.
- `Malformed(Malformed { family, reason })` — signature matched but validation
  failed; callers must not treat the file as a valid format instance.
- `Unknown` — no recognized signature matched (including empty files, random
  data, plain DOS `MZ` files without a valid PE header, Java class files, and
  non-Debian `ar` archives).

`detect_file` reads a regular file up to 256 MiB and delegates to `detect`. It
returns explicit I/O errors for missing files, directories/non-regular files,
and oversized files. It never mutates or executes the file. Streaming detection
for larger images is a future task.

### 3.3 Detection algorithm

Detection is two-stage and stateless:

1. **Signature dispatch** on leading bytes (`MZ`, `\x7fELF`, Mach-O magics,
   `PK\x03\x04`/`PK\x05\x06`, `!<arch>\n`, RPM, CFB, XAR, DMG trailer).
2. **Structural validation** using bounds-checked slice access and checked
   arithmetic only (`checked_add`, `checked_mul`, `get(..)`). No panic on
   truncated/out-of-range fields; no allocation during detection; no recursion.

Format handlers currently implemented in `detect.rs`:

| Format(s) | `FormatId` values | Signature anchor | Structural validation highlights |
|-----------|-------------------|------------------|----------------------------------|
| Windows PE | `Pe32`, `Pe32Plus` | `4D 5A` ("MZ") at 0, `PE\0\0` at `e_lfanew` (`0x3C`) | COFF header, optional-header magic (`0x10B` PE32 / `0x20B` PE32+), minimum optional-header size, non-empty section table, section raw ranges in bounds; DLL vs executable from COFF characteristics; entry RVA if non-zero. A plain DOS `MZ` without `PE\0\0` is `Unknown`, not malformed PE. |
| Linux/ELF | `Elf32`, `Elf64`, `AppImage` | `7F 45 4C 46`, class 1/2, data 1/2, version 1 | ELF header size, `e_type` 1–4, program-header table bounds and per-segment file ranges, section-header table bounds, `PT_INTERP` distinguishes PIE executable from shared library, extended numbering sanity. AppImage when `EI_PAD` bytes 8..11 are `"AI"` + type 1/2. |
| macOS Mach-O | `MachO32`, `MachO64`, `MachOFat` | Thin: `FEEDFACE`/`CEFAEDFE`/`FEEDFACF`/`CFFAEDFE`; fat: `CAFEBABE`/`BEBAFECA`/`CAFEBABF`/`BFBAFECA` | Thin: header size, file type range, load-command table iteration and bounds, `LC_MAIN` entry offset (64-bit). Fat: 1–32 slices, slice offset/size bounds, alignment limit, slice header magic and matching `cputype`. `0xCAFEBABE` with non-fat `nfat` is treated as Java class (`Unknown`). |
| ZIP / Android | `Zip`, `Apk`, `ApkSet`, `Xapk` | `PK\x03\x04` (local) or `PK\x05\x06` (empty archive) at 0 | EOCD search within trailing 65557 bytes with exact comment-length match; rejects ZIP64/multi-disk as `UnsupportedVariant`; central-directory records validated and terminated exactly at EOCD; every entry's local header checked before the central directory; optional digital-signature record accepted. Classification: `toc.pb` + `.apk` entries → `ApkSet`; `manifest.json` + `.apk` entries → `Xapk`; root `AndroidManifest.xml` → `Apk`; else `Zip`. |
| `ar` / Debian | `Deb` | `!<arch>\n` | 60-byte member headers, decimal sizes, even-byte padding, full member bounds. First member must be `debian-binary` (otherwise `Unknown` for non-Debian `ar`); version must be exactly `2.0\n`; requires `control.tar*` and `data.tar*` members. |
| RPM | `Rpm` | `ED AB EE DB` | Lead length/major (3 or 4)/type; header magic `8E AD E8 01`; index/data bounds and size caps; index entry type range. |
| OLE CFB | `Cfb` | `D0 CF 11 E0 A1 B1 1A E1` | Version 3/4, byte order `FFFE`, sector shift coherence, file multiple of sector size, minimum sectors, FAT/DIFAT/header-directory bounds, root directory entry type `5` and UTF-16LE name `"Root Entry"`. |
| XAR | `Xar` | `xar!` | Header size/version 1, non-zero TOC lengths, compressed TOC in bounds. |
| UDIF disk image | `Dmg` | trailing 512-byte `koly` trailer | Trailer version 4 and header size 512, data-fork and XML ranges in bounds, non-zero sector count. |

Metadata (`architecture`, `machine_raw`, `entry_point`, `kind`,
`container_entries`) is extracted only where the format exposes it directly.
For example, PE reports `EntryPointKind::PeRva`, ELF reports
`EntryPointKind::ElfVirtualAddress`, and thin Mach-O with `LC_MAIN` reports
`EntryPointKind::MachOEntryOffset`. Containers (ZIP/APK, Debian, fat Mach-O,
etc.) do not guess an inner architecture; `plan_execution` therefore returns
`ArchitectureUnknown` for them.

Full per-format fixture expectations and known limits are in
`docs/AUR_COMPATIBILITY_MATRIX.md`. Fixture provenance is documented in
`auralis-ur/tests/fixtures/README.md`.

### 3.4 Runtime registry

The registry is a fixed-capacity (`MAX_RUNTIMES = 16`) array that works without
allocation. Each `RuntimeEntry` records:

- stable `id` and human-readable `name`;
- target `formats` and target-binary `architectures` (guest architectures, not
  host requirements);
- maximum designed `Capability` (`DetectionOnly` or `SandboxedExecution`);
- `Availability` (`Available` or `Unavailable(reason)`), with reasons
  `NotImplemented`, `NotInstalled`, `Disabled`, `HostUnsupported`.

Honesty rules encoded in code:

- `RuntimeEntry::can_execute` requires `Available` **and**
  `Capability::SandboxedExecution` **and** a matching format/architecture.
- `with_builtin_candidates()` (also `Default`) registers seven planned
  candidates — `linux-elf-native`, `wine`, `box64`, `fex`, `qemu-user`,
  `android-art`, `darling` — all as
  `Unavailable(UnavailableReason::NotImplemented)`.
- `plan_execution` never launches anything. With the built-in registry it
  always fails: `ArchitectureUnknown` if detection has no architecture, else
  `NoRuntimeAvailable { format, architecture }`.
- Tests use injected mock `Available` entries only to verify matching and
  planning logic; production code never fabricates availability.
- Availability in a future integration must come from a real runtime probe.
  The registry itself does no probing and spawns no processes.
- Host requirements for runtime candidates (for example Box64/FEX require
  non-x86_64/ARM64 hosts) are documented in `docs/AUR_THIRD_PARTY_AUDIT.md` and
  must be enforced by that future probe (`HostUnsupported`).

## 4. Planned Components (NOT implemented)

### 4.1 Execution Infrastructure

No execution backend exists in this repository. In particular there is no
process launcher, ELF loader, PE loader, syscall translator, sandbox enforcer,
or permission database implementation. The planned responsibilities are:

- accept an `ExecutionPlan` only from a genuinely `Available` runtime;
- obtain an explicit permission profile before start (filesystem, network,
  process, memory, CPU) — see `docs/AUR_SECURITY_MODEL.md`;
- mediate runtime access to kernel resources according to that profile;
- enforce memory/CPU limits and crash isolation;
- record audit events for permission decisions and violations;
- report termination status to the desktop layer.

This layer depends on Auralis OS kernel/userspace primitives that do not exist
yet (for example process creation/isolation, active virtual memory management,
and usable file/console services). Those primitives must be designed and
implemented in the kernel and userspace separately; AUR does not add them to
the kernel and no such work is claimed here.

### 4.2 Runtime integration candidates

Per-runtime investigations (license, dependencies, kernel interface needs,
integration difficulty, security) are in `docs/AUR_THIRD_PARTY_AUDIT.md`. None
of these runtimes is integrated. The registry lists candidate descriptors only
so UI and callers receive consistent, honest identifiers.

### 4.3 Compatibility database and metadata UI

A persistent compatibility database, icon extraction, package metadata parsing
(APK manifest, MSI tables, deb control fields, RPM tags), and install/uninstall
flows are **not implemented**. Detection intentionally reports only header
metadata and container entry counts today.

## 5. Kernel Boundary

- Kernel manifest/source (`Cargo.toml`, `src/kernel.rs`) were not modified by
  AUR work.
- The kernel still builds for `x86_64-unknown-none` as a `no_std` staticlib.
  The root manifest emits a pre-existing warning about
  `unused manifest key: target.x86_64-unknown-none.crate-type`; it is unrelated
  to AUR and left untouched.
- `auralis-ur` also compiles with `--no-default-features` for
  `x86_64-unknown-none`, confirming its detection and registry core stay
  `no_std` and allocation-free.
- No bootable kernel binary or runtime syscall interface is claimed. Kernel
  limitations documented in `ENGINEERING_REPORT.md` still apply.

## 6. Dependencies and Licensing

- `auralis-ur`: **no third-party crate dependencies**. Optional `std` feature
  uses only Rust's standard library.
- AUR does not borrow code from Wine, QEMU, Box64, FEX, Android ART, or
  Darling. Fixtures are either generated synthetically in-repo, built from
  minimal in-repo Rust sources with the local Rust toolchain, or created with
  .NET `ZipArchive`; no third-party binaries are redistributed.
- Root project dual-license strategy remains Apache-2.0 + MIT; see
  `THIRD_PARTY_LICENSES.md` and `docs/AUR_THIRD_PARTY_AUDIT.md`.

## 7. Related Documents

- `docs/AUR_COMPATIBILITY_MATRIX.md` — implemented detection table, runtime
  availability, and recorded test results.
- `docs/AUR_SECURITY_MODEL.md` — implemented parsing hardening vs planned
  sandbox/permission model.
- `docs/AUR_THIRD_PARTY_AUDIT.md` — runtime candidate license/dependency audit.
- `docs/AUR_DESKTOP_INTEGRATION.md` — desktop/launcher UX design.
- `docs/AUR_ROADMAP.md` — current state, blockers, and next increments.
- `auralis-ur/tests/fixtures/README.md` — fixture provenance and per-file
  expectations.
- `ENGINEERING_REPORT.md` — build/test commands and recorded results.

---

*AUR architecture version: 0.2 (honest status rewrite)*
*Last updated: 2026-12-23*
