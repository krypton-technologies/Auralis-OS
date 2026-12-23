# Auralis Universal Runtime (AUR) Roadmap

**Status date:** 2026-12-23
**Branch:** `feature/aur-elf-loader` (built on `feature/aur-universal-runtime`)

AUR is a userspace compatibility subsystem for Auralis OS. It is being built
incrementally: accurate detection first, then an honest runtime registry, then
runtime investigations and loader foundations, and only later execution
infrastructure once kernel and userspace prerequisites exist. Detection never
implies execution; a parsed/validated/mock-mapped ELF is not execution either.

## Current State (implemented and verified)

| Area | Status | Evidence |
|------|--------|----------|
| Content-based detection (`detect`, `detect_file`) | **Implemented and tested** | `auralis-ur/src/detect.rs`, `file.rs`; full suite 63 tests passed (25 unit + 13 detection integration + 19 ELF loader integration + 6 registry integration), including 11 malformed fixtures |
| `no_std` core | **Verified** | `cargo check --manifest-path auralis-ur\Cargo.toml --no-default-features --lib --offline --target x86_64-unknown-none` passed |
| Runtime registry foundation | **Implemented and tested** | `registry.rs`; 7 candidates, all `Unavailable(NotImplemented)`; `plan_execution` fails for every fixture |
| Static ELF64 loader foundation | **Implemented and tested (interfaces/mocks only)** | `auralis-ur/src/elf/{mod,parse,validate,plan,memory,handoff}.rs`; 19 loader tests; real fixture parsed/validated/planned/mapped into a mock `MemoryMapper` and mock `ExecutionHandoff`; **no real backend or execution** |
| Fixtures / test suite | **Implemented and documented** | `auralis-ur/tests/`; synthetic, real `rustc`/`rust-lld` ELF64/PE32+ fixtures, real ZIP structure fixtures; provenance in `tests/fixtures/README.md`; `.gitattributes` keeps fixture bytes exact |
| Kernel independence | **Verified** | No kernel modifications; `cargo build --offline --target x86_64-unknown-none` passes (pre-existing manifest warning only) |
| Kernel capability audit for ELF execution | **Completed (blocker evidence)** | No bootable image, active paging, user-mode entry, process/scheduler, syscall, filesystem, or entropy services; see `docs/AUR_ARCHITECTURE.md` §4.1.1 and `ENGINEERING_REPORT.md` |
| Architecture, matrix, security docs | **Updated to match implementation** | `docs/AUR_ARCHITECTURE.md`, `AUR_COMPATIBILITY_MATRIX.md`, `AUR_SECURITY_MODEL.md` |
| Third-party license/dependency audit | **Completed (engineering review)** | `docs/AUR_THIRD_PARTY_AUDIT.md` |
| Desktop integration design | **Design only** | `docs/AUR_DESKTOP_INTEGRATION.md`; no UI code exists |
| Dynamic linking / shared libs / PIE / TLS / relocations | **Not implemented** | Static `ET_EXEC` x86_64 only; dynamic/TLS inputs explicitly rejected by loader |
| Real mapping backend, user-mode handoff, process creation | **Not implemented / blocked** | No production `MemoryMapper`/`ExecutionHandoff`; kernel lacks every prerequisite in audit |
| Execution / installation / sandbox enforcement | **Not implemented** | No kernel process/memory/sandbox infrastructure; no runtime integrated; no ELF executed |
| Compatibility database / package metadata extraction | **Not implemented** | No persistent database, manifest parsing, or icon extraction |

## Phase Plan

| Phase | Goal | Status |
|-------|------|--------|
| **A — Documentation and honesty baseline** | Correct false claims; separate implemented/framework/planned; define architecture and security direction | **Delivered in this cycle** |
| **B — Detection foundation** | Magic-byte + structural validation for PE, ELF, Mach-O, ZIP/APK/APKS/XAPK, AppImage, deb, RPM, XAR, DMG, CFB; malformed rejection; tests/fixtures | **Implemented for documented formats** (see matrix); deeper parsing/limits remain |
| **C — Runtime registry foundation** | Honest availability reporting, format/architecture matching, execution planning that fails without a real sandboxed runtime | **Foundation implemented**; no availability probes or integrations yet |
| **D — Linux ELF loader foundation & kernel prerequisite analysis** | Design/implement safe static x86_64 ELF64 parse/validate/plan/mapping-boundary/stack/handoff foundation; audit kernel prerequisites | **Loader foundation implemented/tested (mock boundaries); kernel prerequisites audited and missing**; no real ELF executed |
| **E — Kernel execution substrate + real loader backend** | Bring up bootable kernel paging/address spaces/user-mode entry/process/syscall basics; implement real `MemoryMapper`/`ExecutionHandoff` backend and run a static fixture to controlled exit | **Next — blocked on kernel primitives**; exact milestone below |
| **F — Execution infrastructure and sandbox** | Permission broker, per-app profiles (filesystem/network/process/memory/CPU), isolation, limits, crash containment, audit | **Blocked** on kernel primitives and userspace service design |
| **G — Runtime integrations** | Evaluate and integrate a runtime as a separate sandboxed process with license compliance | **Not started**; candidates remain unavailable |
| **H — Windows/macOS/Android ecosystem support** | Wine/QEMU/Box64/FEX/ART/Darling or alternatives, only after ABI/sandbox/license gates | **Long-term / not started** |

### Exact Next Milestone (Phase E entry)

**Bring up the minimal kernel execution substrate, then implement a real
`MemoryMapper` + `ExecutionHandoff` backend and run the existing
`elf64_x86_64_real_executable` fixture under QEMU until its `_start` performs a
controlled exit syscall.** Required pieces in order:

1. bootable kernel image (bootloader/Multiboot2 or equivalent) with working
   serial output so boot/trap results are observable;
2. real page-table allocation/installation, CR3 activation, per-process address
   spaces, and user/supervisor + NX/W^X page permissions;
3. user-mode transition (GDT/TSS/ring-3 entry) plus IDT/exception handling;
4. process creation/exit, scheduler/context switch, and a minimal syscall entry
   path (at minimum write/exit for a controlled smoke test);
5. kernel-backed `MemoryMapper` and `ExecutionHandoff` implementing the existing
   traits, wired to the loader, with failure tests;
6. only after real execution and sandbox/permission enforcement exist: runtime
   availability probe to consider changing `linux-elf-native` from
   `Unavailable(NotImplemented)`.

Dynamic linking/shared libraries/PIE/TLS remain later increments even after the
static execution milestone; `AT_RANDOM` requires a kernel entropy source.

## Next Increments (ordered)

1. **Kernel execution substrate + real ELF loader backend (next milestone):**
   - implement the six items in "Exact Next Milestone" above: bootable image +
     serial; active paging/address spaces/W^X; GDT/TSS/ring-3 + IDT; process/
     exit/scheduler + minimal syscall; real `MemoryMapper`/`ExecutionHandoff`
     backend with failure tests; QEMU run of `elf64_x86_64_real_executable`
     `_start` to controlled exit;
   - keep kernel independent of AUR userspace code; implement primitives as
     kernel services, not fake APIs;
   - do not mark `linux-elf-native` or any runtime `Available` until real
     execution, a probe, and sandbox exist.
2. **Static ELF loader follow-ups after real backend:**
   - add kernel entropy for `AT_RANDOM`/ASLR;
   - design dynamic linker/shared library/PIE/relocation support and TLS;
   - fuzz parse/validate/plan and add real-backend error-injection tests.
3. **Detection hardening and breadth (no execution claims):**
   - add fuzzing/property tests around parsers and malformed inputs;
   - decide and document ZIP64 support or keep explicit `UnsupportedVariant`;
   - optionally parse safe, bounded package metadata (APK manifest, deb control,
     RPM tags) as a separate inspection API with tests;
   - add more real toolchain fixtures where available (for example Mach-O on a
     macOS/LLVM-capable host, real .deb/.rpm built in a controlled environment).
4. **Sandbox/enforcement design to implementation (Phase F):**
   - define the permission profile data model and revocation semantics;
   - specify kernel mediation requirements without adding AUR code to the
     kernel;
   - implement and test enforcement in userspace/kernel as appropriate; add
     security tests (deny-by-default, path escape, network deny, memory/CPU
     limits, crash isolation).
5. **Runtime integration gate (Phase G/H):**
   - complete license/NOTICE/source-provision plan per `docs/AUR_THIRD_PARTY_AUDIT.md`;
   - integrate each runtime only as an isolated process behind the permission
     broker; update registry availability only via real probing.
6. **Desktop integration implementation:**
   - build the inspect flow and honest disabled-run state from
     `docs/AUR_DESKTOP_INTEGRATION.md` once desktop components exist;
   - add UI tests using existing fixtures.

## Blockers and Constraints

- **Kernel is not ready for execution:** audit evidence in
  `docs/AUR_ARCHITECTURE.md` §4.1.1: root kernel is a staticlib whose `_start`
  discards output and spin-loops; `kernel/` submodules are unwired/incomplete;
  `map_page` installs no PTE, CR3 activation is commented out, allocator is a
  cursor stub; no bootable image, user-mode entry, process/scheduler, syscall,
  filesystem/executable access, working interrupts/IDT, or entropy source. AUR's
  ELF loader foundation deliberately stops at the mock `MemoryMapper` /
  `ExecutionHandoff` interfaces rather than inventing kernel APIs.
- **No host ABI compatibility layer:** Wine/QEMU/Box64/FEX/ART/Darling assume
  Linux/POSIX-like host interfaces and (for Box64/FEX) non-x86_64 hosts. Porting
  or adapting them is a major project and a security/licensing decision.
- **Test environment limitation:** host MSVC linker is unavailable, so tests
  were run with `x86_64-pc-windows-gnu` and MinGW libraries from a temporary
  extraction; commands and results are recorded in
  `docs/AUR_COMPATIBILITY_MATRIX.md` and `ENGINEERING_REPORT.md`. No std test
  execution is possible on `x86_64-unknown-none`. `.gitattributes` marks
  fixtures `-text` to keep byte-exact fixtures stable on Windows.
- **No false statuses:** do not use "✅ Implemented/Achieved" for execution,
  sandbox, installers, or compatibility claims without code and actual test
  evidence.

## Deliverables Checklist (this cycle)

| Deliverable | Status |
|-------------|--------|
| Detection library (PE, Mach-O, APK, ELF + additional containers) | Done, tested |
| Malformed file rejection | Done, tested |
| Runtime registry foundation reporting honest availability | Done, tested |
| `auralis-ur/src/elf/` static ELF64 loader foundation (parse/validate/plan/mock mapping/stack/handoff interface) | Done, tested with mocks; no real execution |
| Kernel prerequisite audit for ELF execution | Done; see `AUR_ARCHITECTURE.md` §4.1.1 / `ENGINEERING_REPORT.md` |
| Unit + integration tests and real/synthetic fixtures with provenance | Done, **63 tests passed** (25 unit + 13 detection + 19 ELF loader + 6 registry) |
| `docs/AUR_ARCHITECTURE.md` | Updated |
| `docs/AUR_COMPATIBILITY_MATRIX.md` | Updated with actual results + loader/kernel matrix |
| `docs/AUR_SECURITY_MODEL.md` | Updated (loader hardening vs planned sandbox) |
| `docs/AUR_THIRD_PARTY_AUDIT.md` | Completed earlier |
| `docs/AUR_DESKTOP_INTEGRATION.md` | Design only |
| `docs/AUR_ROADMAP.md` | Updated |
| `ENGINEERING_REPORT.md` AUR section updated with exact commands/results | Updated |
| Kernel intact / `no_std` verification | Verified |
| Real kernel-backed loader/execution backend | **Pending — blocked; no real ELF executed** |

---

*Roadmap version: 0.3 (ELF64 loader foundation + kernel blocker audit)*
*Last updated: 2026-12-23*
