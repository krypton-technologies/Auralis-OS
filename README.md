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

### Licensing

Auralis OS uses a dual-license strategy:

- **LICENSE-APACHE**: Apache License 2.0 — Permissive, patent grants, suitable for commercial use
- **LICENSE-MIT**: MIT License — Permissive, short, convenient for contribution

Both licenses grant permission to use, modify, and distribute the software, subject to their respective conditions. See the LICENSE files for full text.

Third-party components (including RustyFiles) have separate licenses documented in THIRD_PARTY_LICENSES.md.

The dual-license strategy provides maximum flexibility for users and contributors while preserving the project's open-source nature.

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
