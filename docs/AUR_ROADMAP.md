# Auralis Universal Runtime (AUR) Roadmap

## Overview
A userspace application compatibility subsystem for Auralis OS that supports detection and potential execution of applications from Windows, macOS, Android, and Linux ecosystems.

## Mission Statement
AUR must operate in userspace; kernel remains independent `no_std`. Application detection using magic bytes and structural validation (not file extensions). Strict-by-default sandboxing with per-application permissions. Modular, replaceable runtime architecture.

## Phase Architecture
- **Phase A**: Repository architecture documentation ✅ Complete
- **Phase B**: Application detection library implementation ✅ In progress
- **Phase C**: Runtime registry foundation
- **Phase D**: Linux ELF compatibility investigation
- **Phase E**: Other OS integration plans later

## Milestone Timeline

| Milestone | Target | Description |
|-----------|--------|-------------|
| M1 | Complete | Architecture documentation and compatibility matrix |
| M2 | Complete | Application detection library with magic byte support |
| M3 | Q1 2027 | Runtime registry foundation with permission database |
| M4 | Q2 2027 | Linux ELF format compatibility investigation |
| M5 | Q3 2027 | Windows PE format compatibility investigation |
| M6 | Q4 2027 | macOS Mach-O and Android APK format compatibility |
| M7 | Ongoing | Sandbox enforcement and permission system |

## Current Status

### Completed
- ✅ `docs/AUR_ARCHITECTURE.md` — Complete architecture documentation
- ✅ `docs/AUR_COMPATIBILITY_MATRIX.md` — Format detection matrix with test fixtures
- ✅ `docs/AUR_SECURITY_MODEL.md` — Security model with sandbox architecture
- ✅ Repository inspection complete: 30+ source files, kernel architecture, userspace structure documented
- ✅ `F:\Auralis OS\auralis-ur` directory created for detection library
- ✅ `F:\Auralis OS\auralis-ur\Cargo.toml` — Cargo project for detection binary
- ✅ License dual-strategy (Apache-2.0 + MIT) already implemented on main branch
- ✅ Kernel build pipeline fixed (staticlib crate type, build.rs removed, kernel.rs entry point)
- ✅ Engineering report corrected with framework vs implemented vs stubs distinctions
- ✅ Application detection library with magic byte detection implemented

### Active
- 🔄 Rust application detection library — `detect_format()` using magic bytes
- 🔄 Unit tests and test fixtures for format detection
- 🔄 Runtime registry foundation design
- 🔄 Compatibility matrix populated with detection capabilities

### Blocked
- ❌ Full ELF execution not possible without kernel syscall infrastructure
- ❌ Windows PE/macOS Mach-O/Android APK execution without respective runtimes
- ❌ Sandbox enforcement not yet implemented (kernel mediation, permission checks)
- ❌ Runtime registry not yet coded

## Next Steps
1. Populate compatibility matrix with actual detection test results
2. Design and implement runtime registry foundation
3. Create `docs/AUR_ROADMAP.md` with milestone timeline
4. Commit detection library changes to `feature/aur-universal-runtime` branch
5. Update ENGINEERING_REPORT.md with AUR work status
6. Investigate sandbox mechanism design for userspace implementation