# Auralis Universal Runtime (AUR) Roadmap

**Status date:** 2026-12-23
**Branch:** `feature/aur-universal-runtime`

AUR is a userspace compatibility subsystem for Auralis OS. It is being built
incrementally: accurate detection first, then an honest runtime registry, then
runtime investigations, and only later execution infrastructure once kernel and
userspace prerequisites exist. Detection never implies execution.

## Current State (implemented and verified)

| Area | Status | Evidence |
|------|--------|----------|
| Content-based detection (`detect`, `detect_file`) | **Implemented and tested** | `auralis-ur/src/detect.rs`, `file.rs`; 44 tests passed (25 unit + 13 detection integration + 6 registry integration), including 11 malformed fixtures |
| `no_std` core | **Verified** | `cargo check --manifest-path auralis-ur\Cargo.toml --no-default-features --lib --target x86_64-unknown-none` passed |
| Runtime registry foundation | **Implemented and tested** | `registry.rs`; 7 candidates, all `Unavailable(NotImplemented)`; `plan_execution` fails for every fixture |
| Fixtures / test suite | **Implemented and documented** | `auralis-ur/tests/`; synthetic, real `rustc`/`rust-lld` ELF64/PE32+ fixtures, real ZIP structure fixtures; provenance in `tests/fixtures/README.md` |
| Kernel independence | **Verified** | No kernel modifications; `cargo build --target x86_64-unknown-none` passes (pre-existing manifest warning only) |
| Architecture, matrix, security docs | **Rewritten to match implementation** | `docs/AUR_ARCHITECTURE.md`, `AUR_COMPATIBILITY_MATRIX.md`, `AUR_SECURITY_MODEL.md` |
| Third-party license/dependency audit | **Completed (engineering review)** | `docs/AUR_THIRD_PARTY_AUDIT.md` |
| Desktop integration design | **Design only** | `docs/AUR_DESKTOP_INTEGRATION.md`; no UI code exists |
| Execution / installation / sandbox enforcement | **Not implemented** | No process/memory/sandbox infrastructure in kernel or AUR; no runtime integrated |
| Compatibility database / package metadata extraction | **Not implemented** | No persistent database, manifest parsing, or icon extraction |

## Phase Plan

| Phase | Goal | Status |
|-------|------|--------|
| **A — Documentation and honesty baseline** | Correct false claims; separate implemented/framework/planned; define architecture and security direction | **Delivered in this cycle** |
| **B — Detection foundation** | Magic-byte + structural validation for PE, ELF, Mach-O, ZIP/APK/APKS/XAPK, AppImage, deb, RPM, XAR, DMG, CFB; malformed rejection; tests/fixtures | **Implemented for documented formats** (see matrix); deeper parsing/limits remain |
| **C — Runtime registry foundation** | Honest availability reporting, format/architecture matching, execution planning that fails without a real sandboxed runtime | **Foundation implemented**; no availability probes or integrations yet |
| **D — Linux ELF compatibility investigation** | Determine what a first native ELF loader or selected translator would require from Auralis kernel/userspace; no execution claims | **Next** (investigation only; prerequisites missing) |
| **E — Execution infrastructure and sandbox** | Permission broker, per-app profiles (filesystem/network/process/memory/CPU), isolation, limits, crash containment, audit | **Blocked** on kernel primitives and userspace service design |
| **F — Runtime integrations** | Evaluate and integrate a runtime as a separate sandboxed process with license compliance | **Not started**; candidates remain unavailable |
| **G — Windows/macOS/Android ecosystem support** | Wine/QEMU/Box64/FEX/ART/Darling or alternatives, only after ABI/sandbox/license gates | **Long-term / not started** |

## Next Increments (ordered)

1. **Detection hardening and breadth (no execution claims):**
   - add fuzzing/property tests around parsers and malformed inputs;
   - decide and document ZIP64 support or keep explicit `UnsupportedVariant`;
   - optionally parse safe, bounded package metadata (APK manifest, deb control,
     RPM tags) as a separate inspection API with tests;
   - add more real toolchain fixtures where available (for example Mach-O on a
     macOS/LLVM-capable host, real .deb/.rpm built in a controlled environment).
2. **Linux ELF investigation (Phase D):**
   - document the minimal kernel/user primitives required to load and isolate an
     ELF64 x86_64 process on Auralis (memory mapping, process creation, entry
     state, syscall/exception handling);
   - compare first-party `linux-elf-native` path vs QEMU user-mode prerequisites;
   - do not mark `linux-elf-native` or any runtime `Available` until a real
     probe and sandbox exist.
3. **Sandbox/enforcement design to implementation (Phase E):**
   - define the permission profile data model and revocation semantics;
   - specify kernel mediation requirements without adding AUR code to the
     kernel;
   - implement and test enforcement in userspace/kernel as appropriate; add
     security tests (deny-by-default, path escape, network deny, memory/CPU
     limits, crash isolation).
4. **Runtime integration gate (Phase F/G):**
   - complete license/NOTICE/source-provision plan per `docs/AUR_THIRD_PARTY_AUDIT.md`;
   - integrate each runtime only as an isolated process behind the permission
     broker; update registry availability only via real probing.
5. **Desktop integration implementation:**
   - build the inspect flow and honest disabled-run state from
     `docs/AUR_DESKTOP_INTEGRATION.md` once desktop components exist;
   - add UI tests using existing fixtures.

## Blockers and Constraints

- **Kernel is not ready for execution:** kernel has no process management,
  context switching, active paging, working driver/console I/O, or bootable
  binary in the repository today (see `ENGINEERING_REPORT.md`). AUR cannot
  bootstrap execution without those.
- **No host ABI compatibility layer:** Wine/QEMU/Box64/FEX/ART/Darling assume
  Linux/POSIX-like host interfaces and (for Box64/FEX) non-x86_64 hosts. Porting
  or adapting them is a major project and a security/licensing decision.
- **Test environment limitation:** host MSVC linker is unavailable, so tests
  were run with `x86_64-pc-windows-gnu` and MinGW libraries from a temporary
  extraction; commands and results are recorded in
  `docs/AUR_COMPATIBILITY_MATRIX.md` and `ENGINEERING_REPORT.md`. No std test
  execution is possible on `x86_64-unknown-none`.
- **No false statuses:** do not use "✅ Implemented/Achieved" for execution,
  sandbox, installers, or compatibility claims without code and actual test
  evidence.

## Deliverables Checklist (this cycle)

| Deliverable | Status |
|-------------|--------|
| Detection library (PE, Mach-O, APK, ELF + additional containers) | Done, tested |
| Malformed file rejection | Done, tested |
| Runtime registry foundation reporting honest availability | Done, tested |
| Unit + integration tests and real/synthetic fixtures with provenance | Done, 44 tests passed |
| `docs/AUR_ARCHITECTURE.md` | Rewritten |
| `docs/AUR_COMPATIBILITY_MATRIX.md` | Rewritten with actual results |
| `docs/AUR_SECURITY_MODEL.md` | Rewritten (implemented vs planned) |
| `docs/AUR_THIRD_PARTY_AUDIT.md` | Added |
| `docs/AUR_DESKTOP_INTEGRATION.md` | Added (design only) |
| `docs/AUR_ROADMAP.md` | Rewritten |
| `ENGINEERING_REPORT.md` AUR section updated with exact commands/results | Done |
| Kernel intact / `no_std` verification | Verified |
| Execution backend | **Pending — blocked; honestly unavailable** |

---

*Roadmap version: 0.2*
*Last updated: 2026-12-23*
