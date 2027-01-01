//! Pinned Limine v12.12.0 asset provenance and loading.

use std::fs;
use std::path::Path;

use crate::sha256::sha256_hex;

/// Pinned Limine release version.
pub const LIMINE_VERSION: &str = "v12.12.0";

/// One pinned input file recorded in the provenance manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedFile {
    /// Path relative to the Limine binary asset directory.
    pub relative_path: &'static str,
    /// Expected size in bytes.
    pub size: u64,
    /// Expected lowercase SHA-256 digest.
    pub sha256: &'static str,
}

/// All tracked Limine assets used to build and install the boot images.
pub const PINNED_LIMINE_FILES: &[PinnedFile] = &[
    PinnedFile {
        relative_path: "limine-bios.sys",
        size: 355_740,
        sha256: "b1bba82bcb9088ea9d0b6089598aaa0c5fff0f26b0820b9babeb50146b408e55",
    },
    PinnedFile {
        relative_path: "BOOTX64.EFI",
        size: 409_600,
        sha256: "b44200c2eea9016fbe4df96b532a2f76dcd46401ea41c381cb9e9b965052b75c",
    },
    PinnedFile {
        relative_path: "LICENSE",
        size: 1_297,
        sha256: "f174b8ff78f6f8982a1fc992668f8486eb8cf598f6938923c22e9bb50f8338a8",
    },
    PinnedFile {
        relative_path: "3RDPARTY.md",
        size: 61_736,
        sha256: "bb4be1781472aa50442dbe6ec24ed644ee60308deeda04396d62104093a8e708",
    },
    PinnedFile {
        relative_path: "limine.c",
        size: 71_238,
        sha256: "516594e6076a9bd9f79b36e9dfb627b2b895eda83808d3e4a20314fa0efb2d67",
    },
    PinnedFile {
        relative_path: "Makefile",
        size: 260,
        sha256: "bf65c6e9e26c9ec7a0e07054ad3cf7206e394cc12871f438c8b8b0e088a57ae2",
    },
    PinnedFile {
        relative_path: "limine-bios-hdd.h",
        size: 164_996,
        sha256: "2421c0c80f75f19a6f79bb35c271dbe0733a82558fc2229c4025ecccf25a8eb9",
    },
    PinnedFile {
        relative_path: "limine-tool-windows-x86/limine.exe",
        size: 98_304,
        sha256: "02871b9c2236b5030e638d40863e24f49beda9336e8299509011f2768676e70c",
    },
];

/// Verified Limine data files embedded into boot images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimineAssets {
    /// BIOS stage 2 (`limine-bios.sys`).
    pub limine_bios_sys: Vec<u8>,
    /// UEFI x86_64 loader (`BOOTX64.EFI`).
    pub bootx64: Vec<u8>,
    /// Limine license text.
    pub license: Vec<u8>,
    /// Limine third-party notices.
    pub third_party: Vec<u8>,
}

/// Verify every pinned Limine file under `limine_dir`, rejecting missing,
/// modified, or unexpected-size files.
pub fn verify_limine_provenance(limine_dir: &Path) -> Result<String, String> {
    let mut manifest = String::new();
    manifest.push_str(&format!("limine_version={LIMINE_VERSION}\n"));
    for pinned in PINNED_LIMINE_FILES {
        let path = limine_dir.join(pinned.relative_path);
        let data = fs::read(&path)
            .map_err(|error| format!("failed to read pinned asset {}: {error}", path.display()))?;
        if data.len() as u64 != pinned.size {
            return Err(format!(
                "pinned asset {} has size {}, expected {}",
                path.display(),
                data.len(),
                pinned.size
            ));
        }
        let digest = sha256_hex(&data);
        if digest != pinned.sha256 {
            return Err(format!(
                "pinned asset {} SHA-256 mismatch: got {digest}, expected {}",
                path.display(),
                pinned.sha256
            ));
        }
        manifest.push_str(&format!(
            "limine_asset_sha256[{}]={}\n",
            pinned.relative_path, pinned.sha256
        ));
    }
    Ok(manifest)
}

/// Load the four data assets after verifying their pinned hashes.
pub fn load_verified_limine_assets(limine_dir: &Path) -> Result<LimineAssets, String> {
    verify_limine_provenance(limine_dir)?;
    let read = |name: &str| -> Result<Vec<u8>, String> {
        let path = limine_dir.join(name);
        fs::read(&path).map_err(|error| format!("failed to read {}: {error}", path.display()))
    };
    Ok(LimineAssets {
        limine_bios_sys: read("limine-bios.sys")?,
        bootx64: read("BOOTX64.EFI")?,
        license: read("LICENSE")?,
        third_party: read("3RDPARTY.md")?,
    })
}

/// Load the data assets without checking hashes. Intended for focused tests
/// and callers that have already verified the directory.
pub fn load_limine_assets_unchecked(limine_dir: &Path) -> Result<LimineAssets, String> {
    let read = |name: &str| -> Result<Vec<u8>, String> {
        let path = limine_dir.join(name);
        fs::read(&path).map_err(|error| format!("failed to read {}: {error}", path.display()))
    };
    Ok(LimineAssets {
        limine_bios_sys: read("limine-bios.sys")?,
        bootx64: read("BOOTX64.EFI")?,
        license: read("LICENSE")?,
        third_party: read("3RDPARTY.md")?,
    })
}
