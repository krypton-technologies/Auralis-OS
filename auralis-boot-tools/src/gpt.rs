//! Deterministic GPT disk layout and validation for Auralis boot images.
//!
//! The disk contains a 1 MiB BIOS boot partition (partition 1) and a 64 MiB
//! FAT32 EFI system partition (partition 2). All GUIDs, names, and metadata
//! are fixed so independently generated images are byte-for-byte identical.

use crate::crc32::crc32;

/// Logical sector size for all boot images.
pub const SECTOR_SIZE: usize = 512;
/// Total disk size in sectors (66.02 MiB): primary GPT + partitions + backup.
pub const DISK_TOTAL_SECTORS: u32 = 135_201;
/// First usable LBA (after primary GPT header and 128-entry table).
pub const FIRST_USABLE_LBA: u32 = 34;
/// Last usable LBA (before backup table and header).
pub const LAST_USABLE_LBA: u32 = DISK_TOTAL_SECTORS - 34;

/// Start LBA of the BIOS boot partition (1 MiB aligned).
pub const BIOS_PARTITION_START_LBA: u32 = 2048;
/// Size of the BIOS boot partition in sectors (1 MiB).
pub const BIOS_PARTITION_SECTORS: u32 = 2048;
/// End LBA of the BIOS boot partition (inclusive).
pub const BIOS_PARTITION_END_LBA: u32 = BIOS_PARTITION_START_LBA + BIOS_PARTITION_SECTORS - 1;

/// Start LBA of the EFI system partition (2 MiB aligned).
pub const ESP_START_LBA: u32 = 4096;
/// Size of the EFI system partition in sectors (64 MiB).
pub const ESP_SECTORS: u32 = 131_072;
/// End LBA of the EFI system partition (inclusive).
pub const ESP_END_LBA: u32 = ESP_START_LBA + ESP_SECTORS - 1;

/// Byte offset of partition 2 (ESP) within the disk image.
pub const ESP_BYTE_OFFSET: usize = ESP_START_LBA as usize * SECTOR_SIZE;
/// Byte length of partition 2.
pub const ESP_BYTE_LENGTH: usize = ESP_SECTORS as usize * SECTOR_SIZE;
/// Byte offset of partition 1 (BIOS boot).
pub const BIOS_PARTITION_BYTE_OFFSET: usize = BIOS_PARTITION_START_LBA as usize * SECTOR_SIZE;

/// GPT partition type GUID for a BIOS boot partition.
pub const BIOS_BOOT_TYPE_GUID: &str = "21686148-6449-6E6F-744E-656564454649";
/// GPT partition type GUID for an EFI system partition.
pub const ESP_TYPE_GUID: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
/// Deterministic disk GUID.
pub const DISK_GUID: &str = "41555241-4C49-5300-8000-000000000001";
/// Deterministic unique partition GUID for partition 1.
pub const BIOS_PARTITION_GUID: &str = "41555241-4C49-5300-8000-000000000101";
/// Deterministic unique partition GUID for partition 2.
pub const ESP_PARTITION_GUID: &str = "41555241-4C49-5300-8000-000000000102";

const ENTRY_COUNT: u32 = 128;
const ENTRY_SIZE: u32 = 128;
const ENTRY_SECTORS: u32 = (ENTRY_COUNT * ENTRY_SIZE) / SECTOR_SIZE as u32;
const HEADER_SIZE: u32 = 92;
const REVISION_1_0: u32 = 0x0001_0000;

/// Parse a textual GUID into its 16-byte on-disk (mixed-endian) form.
pub fn parse_guid(text: &str) -> Result<[u8; 16], String> {
    let groups: Vec<&str> = text.split('-').collect();
    if groups.len() != 5 {
        return Err(format!("GUID '{text}' does not have five groups"));
    }
    let parse_hex = |part: &str, expected: usize| -> Result<Vec<u8>, String> {
        if part.len() != expected {
            return Err(format!("GUID '{text}' has invalid group length"));
        }
        let mut bytes = Vec::with_capacity(expected / 2);
        let raw = part.as_bytes();
        for pair in raw.chunks_exact(2) {
            let high = (pair[0] as char)
                .to_digit(16)
                .ok_or_else(|| format!("GUID '{text}' has non-hex digit"))?;
            let low = (pair[1] as char)
                .to_digit(16)
                .ok_or_else(|| format!("GUID '{text}' has non-hex digit"))?;
            bytes.push(((high << 4) | low) as u8);
        }
        Ok(bytes)
    };
    let d1 = parse_hex(groups[0], 8)?;
    let d2 = parse_hex(groups[1], 4)?;
    let d3 = parse_hex(groups[2], 4)?;
    let d4 = parse_hex(groups[3], 4)?;
    let d5 = parse_hex(groups[4], 12)?;
    let mut out = [0u8; 16];
    // GUID time_low, time_mid, and time_hi_and_version are little-endian.
    out[0..4].copy_from_slice(&[d1[3], d1[2], d1[1], d1[0]]);
    out[4..6].copy_from_slice(&[d2[1], d2[0]]);
    out[6..8].copy_from_slice(&[d3[1], d3[0]]);
    out[8..10].copy_from_slice(&d4);
    out[10..16].copy_from_slice(&d5);
    Ok(out)
}

/// Format a 16-byte mixed-endian GUID for diagnostics.
pub fn format_guid(bytes: &[u8; 16]) -> String {
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        bytes[3], bytes[2], bytes[1], bytes[0],
        bytes[5], bytes[4],
        bytes[7], bytes[6],
        bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

/// A partition entry read from a validated GPT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GptPartition {
    /// Partition number (1-based).
    pub index: u32,
    /// Partition type GUID as stored on disk.
    pub type_guid: [u8; 16],
    /// Unique partition GUID as stored on disk.
    pub unique_guid: [u8; 16],
    /// First LBA (inclusive).
    pub start_lba: u64,
    /// Last LBA (inclusive).
    pub end_lba: u64,
    /// Attributes bitmask.
    pub attributes: u64,
    /// UTF-16LE decoded partition name.
    pub name: String,
}

/// Validated GPT contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GptInfo {
    /// Total device size in 512-byte sectors.
    pub total_sectors: u32,
    /// Disk GUID as stored on disk.
    pub disk_guid: [u8; 16],
    /// Partitions in table order.
    pub partitions: Vec<GptPartition>,
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn get_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

fn build_header(
    my_lba: u64,
    alternate_lba: u64,
    first_usable: u64,
    last_usable: u64,
    disk_guid: &[u8; 16],
    entry_lba: u64,
    entry_array_crc: u32,
) -> [u8; SECTOR_SIZE] {
    let mut header = [0u8; SECTOR_SIZE];
    header[0..8].copy_from_slice(b"EFI PART");
    put_u32(&mut header, 8, REVISION_1_0);
    put_u32(&mut header, 12, HEADER_SIZE);
    // CRC at 16..20 is computed with the field zeroed.
    put_u32(&mut header, 20, 0);
    put_u64(&mut header, 24, my_lba);
    put_u64(&mut header, 32, alternate_lba);
    put_u64(&mut header, 40, first_usable);
    put_u64(&mut header, 48, last_usable);
    header[56..72].copy_from_slice(disk_guid);
    put_u64(&mut header, 72, entry_lba);
    put_u32(&mut header, 80, ENTRY_COUNT);
    put_u32(&mut header, 84, ENTRY_SIZE);
    put_u32(&mut header, 88, entry_array_crc);
    let crc = crc32(&header[..HEADER_SIZE as usize]);
    put_u32(&mut header, 16, crc);
    header
}

fn encode_partition(
    type_guid: &[u8; 16],
    unique_guid: &[u8; 16],
    start_lba: u64,
    end_lba: u64,
    name: &str,
) -> [u8; ENTRY_SIZE as usize] {
    let mut entry = [0u8; ENTRY_SIZE as usize];
    entry[0..16].copy_from_slice(type_guid);
    entry[16..32].copy_from_slice(unique_guid);
    put_u64(&mut entry, 32, start_lba);
    put_u64(&mut entry, 40, end_lba);
    put_u64(&mut entry, 48, 0);
    for (index, unit) in name.encode_utf16().take(36).enumerate() {
        put_u16(&mut entry, 56 + index * 2, unit);
    }
    entry
}

/// Build the complete deterministic GPT structures at the start and end of
/// `image`, which must be exactly [`DISK_TOTAL_SECTORS`] sectors long.
pub fn write_gpt(image: &mut [u8]) -> Result<(), String> {
    let expected_len = DISK_TOTAL_SECTORS as usize * SECTOR_SIZE;
    if image.len() != expected_len {
        return Err(format!(
            "image length {} does not match expected {expected_len}",
            image.len()
        ));
    }

    // Protective MBR. The boot code area (bytes 0..440) is left zero here;
    // `limine bios-install` writes the BIOS stage 1 there for BIOS images.
    let mut mbr = [0u8; SECTOR_SIZE];
    // Deterministic disk signature in the MBR.
    mbr[440..444].copy_from_slice(&[0x41, 0x55, 0x52, 0x41]);
    // Protective partition entry starts at offset 446.
    mbr[446] = 0x00;
    mbr[447..450].copy_from_slice(&[0x00, 0x02, 0x00]);
    mbr[450] = 0xEE;
    mbr[451..454].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    put_u32(&mut mbr, 454, 1);
    put_u32(&mut mbr, 458, DISK_TOTAL_SECTORS - 1);
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    image[0..SECTOR_SIZE].copy_from_slice(&mbr);

    let bios_type = parse_guid(BIOS_BOOT_TYPE_GUID)?;
    let esp_type = parse_guid(ESP_TYPE_GUID)?;
    let bios_unique = parse_guid(BIOS_PARTITION_GUID)?;
    let esp_unique = parse_guid(ESP_PARTITION_GUID)?;
    let disk_guid = parse_guid(DISK_GUID)?;

    let mut entries = vec![0u8; ENTRY_COUNT as usize * ENTRY_SIZE as usize];
    let p1 = encode_partition(
        &bios_type,
        &bios_unique,
        BIOS_PARTITION_START_LBA as u64,
        BIOS_PARTITION_END_LBA as u64,
        "BIOS BOOT",
    );
    let p2 = encode_partition(
        &esp_type,
        &esp_unique,
        ESP_START_LBA as u64,
        ESP_END_LBA as u64,
        "AURALIS ESP",
    );
    entries[..ENTRY_SIZE as usize].copy_from_slice(&p1);
    entries[ENTRY_SIZE as usize..2 * ENTRY_SIZE as usize].copy_from_slice(&p2);
    let entries_crc = crc32(&entries);

    let primary = build_header(
        1,
        (DISK_TOTAL_SECTORS - 1) as u64,
        FIRST_USABLE_LBA as u64,
        LAST_USABLE_LBA as u64,
        &disk_guid,
        2,
        entries_crc,
    );
    let backup = build_header(
        (DISK_TOTAL_SECTORS - 1) as u64,
        1,
        FIRST_USABLE_LBA as u64,
        LAST_USABLE_LBA as u64,
        &disk_guid,
        (DISK_TOTAL_SECTORS - 1 - ENTRY_SECTORS) as u64,
        entries_crc,
    );

    image[SECTOR_SIZE..2 * SECTOR_SIZE].copy_from_slice(&primary);
    let entries_offset = 2 * SECTOR_SIZE;
    image[entries_offset..entries_offset + entries.len()].copy_from_slice(&entries);

    let backup_entries_lba = DISK_TOTAL_SECTORS - 1 - ENTRY_SECTORS;
    let backup_entries_offset = backup_entries_lba as usize * SECTOR_SIZE;
    image[backup_entries_offset..backup_entries_offset + entries.len()].copy_from_slice(&entries);
    let backup_header_offset = (DISK_TOTAL_SECTORS as usize - 1) * SECTOR_SIZE;
    image[backup_header_offset..backup_header_offset + SECTOR_SIZE].copy_from_slice(&backup);

    Ok(())
}

fn validate_header(
    header: &[u8],
    expected_my_lba: u64,
    expected_alternate_lba: u64,
    expected_entry_lba: u64,
) -> Result<(u32, [u8; 16]), String> {
    if header.len() < HEADER_SIZE as usize {
        return Err("GPT header truncated".into());
    }
    if &header[0..8] != b"EFI PART" {
        return Err("GPT header signature missing".into());
    }
    if get_u32(header, 8) != REVISION_1_0 {
        return Err("GPT revision is not 1.0".into());
    }
    let header_size = get_u32(header, 12);
    if header_size != HEADER_SIZE {
        return Err(format!("unexpected GPT header size {header_size}"));
    }
    let stored_crc = get_u32(header, 16);
    let mut copy = [0u8; HEADER_SIZE as usize];
    copy.copy_from_slice(&header[..HEADER_SIZE as usize]);
    copy[16..20].fill(0);
    if crc32(&copy) != stored_crc {
        return Err("GPT header CRC mismatch".into());
    }
    if get_u64(header, 24) != expected_my_lba {
        return Err("GPT my_lba mismatch".into());
    }
    if get_u64(header, 32) != expected_alternate_lba {
        return Err("GPT alternate_lba mismatch".into());
    }
    if get_u64(header, 40) != FIRST_USABLE_LBA as u64
        || get_u64(header, 48) != LAST_USABLE_LBA as u64
    {
        return Err("GPT usable LBA range mismatch".into());
    }
    if get_u64(header, 72) != expected_entry_lba {
        return Err("GPT partition entry LBA mismatch".into());
    }
    if get_u32(header, 80) != ENTRY_COUNT || get_u32(header, 84) != ENTRY_SIZE {
        return Err("GPT partition entry table dimensions mismatch".into());
    }
    let mut disk_guid = [0u8; 16];
    disk_guid.copy_from_slice(&header[56..72]);
    let entries_crc = get_u32(header, 88);
    Ok((entries_crc, disk_guid))
}

/// Validate the protective MBR, primary and backup GPT headers, both entry
/// arrays, and the expected Auralis partition layout.
pub fn validate_gpt(image: &[u8]) -> Result<GptInfo, String> {
    let expected_len = DISK_TOTAL_SECTORS as usize * SECTOR_SIZE;
    if image.len() != expected_len {
        return Err(format!(
            "image length {} does not match expected {expected_len}",
            image.len()
        ));
    }
    // Protective MBR checks.
    if image[510] != 0x55 || image[511] != 0xAA {
        return Err("protective MBR signature missing".into());
    }
    let mut has_protective = false;
    for index in 0..4 {
        let entry = 446 + index * 16;
        let kind = image[entry + 4];
        if kind == 0xEE {
            has_protective = true;
            let start = get_u32(image, entry + 8);
            let count = get_u32(image, entry + 12);
            if start != 1 || count != DISK_TOTAL_SECTORS - 1 {
                return Err("protective MBR entry range mismatch".into());
            }
            if image[entry] != 0x00 {
                return Err("protective MBR entry unexpectedly bootable".into());
            }
        }
    }
    if !has_protective {
        return Err("protective MBR entry type 0xEE missing".into());
    }

    let primary_offset = SECTOR_SIZE;
    let backup_offset = (DISK_TOTAL_SECTORS as usize - 1) * SECTOR_SIZE;
    let (primary_entries_crc, disk_guid) = validate_header(
        &image[primary_offset..primary_offset + SECTOR_SIZE],
        1,
        (DISK_TOTAL_SECTORS - 1) as u64,
        2,
    )?;
    let backup_entries_lba = (DISK_TOTAL_SECTORS - 1 - ENTRY_SECTORS) as u64;
    let (backup_entries_crc, backup_disk_guid) = validate_header(
        &image[backup_offset..backup_offset + SECTOR_SIZE],
        (DISK_TOTAL_SECTORS - 1) as u64,
        1,
        backup_entries_lba,
    )?;
    if disk_guid != backup_disk_guid {
        return Err("primary and backup GPT disk GUIDs differ".into());
    }
    if parse_guid(DISK_GUID)? != disk_guid {
        return Err("disk GUID does not match the deterministic Auralis GUID".into());
    }

    let entries_len = ENTRY_COUNT as usize * ENTRY_SIZE as usize;
    let primary_entries = &image[2 * SECTOR_SIZE..2 * SECTOR_SIZE + entries_len];
    let backup_entries = &image[backup_entries_lba as usize * SECTOR_SIZE
        ..backup_entries_lba as usize * SECTOR_SIZE + entries_len];
    if primary_entries != backup_entries {
        return Err("primary and backup GPT entry arrays differ".into());
    }
    if crc32(primary_entries) != primary_entries_crc
        || crc32(backup_entries) != backup_entries_crc
        || primary_entries_crc != backup_entries_crc
    {
        return Err("GPT partition entry array CRC mismatch".into());
    }

    let bios_type = parse_guid(BIOS_BOOT_TYPE_GUID)?;
    let esp_type = parse_guid(ESP_TYPE_GUID)?;
    let mut partitions = Vec::new();
    for index in 0..ENTRY_COUNT as usize {
        let entry =
            &primary_entries[index * ENTRY_SIZE as usize..(index + 1) * ENTRY_SIZE as usize];
        if entry[0..16].iter().all(|byte| *byte == 0) {
            continue;
        }
        let mut type_guid = [0u8; 16];
        type_guid.copy_from_slice(&entry[0..16]);
        let mut unique_guid = [0u8; 16];
        unique_guid.copy_from_slice(&entry[16..32]);
        let start_lba = get_u64(entry, 32);
        let end_lba = get_u64(entry, 40);
        let attributes = get_u64(entry, 48);
        let units: Vec<u16> = (0..36)
            .map(|slot| u16::from_le_bytes([entry[56 + slot * 2], entry[57 + slot * 2]]))
            .take_while(|unit| *unit != 0)
            .collect();
        let name = String::from_utf16(&units).map_err(|_| "invalid UTF-16 GPT partition name")?;
        if start_lba > end_lba
            || start_lba < FIRST_USABLE_LBA as u64
            || end_lba > LAST_USABLE_LBA as u64
        {
            return Err(format!("partition {} has invalid LBA range", index + 1));
        }
        partitions.push(GptPartition {
            index: index as u32 + 1,
            type_guid,
            unique_guid,
            start_lba,
            end_lba,
            attributes,
            name,
        });
    }
    if partitions.len() != 2 {
        return Err(format!(
            "expected exactly 2 GPT partitions, found {}",
            partitions.len()
        ));
    }
    for (position, partition) in partitions.iter().enumerate() {
        if partition.index as usize != position + 1 {
            return Err("GPT partition entries are not contiguous from partition 1".into());
        }
        if position + 1 < partitions.len() {
            if partition.end_lba >= partitions[position + 1].start_lba {
                return Err("GPT partitions overlap".into());
            }
        }
    }
    let p1 = &partitions[0];
    let p2 = &partitions[1];
    if p1.type_guid != bios_type {
        return Err("partition 1 is not the BIOS boot partition type".into());
    }
    if p1.start_lba != BIOS_PARTITION_START_LBA as u64
        || p1.end_lba != BIOS_PARTITION_END_LBA as u64
        || p1.name != "BIOS BOOT"
        || p1.unique_guid != parse_guid(BIOS_PARTITION_GUID)?
    {
        return Err("partition 1 layout does not match the deterministic BIOS boot layout".into());
    }
    if p2.type_guid != esp_type {
        return Err("partition 2 is not the EFI system partition type".into());
    }
    if p2.start_lba != ESP_START_LBA as u64
        || p2.end_lba != ESP_END_LBA as u64
        || p2.name != "AURALIS ESP"
        || p2.unique_guid != parse_guid(ESP_PARTITION_GUID)?
    {
        return Err("partition 2 layout does not match the deterministic ESP layout".into());
    }
    Ok(GptInfo {
        total_sectors: DISK_TOTAL_SECTORS,
        disk_guid,
        partitions,
    })
}
