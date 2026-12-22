# Third-Party Licenses

This project uses the following third-party components:

## RustyFiles Fork

- **Upstream Repository**: https://github.com/gelenmedya/rustyfiles
- **Status**: RustyFiles is used as a userspace application foundation only.
- **License**: The upstream repository license should be consulted at the above URL.
- **Modification**: Auralis OS does not distribute modified RustyFiles source code. The file-manager/rustyfiles-fork directory contains only a placeholder module (`mod.rs`) for future integration.
- **Branding**: RustyFiles will be renamed and branded for Auralis OS upon integration, but the original copyright notices will be preserved in any distributed copies.

## Dependencies

- **log 0.4**: MIT/Apache-2.0 licensed (standard Rust crate)
- **bootloader 0.6**: Apache-2.0 licensed (removed from Cargo.toml due to MSVC linker requirements; re-add when toolchain supports linking)
- **x86_64-unknown-none target**: Rust standard library target, no license restrictions

## Third-Party Code Policy

- Auralis OS does not claim ownership of any third-party code.
- All third-party copyright notices are preserved in their original form.
- No third-party code is distributed as part of the kernel build until proper licensing is confirmed.
- RustyFiles integration will follow the "userspace-only" architecture rule, with proper attribution and licensing compliance.
