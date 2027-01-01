//! Deterministic minimal FAT32 builder and read-back validator.
//!
//! The builder creates a valid FAT32 volume (>= 65,525 clusters) from an
//! in-memory file set, including long file name (LFN) entries for
//! `limine.conf` and `limine-bios.sys`. The parser validates on-disk
//! structures and reads files back so boot images can be verified end to end
//! without external mkfs/mtools dependencies.

use std::collections::BTreeMap;

/// Sector size used by the boot images and FAT32 volume.
pub const SECTOR_SIZE: usize = 512;
/// Minimum cluster count required by the FAT32 specification.
pub const FAT32_MIN_CLUSTERS: u32 = 65_525;
/// Fixed FAT date for reproducibility: 2026-01-01.
const FAT_DATE: u16 = ((2026 - 1980) << 9) | (1 << 5) | 1;
/// End-of-chain marker.
const FAT_EOC: u32 = 0x0FFF_FFFF;

/// A file to place in the boot filesystem. Paths use `/` separators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FatFile {
    /// Path relative to the filesystem root, for example `EFI/BOOT/BOOTX64.EFI`.
    pub path: String,
    /// File contents.
    pub data: Vec<u8>,
}

#[derive(Debug)]
struct Node {
    name: String,
    kind: Kind,
}

#[derive(Debug)]
enum Kind {
    Dir {
        cluster: u32,
        children: Vec<Node>,
    },
    File {
        data: Vec<u8>,
        start_cluster: u32,
        cluster_count: u32,
    },
}

#[derive(Clone, Copy)]
struct Geometry {
    reserved_sectors: u32,
    num_fats: u32,
    sectors_per_cluster: u32,
    fat_size: u32,
    data_start_sector: u32,
    cluster_count: u32,
    cluster_bytes: usize,
}

impl Geometry {
    fn compute(total_sectors: u32) -> Result<Self, String> {
        if total_sectors < 4_096 {
            return Err("FAT32 volume too small".into());
        }
        let reserved_sectors = 32u32;
        let num_fats = 2u32;
        let sectors_per_cluster = 1u32;
        let mut fat_size = 1u32;
        loop {
            if u64::from(reserved_sectors) + u64::from(fat_size) * 2 >= u64::from(total_sectors) {
                return Err("FAT32 volume geometry overflow".into());
            }
            let data_sectors = total_sectors - reserved_sectors - fat_size * num_fats;
            let clusters = data_sectors / sectors_per_cluster;
            let required = ((u64::from(clusters) + 2) * 4 + 511) / 512;
            if required > u64::from(u32::MAX) {
                return Err("FAT32 table too large".into());
            }
            let required = required as u32;
            if required <= fat_size {
                break;
            }
            fat_size = required;
        }
        let data_start_sector = reserved_sectors + fat_size * num_fats;
        let data_sectors = total_sectors - data_start_sector;
        let cluster_count = data_sectors / sectors_per_cluster;
        if cluster_count < FAT32_MIN_CLUSTERS {
            return Err(format!(
                "FAT32 volume has only {cluster_count} clusters (requires >= {FAT32_MIN_CLUSTERS})"
            ));
        }
        Ok(Self {
            reserved_sectors,
            num_fats,
            sectors_per_cluster,
            fat_size,
            data_start_sector,
            cluster_count,
            cluster_bytes: sectors_per_cluster as usize * SECTOR_SIZE,
        })
    }
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn insert_path(root: &mut Node, path: &str, data: Vec<u8>) -> Result<(), String> {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return Err("empty FAT path".into());
    }
    insert_parts(root, &parts, data)
}

fn insert_parts(node: &mut Node, parts: &[&str], data: Vec<u8>) -> Result<(), String> {
    let Kind::Dir { children, .. } = &mut node.kind else {
        return Err("FAT path component is not a directory".into());
    };
    if parts.len() == 1 {
        if children
            .iter()
            .any(|child| child.name.eq_ignore_ascii_case(parts[0]))
        {
            return Err(format!("duplicate FAT path entry '{}'", parts[0]));
        }
        children.push(Node {
            name: parts[0].to_string(),
            kind: Kind::File {
                data,
                start_cluster: 0,
                cluster_count: 0,
            },
        });
        return Ok(());
    }
    if let Some(child) = children
        .iter_mut()
        .find(|child| child.name.eq_ignore_ascii_case(parts[0]))
    {
        return insert_parts(child, &parts[1..], data);
    }
    children.push(Node {
        name: parts[0].to_string(),
        kind: Kind::Dir {
            cluster: 0,
            children: Vec::new(),
        },
    });
    let child = children.last_mut().expect("just pushed directory node");
    insert_parts(child, &parts[1..], data)
}

fn sort_tree(node: &mut Node) {
    if let Kind::Dir { children, .. } = &mut node.kind {
        for child in children.iter_mut() {
            sort_tree(child);
        }
        children.sort_by(|left, right| {
            left.name
                .to_ascii_uppercase()
                .cmp(&right.name.to_ascii_uppercase())
        });
    }
}

fn assign_dir_clusters(node: &mut Node, next_cluster: &mut u32) {
    let Kind::Dir { children, .. } = &mut node.kind else {
        return;
    };
    for child in children.iter_mut() {
        if let Kind::Dir { cluster, .. } = &mut child.kind {
            *cluster = *next_cluster;
            *next_cluster += 1;
        }
        assign_dir_clusters(child, next_cluster);
    }
}

fn assign_file_clusters(
    node: &mut Node,
    next_cluster: &mut u32,
    cluster_bytes: usize,
    max_clusters: u32,
) -> Result<(), String> {
    let Kind::Dir { children, .. } = &mut node.kind else {
        return Ok(());
    };
    for child in children.iter_mut() {
        match &mut child.kind {
            Kind::Dir { .. } => {
                assign_file_clusters(child, next_cluster, cluster_bytes, max_clusters)?;
            }
            Kind::File {
                data,
                start_cluster,
                cluster_count,
            } => {
                if data.is_empty() {
                    *start_cluster = 0;
                    *cluster_count = 0;
                } else {
                    let count = ((data.len() + cluster_bytes - 1) / cluster_bytes) as u32;
                    let end = next_cluster
                        .checked_add(count)
                        .ok_or_else(|| "FAT cluster allocation overflow".to_string())?;
                    if end > max_clusters + 2 {
                        return Err("FAT volume has insufficient clusters for files".into());
                    }
                    *start_cluster = *next_cluster;
                    *cluster_count = count;
                    *next_cluster = end;
                }
            }
        }
    }
    Ok(())
}

fn fill_chains(node: &Node, fat: &mut [u32]) {
    let Kind::Dir { children, .. } = &node.kind else {
        return;
    };
    for child in children {
        match &child.kind {
            Kind::Dir { cluster, .. } => {
                if *cluster < fat.len() as u32 {
                    fat[*cluster as usize] = FAT_EOC;
                }
                fill_chains(child, fat);
            }
            Kind::File {
                start_cluster,
                cluster_count,
                ..
            } => {
                for index in 0..*cluster_count {
                    let cluster = *start_cluster + index;
                    if (cluster as usize) < fat.len() {
                        fat[cluster as usize] = if index + 1 == *cluster_count {
                            FAT_EOC
                        } else {
                            cluster + 1
                        };
                    }
                }
            }
        }
    }
}

fn is_valid_short_char(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit() || b"!#$%&'()-@^_`{}~".contains(&byte)
}

fn short_candidate(name: &str) -> Option<[u8; 11]> {
    if name.is_empty() || name.starts_with('.') || name.contains(' ') {
        return None;
    }
    let mut parts = name.split('.');
    let base = parts.next()?;
    let ext = parts.next();
    if parts.next().is_some() {
        return None;
    }
    if base.is_empty() || base.len() > 8 {
        return None;
    }
    if let Some(ext) = ext {
        if ext.is_empty() || ext.len() > 3 {
            return None;
        }
    }
    let mut short = [b' '; 11];
    for (index, byte) in base.bytes().enumerate() {
        if !is_valid_short_char(byte) {
            return None;
        }
        short[index] = byte;
    }
    if let Some(ext) = ext {
        for (index, byte) in ext.bytes().enumerate() {
            if !is_valid_short_char(byte) {
                return None;
            }
            short[8 + index] = byte;
        }
    }
    Some(short)
}

fn sanitize_component(text: &str, max_len: usize) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        let upper = byte.to_ascii_uppercase();
        if is_valid_short_char(upper) {
            out.push(upper as char);
        }
        if out.len() == max_len {
            break;
        }
    }
    out
}

fn make_short_name(name: &str, used: &[[u8; 11]]) -> Result<([u8; 11], Option<String>), String> {
    if let Some(short) = short_candidate(name) {
        if !used.contains(&short) {
            return Ok((short, None));
        }
    }
    let mut parts = name.split('.');
    let base_raw = parts.next().unwrap_or(name);
    let ext_raw = parts.next_back().unwrap_or("");
    let base = sanitize_component(base_raw, 8);
    let base = if base.is_empty() {
        "FILE".to_string()
    } else {
        base
    };
    let ext = sanitize_component(ext_raw, 3);
    for seq in 1..=9999u32 {
        let suffix = format!("~{seq}");
        let keep = 8usize.saturating_sub(suffix.len());
        let mut candidate = [b' '; 11];
        let prefix = base.as_bytes();
        let take = prefix.len().min(keep);
        candidate[..take].copy_from_slice(&prefix[..take]);
        candidate[take..take + suffix.len()].copy_from_slice(suffix.as_bytes());
        for (index, byte) in ext.as_bytes().iter().enumerate() {
            candidate[8 + index] = *byte;
        }
        if !used.contains(&candidate) {
            return Ok((candidate, Some(name.to_string())));
        }
    }
    Err(format!("could not generate unique 8.3 alias for '{name}'"))
}

fn lfn_checksum(short: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &byte in short {
        sum = ((sum & 1) << 7).wrapping_add(sum >> 1).wrapping_add(byte);
    }
    sum
}

fn push_lfn_entries(out: &mut Vec<u8>, name: &str, short: &[u8; 11]) {
    let chars: Vec<u16> = name.encode_utf16().collect();
    if chars.is_empty() {
        return;
    }
    let checksum = lfn_checksum(short);
    let entry_count = (chars.len() + 12) / 13;
    for seq in (1..=entry_count).rev() {
        let mut entry = [0u8; 32];
        entry[0] = (seq as u8) | if seq == entry_count { 0x40 } else { 0 };
        entry[11] = 0x0F;
        entry[12] = 0;
        entry[13] = checksum;
        for slot in 0..13usize {
            let char_index = (seq - 1) * 13 + slot;
            let value = if char_index < chars.len() {
                chars[char_index]
            } else if char_index == chars.len() {
                0x0000
            } else {
                0xFFFF
            };
            let offset = match slot {
                0..=4 => 1 + slot * 2,
                5..=10 => 14 + (slot - 5) * 2,
                11..=12 => 28 + (slot - 11) * 2,
                _ => unreachable!(),
            };
            entry[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&entry);
    }
}

fn push_short_entry(out: &mut Vec<u8>, short: &[u8; 11], attr: u8, first_cluster: u32, size: u32) {
    let mut entry = [0u8; 32];
    entry[..11].copy_from_slice(short);
    entry[11] = attr;
    put_u16(&mut entry, 14, 0);
    put_u16(&mut entry, 16, FAT_DATE);
    put_u16(&mut entry, 18, FAT_DATE);
    put_u16(&mut entry, 20, (first_cluster >> 16) as u16);
    put_u16(&mut entry, 22, 0);
    put_u16(&mut entry, 24, FAT_DATE);
    put_u16(&mut entry, 26, (first_cluster & 0xFFFF) as u16);
    put_u32(&mut entry, 28, size);
    out.extend_from_slice(&entry);
}

fn render_directory(
    node: &Node,
    parent_cluster: u32,
    is_root: bool,
    cluster_bytes: usize,
) -> Result<Vec<u8>, String> {
    let Kind::Dir { cluster, children } = &node.kind else {
        return Err("render_directory called on a file".into());
    };
    let mut out = Vec::new();
    if !is_root {
        let mut dot = [b' '; 11];
        dot[0] = b'.';
        push_short_entry(&mut out, &dot, 0x10, *cluster, 0);
        let mut dotdot = [b' '; 11];
        dotdot[0] = b'.';
        dotdot[1] = b'.';
        push_short_entry(&mut out, &dotdot, 0x10, parent_cluster, 0);
    }
    let mut used: Vec<[u8; 11]> = Vec::new();
    for child in children {
        let (short, lfn) = make_short_name(&child.name, &used)?;
        used.push(short);
        if let Some(long) = lfn {
            push_lfn_entries(&mut out, &long, &short);
        }
        match &child.kind {
            Kind::Dir { cluster, .. } => {
                push_short_entry(&mut out, &short, 0x10, *cluster, 0);
            }
            Kind::File {
                data,
                start_cluster,
                ..
            } => {
                push_short_entry(
                    &mut out,
                    &short,
                    0x20,
                    *start_cluster,
                    u32::try_from(data.len()).map_err(|_| "FAT file larger than 4 GiB")?,
                );
            }
        }
    }
    if out.len() > cluster_bytes {
        return Err(format!(
            "FAT directory '{}' needs {} bytes, exceeding one {}-byte cluster",
            node.name,
            out.len(),
            cluster_bytes
        ));
    }
    out.resize(cluster_bytes, 0);
    Ok(out)
}

fn write_cluster(volume: &mut [u8], geometry: &Geometry, cluster: u32, data: &[u8]) {
    let sector = geometry.data_start_sector + (cluster - 2) * geometry.sectors_per_cluster;
    let offset = sector as usize * SECTOR_SIZE;
    volume[offset..offset + data.len()].copy_from_slice(data);
}

fn write_directory_tree(
    node: &Node,
    parent_cluster: u32,
    is_root: bool,
    volume: &mut [u8],
    geometry: &Geometry,
) -> Result<(), String> {
    let Kind::Dir { cluster, children } = &node.kind else {
        return Ok(());
    };
    let data = render_directory(node, parent_cluster, is_root, geometry.cluster_bytes)?;
    write_cluster(volume, geometry, *cluster, &data);
    for child in children {
        if let Kind::Dir { .. } = &child.kind {
            write_directory_tree(child, *cluster, false, volume, geometry)?;
        }
    }
    Ok(())
}

/// Build a deterministic FAT32 volume image.
pub fn build_fat32_volume(
    total_sectors: u32,
    hidden_sectors: u32,
    volume_id: u32,
    files: &[FatFile],
) -> Result<Vec<u8>, String> {
    let geometry = Geometry::compute(total_sectors)?;
    let mut root = Node {
        name: String::new(),
        kind: Kind::Dir {
            cluster: 2,
            children: Vec::new(),
        },
    };
    for file in files {
        insert_path(&mut root, &file.path, file.data.clone())?;
    }
    sort_tree(&mut root);

    let mut next_cluster = 3u32;
    assign_dir_clusters(&mut root, &mut next_cluster);
    assign_file_clusters(
        &mut root,
        &mut next_cluster,
        geometry.cluster_bytes,
        geometry.cluster_count,
    )?;
    if next_cluster > geometry.cluster_count + 2 {
        return Err(format!(
            "FAT volume exhausted: required up to cluster {}, capacity {}",
            next_cluster - 1,
            geometry.cluster_count + 1
        ));
    }
    let allocated_clusters = next_cluster - 2;

    let total_bytes = total_sectors as usize * SECTOR_SIZE;
    let mut volume = vec![0u8; total_bytes];

    // Boot sector.
    let mut boot = [0u8; SECTOR_SIZE];
    boot[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    boot[3..11].copy_from_slice(b"AURALIS ");
    put_u16(&mut boot, 11, SECTOR_SIZE as u16);
    boot[13] = geometry.sectors_per_cluster as u8;
    put_u16(&mut boot, 14, geometry.reserved_sectors as u16);
    boot[16] = geometry.num_fats as u8;
    put_u16(&mut boot, 17, 0);
    put_u16(&mut boot, 19, 0);
    boot[21] = 0xF8;
    put_u16(&mut boot, 22, 0);
    put_u16(&mut boot, 24, 63);
    put_u16(&mut boot, 26, 255);
    put_u32(&mut boot, 28, hidden_sectors);
    put_u32(&mut boot, 32, total_sectors);
    put_u32(&mut boot, 36, geometry.fat_size);
    put_u16(&mut boot, 40, 0);
    put_u16(&mut boot, 42, 0);
    put_u32(&mut boot, 44, 2);
    put_u16(&mut boot, 48, 1);
    put_u16(&mut boot, 50, 6);
    boot[64] = 0x80;
    boot[65] = 0;
    boot[66] = 0x29;
    put_u32(&mut boot, 67, volume_id);
    boot[71..82].copy_from_slice(b"AURALIS    ");
    boot[82..90].copy_from_slice(b"FAT32   ");
    boot[510] = 0x55;
    boot[511] = 0xAA;

    let mut fsinfo = [0u8; SECTOR_SIZE];
    put_u32(&mut fsinfo, 0, 0x4161_5252);
    put_u32(&mut fsinfo, 484, 0x6141_7272);
    put_u32(
        &mut fsinfo,
        488,
        geometry.cluster_count.saturating_sub(allocated_clusters),
    );
    put_u32(&mut fsinfo, 492, next_cluster);
    put_u32(&mut fsinfo, 508, 0xAA55_0000);

    volume[0..SECTOR_SIZE].copy_from_slice(&boot);
    volume[SECTOR_SIZE..2 * SECTOR_SIZE].copy_from_slice(&fsinfo);
    volume[6 * SECTOR_SIZE..7 * SECTOR_SIZE].copy_from_slice(&boot);
    volume[7 * SECTOR_SIZE..8 * SECTOR_SIZE].copy_from_slice(&fsinfo);

    let mut fat = vec![0u32; geometry.cluster_count as usize + 2];
    fat[0] = 0x0FFF_FFF8;
    fat[1] = FAT_EOC;
    // The root directory is stored in cluster 2 and occupies a one-cluster
    // chain of its own; `fill_chains` only visits children of the root node.
    fat[2] = FAT_EOC;
    fill_chains(&root, &mut fat);
    let fat_bytes = geometry.fat_size as usize * SECTOR_SIZE;
    for copy in 0..geometry.num_fats {
        let start = (geometry.reserved_sectors + copy * geometry.fat_size) as usize * SECTOR_SIZE;
        for (index, entry) in fat.iter().enumerate() {
            let offset = start + index * 4;
            volume[offset..offset + 4].copy_from_slice(&entry.to_le_bytes());
        }
        debug_assert!(fat.len() * 4 <= fat_bytes);
    }

    write_directory_tree(&root, 0, true, &mut volume, &geometry)?;

    for node in collect_file_nodes(&root) {
        if let Kind::File {
            data,
            start_cluster,
            ..
        } = &node.kind
        {
            let mut written = 0usize;
            let mut cluster = *start_cluster;
            while written < data.len() {
                let chunk_len = (data.len() - written).min(geometry.cluster_bytes);
                write_cluster(
                    &mut volume,
                    &geometry,
                    cluster,
                    &data[written..written + chunk_len],
                );
                written += chunk_len;
                if written < data.len() {
                    cluster += 1;
                }
            }
        }
    }

    Ok(volume)
}

fn collect_file_nodes(node: &Node) -> Vec<&Node> {
    let mut files = Vec::new();
    if let Kind::Dir { children, .. } = &node.kind {
        for child in children {
            match &child.kind {
                Kind::Dir { .. } => files.extend(collect_file_nodes(child)),
                Kind::File { .. } => files.push(child),
            }
        }
    }
    files
}

/// Parsed, validated view of a FAT32 volume embedded at the start of a slice.
pub struct FatVolume<'a> {
    data: &'a [u8],
    geometry: Geometry,
    root_cluster: u32,
}

/// Directory entry information read back from a FAT32 volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FatDirEntry {
    /// Long name when present, otherwise the decoded 8.3 short name.
    pub name: String,
    /// Decoded 8.3 short name.
    pub short_name: String,
    /// Raw attribute byte.
    pub attr: u8,
    /// First cluster (0 for empty files/directories).
    pub first_cluster: u32,
    /// File size in bytes.
    pub size: u32,
}

impl<'a> FatVolume<'a> {
    /// Parse and validate FAT32 BPB, FAT copies, and root cluster bounds.
    pub fn parse(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < SECTOR_SIZE * 8 {
            return Err("FAT32 volume too small".into());
        }
        if data[510] != 0x55 || data[511] != 0xAA {
            return Err("FAT32 boot signature missing".into());
        }
        let bytes_per_sector = u16::from_le_bytes([data[11], data[12]]) as u32;
        if bytes_per_sector != SECTOR_SIZE as u32 {
            return Err(format!(
                "unsupported FAT bytes per sector {bytes_per_sector}"
            ));
        }
        let sectors_per_cluster = data[13] as u32;
        if sectors_per_cluster == 0
            || !sectors_per_cluster.is_power_of_two()
            || sectors_per_cluster > 128
        {
            return Err(format!(
                "invalid FAT sectors per cluster {sectors_per_cluster}"
            ));
        }
        let reserved_sectors = u16::from_le_bytes([data[14], data[15]]) as u32;
        let num_fats = data[16] as u32;
        let root_entries = u16::from_le_bytes([data[17], data[18]]);
        let total16 = u16::from_le_bytes([data[19], data[20]]);
        let fat16 = u16::from_le_bytes([data[22], data[23]]);
        let total32 = u32::from_le_bytes([data[32], data[33], data[34], data[35]]);
        let fat32 = u32::from_le_bytes([data[36], data[37], data[38], data[39]]);
        let root_cluster = u32::from_le_bytes([data[44], data[45], data[46], data[47]]);
        if reserved_sectors < 1 || num_fats == 0 || root_entries != 0 || total16 != 0 || fat16 != 0
        {
            return Err("not a valid FAT32 BPB".into());
        }
        let total_sectors = total32;
        if total_sectors == 0 || fat32 == 0 {
            return Err("FAT32 geometry fields are zero".into());
        }
        if data[82..90] != *b"FAT32   " {
            return Err("FAT32 filesystem type string mismatch".into());
        }
        let geometry = Geometry {
            reserved_sectors,
            num_fats,
            sectors_per_cluster,
            fat_size: fat32,
            data_start_sector: reserved_sectors + fat32 * num_fats,
            cluster_count: 0,
            cluster_bytes: sectors_per_cluster as usize * SECTOR_SIZE,
        };
        if geometry.data_start_sector >= total_sectors {
            return Err("FAT32 data region beyond volume end".into());
        }
        let data_sectors = total_sectors - geometry.data_start_sector;
        let cluster_count = data_sectors / sectors_per_cluster;
        if cluster_count < FAT32_MIN_CLUSTERS {
            return Err(format!(
                "FAT32 cluster count {cluster_count} below minimum {FAT32_MIN_CLUSTERS}"
            ));
        }
        let geometry = Geometry {
            cluster_count,
            ..geometry
        };
        if root_cluster < 2 || root_cluster >= cluster_count + 2 {
            return Err("FAT32 root cluster out of range".into());
        }
        if data.len() < total_sectors as usize * SECTOR_SIZE {
            return Err("FAT32 volume truncated".into());
        }
        let volume = Self {
            data,
            geometry,
            root_cluster,
        };
        // Validate FAT copies and markers.
        let fat_bytes = volume.fat_size_bytes();
        if volume.fat_offset(0) + fat_bytes * volume.geometry.num_fats as usize > data.len() {
            return Err("FAT32 table exceeds volume".into());
        }
        let first_fat = &data[volume.fat_offset(0)..volume.fat_offset(0) + fat_bytes];
        for copy in 1..volume.geometry.num_fats {
            let other = &data[volume.fat_offset(copy)..volume.fat_offset(copy) + fat_bytes];
            if first_fat != other {
                return Err("FAT32 FAT copies differ".into());
            }
        }
        if volume.fat_entry(0) & 0x0FFF_FFF8 != 0x0FFF_FFF8 {
            return Err("FAT32 media descriptor marker invalid".into());
        }
        if volume.fat_entry(1) & 0x0FFF_FFF8 != 0x0FFF_FFF8 {
            return Err("FAT32 clean/eoc marker invalid".into());
        }
        Ok(volume)
    }

    fn fat_offset(&self, copy: u32) -> usize {
        (self.geometry.reserved_sectors + copy * self.geometry.fat_size) as usize * SECTOR_SIZE
    }

    fn fat_size_bytes(&self) -> usize {
        self.geometry.fat_size as usize * SECTOR_SIZE
    }

    /// Number of data clusters in the volume.
    pub fn cluster_count(&self) -> u32 {
        self.geometry.cluster_count
    }

    /// Cluster size in bytes.
    pub fn cluster_bytes(&self) -> usize {
        self.geometry.cluster_bytes
    }

    /// Raw FAT entry (low 28 bits).
    pub fn fat_entry(&self, cluster: u32) -> u32 {
        if cluster as usize >= self.geometry.cluster_count as usize + 2 {
            return 0;
        }
        let offset = self.fat_offset(0) + cluster as usize * 4;
        if offset + 4 > self.data.len() {
            return 0;
        }
        u32::from_le_bytes([
            self.data[offset],
            self.data[offset + 1],
            self.data[offset + 2],
            self.data[offset + 3],
        ]) & 0x0FFF_FFFF
    }

    fn cluster_slice(&self, cluster: u32) -> Result<&'a [u8], String> {
        if cluster < 2 || cluster >= self.geometry.cluster_count + 2 {
            return Err(format!("cluster {cluster} out of range"));
        }
        let sector =
            self.geometry.data_start_sector + (cluster - 2) * self.geometry.sectors_per_cluster;
        let offset = sector as usize * SECTOR_SIZE;
        let end = offset + self.geometry.cluster_bytes;
        if end > self.data.len() {
            return Err("FAT cluster data exceeds volume".into());
        }
        Ok(&self.data[offset..end])
    }

    fn read_chain(&self, start: u32) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut cluster = start;
        let mut steps = 0u32;
        loop {
            if cluster < 2 || cluster >= self.geometry.cluster_count + 2 {
                return Err(format!("FAT chain references invalid cluster {cluster}"));
            }
            out.extend_from_slice(self.cluster_slice(cluster)?);
            steps += 1;
            if steps > self.geometry.cluster_count {
                return Err("FAT chain loop detected".into());
            }
            let next = self.fat_entry(cluster) & 0x0FFF_FFFF;
            if next >= 0x0FFF_FFF8 {
                break;
            }
            if next < 2 || next >= self.geometry.cluster_count + 2 {
                return Err(format!("FAT chain link {next} invalid"));
            }
            cluster = next;
        }
        Ok(out)
    }

    fn entries_of(&self, dir_cluster: u32) -> Result<Vec<FatDirEntry>, String> {
        let raw = self.read_chain(dir_cluster)?;
        let mut entries = Vec::new();
        // (sequence number, checksum, UTF-16 characters)
        let mut lfn_chunks: Vec<(u8, u8, Vec<u16>)> = Vec::new();
        for chunk in raw.chunks_exact(32) {
            if chunk[0] == 0x00 {
                break;
            }
            if chunk[0] == 0xE5 {
                lfn_chunks.clear();
                continue;
            }
            let attr = chunk[11];
            if attr == 0x0F {
                let seq = chunk[0] & 0x1F;
                if seq == 0 || chunk[12] != 0 || chunk[26] != 0 || chunk[27] != 0 {
                    return Err("malformed LFN directory entry".into());
                }
                let mut chars = Vec::with_capacity(13);
                let mut read_char = |offset: usize| {
                    chars.push(u16::from_le_bytes([chunk[offset], chunk[offset + 1]]));
                };
                for slot in 0..5 {
                    read_char(1 + slot * 2);
                }
                for slot in 0..6 {
                    read_char(14 + slot * 2);
                }
                for slot in 0..2 {
                    read_char(28 + slot * 2);
                }
                lfn_chunks.push((seq, chunk[13], chars));
                continue;
            }
            if attr & 0x08 != 0 {
                // Volume label.
                lfn_chunks.clear();
                continue;
            }
            let mut short = [0u8; 11];
            short.copy_from_slice(&chunk[0..11]);
            let short_name = decode_short_name(&short);
            let name = if lfn_chunks.is_empty() {
                short_name.clone()
            } else {
                let checksum = lfn_checksum(&short);
                if lfn_chunks.iter().any(|(_, stored, _)| *stored != checksum) {
                    return Err(format!("LFN checksum mismatch for {short_name}"));
                }
                let max_seq = lfn_chunks.iter().map(|(seq, _, _)| *seq).max().unwrap_or(0);
                let last_entry = lfn_chunks
                    .iter()
                    .find(|(seq, _, _)| *seq == max_seq)
                    .ok_or_else(|| "missing LFN sequence entry".to_string())?;
                if last_entry.0 != max_seq {
                    return Err("invalid LFN sequence".into());
                }
                let mut units = Vec::new();
                for seq in 1..=max_seq {
                    let (_, _, chars) = lfn_chunks
                        .iter()
                        .find(|(entry_seq, _, _)| *entry_seq == seq)
                        .ok_or_else(|| "missing LFN sequence entry".to_string())?;
                    for &unit in chars {
                        if unit == 0x0000 {
                            break;
                        }
                        if unit != 0xFFFF {
                            units.push(unit);
                        }
                    }
                }
                let text = String::from_utf16(&units)
                    .map_err(|_| "invalid UTF-16 in LFN entry".to_string())?;
                if text.is_empty() {
                    return Err("empty LFN name".into());
                }
                text
            };
            lfn_chunks.clear();
            let first_cluster = (u32::from(u16::from_le_bytes([chunk[20], chunk[21]])) << 16)
                | u32::from(u16::from_le_bytes([chunk[26], chunk[27]]));
            let size = u32::from_le_bytes([chunk[28], chunk[29], chunk[30], chunk[31]]);
            entries.push(FatDirEntry {
                name,
                short_name,
                attr,
                first_cluster,
                size,
            });
        }
        Ok(entries)
    }

    fn resolve(&self, path: &str) -> Result<FatDirEntry, String> {
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        if parts.is_empty() {
            return Err("empty path".into());
        }
        let mut dir_cluster = self.root_cluster;
        for (index, part) in parts.iter().enumerate() {
            let entries = self.entries_of(dir_cluster)?;
            let entry = entries
                .iter()
                .find(|entry| entry.name == *part)
                .or_else(|| {
                    entries
                        .iter()
                        .find(|entry| entry.name.eq_ignore_ascii_case(part))
                })
                .ok_or_else(|| format!("FAT entry '{path}' not found (at '{part}')"))?;
            let is_dir = entry.attr & 0x10 != 0;
            let is_last = index + 1 == parts.len();
            if is_last {
                if is_dir {
                    return Err(format!("'{path}' is a directory"));
                }
                return Ok(entry.clone());
            }
            if !is_dir {
                return Err(format!("'{part}' in '{path}' is not a directory"));
            }
            if entry.first_cluster == 0 {
                return Err(format!("directory '{part}' has no cluster"));
            }
            dir_cluster = entry.first_cluster;
        }
        unreachable!()
    }

    /// Read a file by path.
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        let entry = self.resolve(path)?;
        if entry.size == 0 {
            return Ok(Vec::new());
        }
        if entry.first_cluster < 2 {
            return Err(format!("file '{path}' has invalid first cluster"));
        }
        let mut bytes = self.read_chain(entry.first_cluster)?;
        let size = entry.size as usize;
        if bytes.len() < size {
            return Err(format!(
                "file '{path}' chain shorter ({}) than declared size {size}",
                bytes.len()
            ));
        }
        bytes.truncate(size);
        Ok(bytes)
    }

    /// List all files recursively as `path -> size`.
    pub fn list_files(&self) -> Result<BTreeMap<String, usize>, String> {
        let mut out = BTreeMap::new();
        self.walk_dir(self.root_cluster, "", &mut out)?;
        Ok(out)
    }

    fn walk_dir(
        &self,
        dir_cluster: u32,
        prefix: &str,
        out: &mut BTreeMap<String, usize>,
    ) -> Result<(), String> {
        for entry in self.entries_of(dir_cluster)? {
            if entry.name == "." || entry.name == ".." {
                continue;
            }
            let path = if prefix.is_empty() {
                entry.name.clone()
            } else {
                format!("{prefix}/{}", entry.name)
            };
            if entry.attr & 0x10 != 0 {
                self.walk_dir(entry.first_cluster, &path, out)?;
            } else {
                out.insert(path, entry.size as usize);
            }
        }
        Ok(())
    }
}

fn decode_short_name(short: &[u8; 11]) -> String {
    let base = String::from_utf8_lossy(&short[..8]).trim_end().to_string();
    let ext = String::from_utf8_lossy(&short[8..11])
        .trim_end()
        .to_string();
    if ext.is_empty() {
        base
    } else {
        format!("{base}.{ext}")
    }
}
