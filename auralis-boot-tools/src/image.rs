//! Reproducible BIOS/UEFI boot image composition, Limine BIOS installation,
//! and end-to-end image validation.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use auralis_boot::{
    validate_limine_config, AURALIS_CONFIG_TEXT, KERNEL_FILE_NAME, LIMINE_BIOS_SYS_FILE,
    LIMINE_CONFIG_FILE,
};

use crate::assets::LimineAssets;
use crate::fat32::{build_fat32_volume, FatFile, FatVolume, SECTOR_SIZE};
use crate::gpt::{
    validate_gpt, write_gpt, GptInfo, BIOS_PARTITION_BYTE_OFFSET, DISK_TOTAL_SECTORS,
    ESP_BYTE_LENGTH, ESP_BYTE_OFFSET, ESP_SECTORS, ESP_START_LBA,
};

/// FAT volume ID used for deterministic, reproducible images.
pub const FAT_VOLUME_ID: u32 = 0xA0A1_2026;
/// Path of the Limine license preserved in the ESP.
pub const IMAGE_LICENSE_FILE: &str = "LICENSE";
/// Path of the Limine third-party notices preserved in the ESP.
pub const IMAGE_THIRD_PARTY_FILE: &str = "3RDPARTY.MD";
/// UEFI loader directory prefix.
pub const EFI_BOOT_DIR: &str = "EFI/BOOT";

/// Firmware target a boot image is prepared for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageMode {
    /// BIOS boot through Limine's installed stage 1/stage 2 plus `limine-bios.sys`.
    Bios,
    /// UEFI boot through `EFI/BOOT/BOOTX64.EFI`.
    Uefi,
}

impl ImageMode {
    /// Lowercase stable mode label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bios => "bios",
            Self::Uefi => "uefi",
        }
    }

    /// File name used for this mode's image.
    pub const fn image_file_name(self) -> &'static str {
        match self {
            Self::Bios => "auralis-bios.img",
            Self::Uefi => "auralis-uefi.img",
        }
    }
}

/// Parsed metadata from a validated real kernel ELF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelElfInfo {
    /// ELF entry virtual address.
    pub entry: u64,
    /// Number of `PT_LOAD` program headers.
    pub load_segments: u16,
    /// Lowest loaded virtual address.
    pub min_vaddr: u64,
    /// Highest loaded virtual end (exclusive).
    pub max_vaddr: u64,
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| "truncated ELF/PE field".to_string())?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "truncated ELF/PE field".to_string())?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, String> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or_else(|| "truncated ELF/PE field".to_string())?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

/// Validate that `kernel` is a real ELF64 x86_64 higher-half executable with
/// at least one well-formed loadable segment. This rejects placeholder files
/// and malformed kernel artifacts before an image is generated.
pub fn validate_kernel_elf(kernel: &[u8]) -> Result<KernelElfInfo, String> {
    if kernel.len() < 64 || &kernel[0..4] != b"\x7fELF" {
        return Err("kernel is not an ELF file".into());
    }
    if kernel[4] != 2 {
        return Err("kernel ELF is not 64-bit".into());
    }
    if kernel[5] != 1 {
        return Err("kernel ELF is not little-endian".into());
    }
    if kernel[6] != 1 {
        return Err("kernel ELF has an unsupported identification version".into());
    }
    let elf_type = read_u16(kernel, 16)?;
    if elf_type != 2 && elf_type != 3 {
        return Err(format!(
            "kernel ELF type {elf_type} is not an executable (ET_EXEC/ET_DYN)"
        ));
    }
    let machine = read_u16(kernel, 18)?;
    if machine != 62 {
        return Err(format!("kernel ELF machine {machine} is not x86_64"));
    }
    let entry = read_u64(kernel, 24)?;
    let phoff = read_u64(kernel, 32)?;
    let phentsize = read_u16(kernel, 54)?;
    let phnum = read_u16(kernel, 56)?;
    if phnum == 0 || phentsize < 56 {
        return Err("kernel ELF has no valid program header table".into());
    }
    let table_end = phoff
        .checked_add(u64::from(phentsize) * u64::from(phnum))
        .ok_or_else(|| "kernel ELF program header table overflows".to_string())?;
    if table_end > kernel.len() as u64 {
        return Err("kernel ELF program header table exceeds file size".into());
    }
    let mut load_segments = 0u16;
    let mut min_vaddr = u64::MAX;
    let mut max_vaddr = 0u64;
    for index in 0..phnum as usize {
        let offset = (phoff as usize)
            .checked_add(index * phentsize as usize)
            .ok_or_else(|| "kernel ELF program header offset overflow".to_string())?;
        let p_type = read_u32(kernel, offset)?;
        if p_type != 1 {
            continue;
        }
        let p_offset = read_u64(kernel, offset + 8)?;
        let p_vaddr = read_u64(kernel, offset + 16)?;
        let p_filesz = read_u64(kernel, offset + 32)?;
        let p_memsz = read_u64(kernel, offset + 40)?;
        if p_filesz > p_memsz {
            return Err("kernel ELF PT_LOAD filesz exceeds memsz".into());
        }
        let file_end = p_offset
            .checked_add(p_filesz)
            .ok_or_else(|| "kernel ELF segment file range overflows".to_string())?;
        if file_end > kernel.len() as u64 {
            return Err("kernel ELF segment exceeds file size".into());
        }
        let mem_end = p_vaddr
            .checked_add(p_memsz)
            .ok_or_else(|| "kernel ELF segment virtual range overflows".to_string())?;
        min_vaddr = min_vaddr.min(p_vaddr);
        max_vaddr = max_vaddr.max(mem_end);
        load_segments += 1;
    }
    if load_segments == 0 {
        return Err("kernel ELF has no PT_LOAD segments".into());
    }
    const LIMINE_HIGHER_HALF_BASE: u64 = 0xFFFF_FFFF_8000_0000;
    if min_vaddr < LIMINE_HIGHER_HALF_BASE || entry < min_vaddr || entry >= max_vaddr {
        return Err(
            "kernel ELF is not a higher-half executable with entry inside a load segment".into(),
        );
    }
    Ok(KernelElfInfo {
        entry,
        load_segments,
        min_vaddr,
        max_vaddr,
    })
}

/// Validate the PE32+ x86_64 headers of the Limine UEFI executable.
pub fn validate_pe_x86_64(pe: &[u8]) -> Result<(), String> {
    if pe.len() < 64 || &pe[0..2] != b"MZ" {
        return Err("UEFI executable is missing the MZ header".into());
    }
    let pe_offset = read_u32(pe, 0x3c)? as usize;
    if pe_offset + 6 > pe.len() {
        return Err("UEFI executable PE header offset is out of range".into());
    }
    if &pe[pe_offset..pe_offset + 4] != b"PE\0\0" {
        return Err("UEFI executable is missing the PE signature".into());
    }
    let machine = read_u16(pe, pe_offset + 4)?;
    if machine != 0x8664 {
        return Err(format!(
            "UEFI executable machine {machine:#x} is not x86_64"
        ));
    }
    let optional_magic = read_u16(pe, pe_offset + 24)?;
    if optional_magic != 0x20b {
        return Err("UEFI executable is not PE32+".into());
    }
    Ok(())
}

/// Build the deterministic FAT32 file set embedded in an image.
pub fn image_files(mode: ImageMode, kernel_elf: &[u8], assets: &LimineAssets) -> Vec<FatFile> {
    let mut files = vec![
        FatFile {
            path: LIMINE_CONFIG_FILE.to_string(),
            data: AURALIS_CONFIG_TEXT.as_bytes().to_vec(),
        },
        FatFile {
            path: KERNEL_FILE_NAME.to_string(),
            data: kernel_elf.to_vec(),
        },
        FatFile {
            path: IMAGE_LICENSE_FILE.to_string(),
            data: assets.license.clone(),
        },
        FatFile {
            path: IMAGE_THIRD_PARTY_FILE.to_string(),
            data: assets.third_party.clone(),
        },
    ];
    match mode {
        ImageMode::Bios => files.push(FatFile {
            path: LIMINE_BIOS_SYS_FILE.to_string(),
            data: assets.limine_bios_sys.clone(),
        }),
        ImageMode::Uefi => files.push(FatFile {
            path: format!("{EFI_BOOT_DIR}/BOOTX64.EFI"),
            data: assets.bootx64.clone(),
        }),
    }
    files
}

/// Compose a reproducible boot image before BIOS boot code installation.
///
/// The returned bytes are a complete GPT disk with a FAT32 ESP. For
/// [`ImageMode::Bios`], the caller must write it to a file and run
/// [`install_limine_bios`] (the CLI does this automatically). For
/// [`ImageMode::Uefi`], the image is ready to boot.
pub fn compose_boot_image(
    mode: ImageMode,
    kernel_elf: &[u8],
    assets: &LimineAssets,
) -> Result<Vec<u8>, String> {
    validate_kernel_elf(kernel_elf)?;
    let files = image_files(mode, kernel_elf, assets);
    let fat = build_fat32_volume(ESP_SECTORS, ESP_START_LBA, FAT_VOLUME_ID, &files)?;
    if fat.len() != ESP_BYTE_LENGTH {
        return Err(format!(
            "FAT32 volume length {} does not match ESP length {ESP_BYTE_LENGTH}",
            fat.len()
        ));
    }
    let mut image = vec![0u8; DISK_TOTAL_SECTORS as usize * SECTOR_SIZE];
    write_gpt(&mut image)?;
    image[ESP_BYTE_OFFSET..ESP_BYTE_OFFSET + ESP_BYTE_LENGTH].copy_from_slice(&fat);
    Ok(image)
}

/// Install Limine's BIOS boot code into partition 1 of `image_path` using a
/// pinned `limine` host tool. Returns the captured installer output.
pub fn install_limine_bios(image_path: &Path, limine_tool: &Path) -> Result<String, String> {
    if !image_path.is_file() {
        return Err(format!(
            "boot image {} does not exist",
            image_path.display()
        ));
    }
    if !limine_tool.is_file() {
        return Err(format!(
            "Limine host tool {} does not exist",
            limine_tool.display()
        ));
    }
    let output = Command::new(limine_tool)
        .arg("bios-install")
        .arg(image_path)
        .arg("1")
        .output()
        .map_err(|error| format!("failed to execute {}: {error}", limine_tool.display()))?;
    let mut text = String::new();
    text.push_str(&String::from_utf8_lossy(&output.stdout));
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    if !output.status.success() {
        return Err(format!(
            "limine bios-install failed with status {}:\n{text}",
            output.status
        ));
    }
    if !text.contains("installed successfully") {
        return Err(format!(
            "limine bios-install did not report success:\n{text}"
        ));
    }
    Ok(text)
}

/// Validated contents and metadata of a generated boot image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootImageInfo {
    /// Validated GPT layout.
    pub gpt: GptInfo,
    /// Files present in the ESP with their sizes.
    pub files: BTreeMap<String, usize>,
    /// Parsed kernel ELF metadata.
    pub kernel: KernelElfInfo,
    /// Whether BIOS boot code installation was verified.
    pub bios_installed: bool,
    /// Whether the UEFI PE loader validated successfully.
    pub uefi_loader_valid: bool,
}

/// Validate a complete generated image against the expected GPT layout,
/// Limine assets, configuration, kernel ELF, and mode-specific boot code.
pub fn validate_boot_image(
    image: &[u8],
    mode: ImageMode,
    expected_kernel: &[u8],
    assets: &LimineAssets,
) -> Result<BootImageInfo, String> {
    let gpt = validate_gpt(image)?;
    let fat_slice = image
        .get(ESP_BYTE_OFFSET..ESP_BYTE_OFFSET + ESP_BYTE_LENGTH)
        .ok_or_else(|| "ESP partition lies outside the image".to_string())?;
    let volume = FatVolume::parse(fat_slice)?;
    let files = volume.list_files()?;

    let mut expected_names: Vec<String> = vec![
        LIMINE_CONFIG_FILE.to_string(),
        KERNEL_FILE_NAME.to_string(),
        IMAGE_LICENSE_FILE.to_string(),
        IMAGE_THIRD_PARTY_FILE.to_string(),
    ];
    match mode {
        ImageMode::Bios => expected_names.push(LIMINE_BIOS_SYS_FILE.to_string()),
        ImageMode::Uefi => expected_names.push(format!("{EFI_BOOT_DIR}/BOOTX64.EFI")),
    }
    let actual_names: Vec<String> = files.keys().cloned().collect();
    let mut sorted_expected = expected_names.clone();
    sorted_expected.sort();
    if actual_names != sorted_expected {
        return Err(format!(
            "ESP file set mismatch: found {actual_names:?}, expected {sorted_expected:?}"
        ));
    }

    let config = volume.read_file(LIMINE_CONFIG_FILE)?;
    if config != AURALIS_CONFIG_TEXT.as_bytes() {
        return Err("limine.conf does not match the canonical Phase 4.5 configuration".into());
    }
    let config_text =
        std::str::from_utf8(&config).map_err(|_| "limine.conf is not valid UTF-8".to_string())?;
    validate_limine_config(config_text)
        .map_err(|error| format!("limine.conf validation failed: {error:?}"))?;

    let kernel = volume.read_file(KERNEL_FILE_NAME)?;
    if kernel != expected_kernel {
        return Err("KERNEL.ELF in the ESP does not match the built kernel ELF".into());
    }
    let kernel_info = validate_kernel_elf(&kernel)?;

    let license = volume.read_file(IMAGE_LICENSE_FILE)?;
    if license != assets.license {
        return Err("preserved Limine LICENSE in the ESP differs from the pinned asset".into());
    }
    let third_party = volume.read_file(IMAGE_THIRD_PARTY_FILE)?;
    if third_party != assets.third_party {
        return Err(
            "preserved Limine third-party notices in the ESP differ from the pinned asset".into(),
        );
    }

    let mut bios_installed = false;
    let mut uefi_loader_valid = false;
    match mode {
        ImageMode::Bios => {
            let staged = volume.read_file(LIMINE_BIOS_SYS_FILE)?;
            if staged != assets.limine_bios_sys {
                return Err("limine-bios.sys in the ESP differs from the pinned asset".into());
            }
            let mbr_magic = b"\xEB\x3C\x90LIMINE  ";
            if image.len() < 0x1AC || &image[0..mbr_magic.len()] != mbr_magic {
                return Err("Limine BIOS MBR boot code is not installed".into());
            }
            let stage2_location = read_u64(image, 0x1a4)?;
            let expected_offset = crate::gpt::BIOS_PARTITION_START_LBA as u64 * SECTOR_SIZE as u64;
            if stage2_location != expected_offset {
                return Err(format!(
                    "Limine BIOS stage 2 pointer {stage2_location:#x} does not match the BIOS partition offset {expected_offset:#x}"
                ));
            }
            let partition_one =
                &image[BIOS_PARTITION_BYTE_OFFSET..BIOS_PARTITION_BYTE_OFFSET + 4096];
            if partition_one.iter().all(|byte| *byte == 0) {
                return Err("BIOS boot partition contains no installed stage 2 code".into());
            }
            bios_installed = true;
        }
        ImageMode::Uefi => {
            let loader = volume.read_file(&format!("{EFI_BOOT_DIR}/BOOTX64.EFI"))?;
            if loader != assets.bootx64 {
                return Err("EFI/BOOT/BOOTX64.EFI differs from the pinned Limine loader".into());
            }
            validate_pe_x86_64(&loader)?;
            uefi_loader_valid = true;
        }
    }

    Ok(BootImageInfo {
        gpt,
        files,
        kernel: kernel_info,
        bios_installed,
        uefi_loader_valid,
    })
}

/// Read an entire image file and validate it.
pub fn validate_boot_image_file(
    path: &Path,
    mode: ImageMode,
    expected_kernel: &[u8],
    assets: &LimineAssets,
) -> Result<BootImageInfo, String> {
    let image = fs::read(path)
        .map_err(|error| format!("failed to read boot image {}: {error}", path.display()))?;
    validate_boot_image(&image, mode, expected_kernel, assets)
}
