# Auralis OS

## Independent Operating System Written in Rust

### Project Vision
Auralis OS is an independent operating system combining:
- The speed and simplicity of a lightweight OS
- The polished visual experience of macOS (Liquid Glass)
- The workflow and usability philosophy of GNOME
- The memory safety and performance advantages of Rust
- The flexibility of an independent desktop environment

### Target Hardware
- Older 64-bit desktop computers
- Older laptops
- HDD-based and SSD-based systems
- Low-end processors
- Computers with limited integrated graphics
- **Minimum RAM**: 1 GB
- **Recommended RAM**: 2 GB or more

### Exclusions
- Does NOT depend on Linux or Windows as kernel or underlying OS

### Quick Start (When Built)
- BIOS and UEFI boot support
- CLI and full graphical desktop environment
- Two modes: Lightweight and Full Glass

### Build Requirements
- Rust toolchain (`rustup` with `x86_64-unknown-none` target)
- QEMU for testing
- Make (optional) for build automation

### Documentation
- See `ENGINEERING_REPORT.md` for detailed implementation plan
- See `PHASES.md` for phase-by-phase development roadmap

### Phase 4.4 Status
- **Branch**: `feature/phase-4-4-limine-memory-bootstrap`
- **Objective**: Integrate production `auralis-memory` with Limine v12.12.0 boot-time memory-map initialization and `FrameAllocator` initialization.
- **Status**: Local verification complete (`cargo fmt`, `cargo check --workspace`, `cargo check --workspace --tests`, kernel build all pass). Host tests compiled/type-checked; host link step blocked by missing import libraries (MSVC/GNU). CI branch trigger updated.
- **Documentation**: `docs/kernel/phase-4-4-memory-bootstrap.md`; `ENGINEERING_REPORT.md` updated.
