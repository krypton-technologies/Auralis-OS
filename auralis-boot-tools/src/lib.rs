//! Host-side tools for reproducible Auralis OS boot image generation,
//! validation, and bounded-time QEMU BIOS/UEFI boot verification.

pub mod assets;
pub mod crc32;
pub mod fat32;
pub mod gpt;
pub mod image;
pub mod qemu;
pub mod sha256;
