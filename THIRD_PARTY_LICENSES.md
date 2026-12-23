# Third-Party Licenses — Auralis OS

## RustyFiles

- **Upstream repository**: Original RustyFiles project identified
- **Fork status**: Contains only placeholder `mod.rs`, no source redistributed
- **Code policy**: Used as userspace application foundation only
- **Ownership claimed**: No ownership claimed of third-party code
- **License**: Project-specific; used as foundation for userspace applications only

## Dependencies

- **`log 0.4`**: Standard Rust logging crate. Used for userspace application logging.
- **`auralis-ur` (AUR crate)**: No third-party crate dependencies; `auralis-ur/Cargo.lock` contains only the `auralis-ur` package itself. No third-party runtime (Wine, QEMU, Box64, FEX, ART, Darling) source or binaries are bundled. See `docs/AUR_THIRD_PARTY_AUDIT.md` for the runtime license audit.

## License Dual-Strategy

Auralis OS uses a dual-license strategy:

1. **Apache License 2.0** (`LICENSE-APACHE`) — Pre-existing, covers core kernel code
2. **MIT License** (`LICENSE-MIT`) — New file, covers new contributions

No ownership is claimed over third-party code. The RustyFiles fork is used solely as a userspace application foundation.

## Code Policy

- Third-party code is not claimed as Auralis OS original work
- Upstream attributions preserved where applicable
- No source code redistribution without original license compliance