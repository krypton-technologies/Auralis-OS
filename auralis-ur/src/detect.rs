//! Content-based application format detection.
//!
//! Detection is two-stage:
//!
//! 1. A format signature is matched using magic bytes at a defined offset.
//! 2. The structure reachable from that signature is validated (header sizes,
//!    table bounds, load commands, archive records, ...).
//!
//! File names and extensions are never consulted. A successful detection means
//! the bytes conform to the structural rules checked here. It does **not** mean
//! the application can be executed on Auralis OS, nor that the file is safe.
//! Execution capability is reported separately by the runtime registry.
//!
//! Inputs that carry a recognized signature but fail structural validation are
//! reported as [`DetectionOutcome::Malformed`] and are never treated as
//! detected. Inputs without a recognized signature are [`DetectionOutcome::Unknown`].

use core::fmt;

/// Maximum number of architecture entries accepted in a fat Mach-O container.
const MAX_FAT_ARCHES: u32 = 32;

/// Concrete application or container format identified by detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FormatId {
    /// Windows PE32 executable or DLL (32-bit optional header).
    Pe32,
    /// Windows PE32+ executable or DLL (64-bit optional header).
    Pe32Plus,
    /// 32-bit ELF file (Linux/BSD ecosystem).
    Elf32,
    /// 64-bit ELF file (Linux/BSD ecosystem).
    Elf64,
    /// 32-bit thin Mach-O file (macOS ecosystem).
    MachO32,
    /// 64-bit thin Mach-O file (macOS ecosystem).
    MachO64,
    /// Universal/fat Mach-O container with multiple architecture slices.
    MachOFat,
    /// Android package: a valid ZIP containing a root `AndroidManifest.xml`.
    Apk,
    /// Android APK set: a valid ZIP with `toc.pb` and embedded `.apk` entries.
    ApkSet,
    /// XAPK container: a valid ZIP with `manifest.json` and embedded `.apk` entries.
    Xapk,
    /// AppImage: an ELF image carrying the AppImage type marker in `EI_PAD`.
    AppImage,
    /// Debian package: a validated `ar` archive with `debian-binary` 2.0.
    Deb,
    /// RPM package: a validated lead and header.
    Rpm,
    /// XAR archive (used by macOS installer packages).
    Xar,
    /// UDIF disk image (macOS `.dmg`), recognized by its trailing `koly` trailer.
    Dmg,
    /// OLE Compound File Binary container (for example MSI installers).
    Cfb,
    /// A structurally valid ZIP archive that is not an Android package.
    Zip,
}

impl FormatId {
    /// Stable lowercase name suitable for logs and UI.
    pub const fn as_str(self) -> &'static str {
        match self {
            FormatId::Pe32 => "pe32",
            FormatId::Pe32Plus => "pe32plus",
            FormatId::Elf32 => "elf32",
            FormatId::Elf64 => "elf64",
            FormatId::MachO32 => "macho32",
            FormatId::MachO64 => "macho64",
            FormatId::MachOFat => "machofat",
            FormatId::Apk => "apk",
            FormatId::ApkSet => "apkset",
            FormatId::Xapk => "xapk",
            FormatId::AppImage => "appimage",
            FormatId::Deb => "deb",
            FormatId::Rpm => "rpm",
            FormatId::Xar => "xar",
            FormatId::Dmg => "dmg",
            FormatId::Cfb => "cfb",
            FormatId::Zip => "zip",
        }
    }

    /// Ecosystem this format belongs to.
    pub const fn ecosystem(self) -> Ecosystem {
        match self {
            FormatId::Pe32 | FormatId::Pe32Plus => Ecosystem::Windows,
            FormatId::MachO32 | FormatId::MachO64 | FormatId::MachOFat
            | FormatId::Xar | FormatId::Dmg => Ecosystem::MacOs,
            FormatId::Apk | FormatId::ApkSet | FormatId::Xapk => Ecosystem::Android,
            FormatId::Elf32 | FormatId::Elf64 | FormatId::AppImage
            | FormatId::Deb | FormatId::Rpm => Ecosystem::Linux,
            FormatId::Cfb | FormatId::Zip => Ecosystem::Generic,
        }
    }
}

impl fmt::Display for FormatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Ecosystem a format originates from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ecosystem {
    Windows,
    MacOs,
    Android,
    Linux,
    Generic,
}

/// CPU architecture identified from format headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Architecture {
    X86,
    X86_64,
    Arm,
    Aarch64,
    /// 64-bit ARM with 32-bit pointers (Mach-O `CPU_TYPE_ARM64_32`).
    Arm64_32,
    RiscV32,
    RiscV64,
    Mips,
    Mips64,
    PowerPc,
    PowerPc64,
    S390x,
    Sparc,
    Sparc64,
    Ia64,
    /// A machine value was present but is not mapped to a known architecture.
    Unknown,
}

impl Architecture {
    /// Stable lowercase name suitable for logs and UI.
    pub const fn as_str(self) -> &'static str {
        match self {
            Architecture::X86 => "x86",
            Architecture::X86_64 => "x86_64",
            Architecture::Arm => "arm",
            Architecture::Aarch64 => "aarch64",
            Architecture::Arm64_32 => "arm64_32",
            Architecture::RiscV32 => "riscv32",
            Architecture::RiscV64 => "riscv64",
            Architecture::Mips => "mips",
            Architecture::Mips64 => "mips64",
            Architecture::PowerPc => "powerpc",
            Architecture::PowerPc64 => "powerpc64",
            Architecture::S390x => "s390x",
            Architecture::Sparc => "sparc",
            Architecture::Sparc64 => "sparc64",
            Architecture::Ia64 => "ia64",
            Architecture::Unknown => "unknown",
        }
    }
}

impl fmt::Display for Architecture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structural role of the detected payload.
///
/// `Executable` describes the *file format* only. It does not mean Auralis OS
/// can run the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryKind {
    /// An executable image in its native format (for example PE `.exe` or ELF `ET_EXEC`).
    Executable,
    /// A loadable library (PE DLL, Mach-O dylib/bundle, ELF shared object).
    DynamicLibrary,
    /// A relocatable/object file rather than a runnable image.
    Object,
    /// An installable/application package (APK, deb, rpm, dmg, ...).
    Package,
    /// A generic container that is not itself an application package.
    Container,
    /// Role could not be determined from the headers.
    Unknown,
}

/// Meaning of the numeric entry point address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryPointKind {
    /// PE `AddressOfEntryPoint`: a relative virtual address (RVA).
    PeRva,
    /// ELF `e_entry`: a virtual address in the loader's address space.
    ElfVirtualAddress,
    /// Mach-O `LC_MAIN.entryoff`: file offset relative to the `__TEXT` segment.
    MachOEntryOffset,
}

/// Entry point value together with the format-specific meaning of the number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryPoint {
    pub value: u64,
    pub kind: EntryPointKind,
}

/// Metadata extracted from a successfully validated format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectionResult {
    /// The validated format identifier.
    pub format: FormatId,
    /// CPU architecture when it can be determined from the headers.
    pub architecture: Option<Architecture>,
    /// Raw architecture/machine value from the format header, for diagnostics.
    pub machine_raw: Option<u32>,
    /// Entry point when the format exposes one (zero/absent entries are omitted).
    pub entry_point: Option<EntryPoint>,
    /// Structural role of the payload.
    pub kind: BinaryKind,
    /// Number of entries in a container/archive when applicable
    /// (ZIP entries, fat Mach-O slices, ar members, RPM index entries).
    pub container_entries: Option<u32>,
}

/// Broad format family used to describe malformed inputs before the exact
/// variant (32/64-bit, etc.) could be established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatFamily {
    Pe,
    Elf,
    MachO,
    Zip,
    Ar,
    Deb,
    Rpm,
    Cfb,
    Xar,
    Dmg,
}

/// Reason a recognized signature failed structural validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MalformedReason {
    /// The file ended before required headers or tables were complete.
    Truncated,
    /// A header field had an invalid or inconsistent value.
    InvalidHeader,
    /// A declared offset/length pointed outside the file.
    OutOfBounds,
    /// A PE section table was empty or malformed.
    InvalidSectionTable,
    /// A Mach-O load command table was malformed.
    InvalidLoadCommands,
    /// ZIP central directory or EOCD records were malformed.
    InvalidZipStructure,
    /// The file is a structurally valid use of an unsupported variant
    /// (for example ZIP64 or multi-disk archives).
    UnsupportedVariant,
}

/// Details about a file that matched a signature but was safely rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed {
    pub family: FormatFamily,
    pub reason: MalformedReason,
}

/// Result of content-based detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectionOutcome {
    /// A signature matched and structural validation passed.
    Detected(DetectionResult),
    /// A signature matched but the structure is invalid; must not be treated
    /// as an executable/package of that format.
    Malformed(Malformed),
    /// No known signature matched.
    Unknown,
}

impl DetectionOutcome {
    /// Returns the detection result only when the file was structurally valid.
    pub const fn detected(self) -> Option<DetectionResult> {
        match self {
            DetectionOutcome::Detected(result) => Some(result),
            _ => None,
        }
    }

    /// True when a signature matched but structural validation failed.
    pub const fn is_malformed(self) -> bool {
        matches!(self, DetectionOutcome::Malformed(_))
    }

    /// True when no known signature matched.
    pub const fn is_unknown(self) -> bool {
        matches!(self, DetectionOutcome::Unknown)
    }
}

/// Detect the format of an application or package from its raw bytes.
///
/// This function performs no I/O and never executes the input. See the module
/// documentation for what a successful detection does and does not mean.
pub fn detect(bytes: &[u8]) -> DetectionOutcome {
    if bytes.starts_with(b"MZ") {
        return detect_pe(bytes);
    }
    if bytes.starts_with(b"\x7fELF") {
        return detect_elf(bytes);
    }
    if let Some(outcome) = detect_macho(bytes) {
        return outcome;
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return detect_zip(bytes);
    }
    if bytes.starts_with(b"!<arch>\n") {
        return detect_ar(bytes);
    }
    if bytes.starts_with(&[0xED, 0xAB, 0xEE, 0xDB]) {
        return detect_rpm(bytes);
    }
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return detect_cfb(bytes);
    }
    if bytes.starts_with(b"xar!") {
        return detect_xar(bytes);
    }
    if let Some(outcome) = detect_dmg(bytes) {
        return outcome;
    }
    DetectionOutcome::Unknown
}

fn malformed(family: FormatFamily, reason: MalformedReason) -> DetectionOutcome {
    DetectionOutcome::Malformed(Malformed { family, reason })
}

fn detect_result(
    format: FormatId,
    architecture: Option<Architecture>,
    machine_raw: Option<u32>,
    entry_point: Option<EntryPoint>,
    kind: BinaryKind,
    container_entries: Option<u32>,
) -> DetectionOutcome {
    DetectionOutcome::Detected(DetectionResult {
        format,
        architecture,
        machine_raw,
        entry_point,
        kind,
        container_entries,
    })
}

fn mapped_architecture(architecture: Architecture) -> Option<Architecture> {
    if architecture == Architecture::Unknown {
        None
    } else {
        Some(architecture)
    }
}

#[derive(Debug, Clone, Copy)]
enum Endian {
    Little,
    Big,
}

impl Endian {
    fn u16(self, bytes: &[u8], offset: usize) -> Option<u16> {
        let end = offset.checked_add(2)?;
        let slice = bytes.get(offset..end)?;
        Some(match self {
            Endian::Little => u16::from_le_bytes([slice[0], slice[1]]),
            Endian::Big => u16::from_be_bytes([slice[0], slice[1]]),
        })
    }

    fn u32(self, bytes: &[u8], offset: usize) -> Option<u32> {
        let end = offset.checked_add(4)?;
        let slice = bytes.get(offset..end)?;
        Some(match self {
            Endian::Little => u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]),
            Endian::Big => u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]),
        })
    }

    fn u64(self, bytes: &[u8], offset: usize) -> Option<u64> {
        let end = offset.checked_add(8)?;
        let slice = bytes.get(offset..end)?;
        Some(match self {
            Endian::Little => u64::from_le_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ]),
            Endian::Big => u64::from_be_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ]),
        })
    }
}

fn le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Endian::Little.u16(bytes, offset)
}

fn le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Endian::Little.u32(bytes, offset)
}

fn be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Endian::Big.u16(bytes, offset)
}

fn be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Endian::Big.u32(bytes, offset)
}

fn be_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    Endian::Big.u64(bytes, offset)
}

/// Returns `Some(end)` when `offset + size` is within `len`.
fn checked_region(offset: u64, size: u64, len: usize) -> Option<usize> {
    let end = offset.checked_add(size)?;
    if end > len as u64 {
        return None;
    }
    usize::try_from(end).ok()
}

// ---------------------------------------------------------------------------
// PE32 / PE32+
// ---------------------------------------------------------------------------

fn architecture_from_pe_machine(machine: u16) -> Architecture {
    match machine {
        0x014c => Architecture::X86,
        0x8664 => Architecture::X86_64,
        0x01c0 | 0x01c2 | 0x01c4 => Architecture::Arm,
        0xaa64 => Architecture::Aarch64,
        0x0200 => Architecture::Ia64,
        0x5032 => Architecture::RiscV32,
        0x5064 | 0x5128 => Architecture::RiscV64,
        0x0166 | 0x0266 | 0x0366 | 0x0466 => Architecture::Mips,
        0x01f0 | 0x01f1 => Architecture::PowerPc,
        _ => Architecture::Unknown,
    }
}

fn detect_pe(bytes: &[u8]) -> DetectionOutcome {
    let len = bytes.len();
    if len < 0x40 {
        return malformed(FormatFamily::Pe, MalformedReason::Truncated);
    }

    let pe_off = match le_u32(bytes, 0x3C) {
        Some(value) => value as usize,
        None => return malformed(FormatFamily::Pe, MalformedReason::Truncated),
    };

    // A DOS MZ header with an e_lfanew outside the file or pointing into the
    // DOS header is not necessarily a PE image (plain DOS executables also
    // start with MZ). Treat it as not-PE rather than malformed.
    if pe_off < 0x40 {
        return DetectionOutcome::Unknown;
    }
    if pe_off.checked_add(2).map_or(true, |end| end > len) {
        return DetectionOutcome::Unknown;
    }
    if &bytes[pe_off..pe_off + 2] != b"PE" {
        return DetectionOutcome::Unknown;
    }
    let signature_end = match pe_off.checked_add(4) {
        Some(end) => end,
        None => return malformed(FormatFamily::Pe, MalformedReason::OutOfBounds),
    };
    if signature_end > len {
        return malformed(FormatFamily::Pe, MalformedReason::Truncated);
    }
    if &bytes[pe_off..signature_end] != b"PE\0\0" {
        return malformed(FormatFamily::Pe, MalformedReason::InvalidHeader);
    }

    // COFF file header (20 bytes) follows the PE signature.
    let coff = pe_off + 4;
    let coff_end = match pe_off.checked_add(24) {
        Some(end) => end,
        None => return malformed(FormatFamily::Pe, MalformedReason::OutOfBounds),
    };
    if coff_end > len {
        return malformed(FormatFamily::Pe, MalformedReason::Truncated);
    }
    let machine = le_u16(bytes, coff).unwrap_or(0);
    let number_of_sections = le_u16(bytes, coff + 2).unwrap_or(0);
    let size_of_optional_header = le_u16(bytes, coff + 16).unwrap_or(0) as usize;
    let characteristics = le_u16(bytes, coff + 18).unwrap_or(0);

    let optional = pe_off + 24;
    if size_of_optional_header < 2 {
        return malformed(FormatFamily::Pe, MalformedReason::InvalidHeader);
    }
    let optional_end = match optional.checked_add(size_of_optional_header) {
        Some(end) if end <= len => end,
        Some(_) => return malformed(FormatFamily::Pe, MalformedReason::Truncated),
        None => return malformed(FormatFamily::Pe, MalformedReason::OutOfBounds),
    };

    let optional_magic = le_u16(bytes, optional).unwrap_or(0);
    let (format, minimum_optional_size) = match optional_magic {
        0x10B => (FormatId::Pe32, 96usize),
        0x20B => (FormatId::Pe32Plus, 112usize),
        _ => return malformed(FormatFamily::Pe, MalformedReason::InvalidHeader),
    };
    if size_of_optional_header < minimum_optional_size {
        return malformed(FormatFamily::Pe, MalformedReason::InvalidHeader);
    }

    if number_of_sections == 0 {
        return malformed(FormatFamily::Pe, MalformedReason::InvalidSectionTable);
    }
    let section_table = optional_end;
    let section_table_size = (number_of_sections as usize)
        .checked_mul(40)
        .unwrap_or(usize::MAX);
    let section_table_end = match section_table.checked_add(section_table_size) {
        Some(end) if end <= len => end,
        Some(_) => return malformed(FormatFamily::Pe, MalformedReason::OutOfBounds),
        None => return malformed(FormatFamily::Pe, MalformedReason::OutOfBounds),
    };

    // Validate that each section's raw data (when present) lies within the file.
    for index in 0..number_of_sections as usize {
        let section = section_table + index * 40;
        let size_of_raw_data = le_u32(bytes, section + 16).unwrap_or(0) as usize;
        let pointer_to_raw_data = le_u32(bytes, section + 20).unwrap_or(0) as usize;
        if size_of_raw_data > 0 {
            let end = match pointer_to_raw_data.checked_add(size_of_raw_data) {
                Some(end) if end <= len => end,
                Some(_) => return malformed(FormatFamily::Pe, MalformedReason::OutOfBounds),
                None => return malformed(FormatFamily::Pe, MalformedReason::OutOfBounds),
            };
            // Raw data must not describe a negative region; checked above.
            let _ = end;
        }
    }
    let _ = section_table_end;

    let address_of_entry_point = le_u32(bytes, optional + 16).unwrap_or(0);
    // The subsystem field exists in both PE32 and PE32+ optional headers and is
    // inside the minimum optional header sizes enforced above. It is read here
    // to ensure the header is fully addressable; its value is intentionally not
    // used for detection.
    let _subsystem = le_u16(bytes, optional + 68);

    let architecture = architecture_from_pe_machine(machine);
    let kind = if characteristics & 0x2000 != 0 {
        BinaryKind::DynamicLibrary
    } else if characteristics & 0x0002 != 0 || address_of_entry_point != 0 {
        BinaryKind::Executable
    } else {
        BinaryKind::Unknown
    };
    let entry_point = if address_of_entry_point != 0 {
        Some(EntryPoint {
            value: address_of_entry_point as u64,
            kind: EntryPointKind::PeRva,
        })
    } else {
        None
    };

    detect_result(
        format,
        mapped_architecture(architecture),
        Some(machine as u32),
        entry_point,
        kind,
        None,
    )
}

// ---------------------------------------------------------------------------
// ELF
// ---------------------------------------------------------------------------

fn detect_elf(bytes: &[u8]) -> DetectionOutcome {
    let len = bytes.len();
    if len < 16 {
        return malformed(FormatFamily::Elf, MalformedReason::Truncated);
    }
    let class = bytes[4];
    let data = bytes[5];
    let ident_version = bytes[6];
    if (class != 1 && class != 2) || (data != 1 && data != 2) || ident_version != 1 {
        return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
    }
    let endian = if data == 1 { Endian::Little } else { Endian::Big };
    let is_64 = class == 2;
    let base_format = if is_64 { FormatId::Elf64 } else { FormatId::Elf32 };
    let header_size = if is_64 { 64usize } else { 52usize };
    if len < header_size {
        return malformed(FormatFamily::Elf, MalformedReason::Truncated);
    }

    let e_type = endian.u16(bytes, 16).unwrap_or(0);
    let e_machine = endian.u16(bytes, 18).unwrap_or(0);
    let e_version = endian.u32(bytes, 20).unwrap_or(0);
    if e_version != 1 {
        return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
    }

    let (e_entry, e_phoff, e_shoff) = if is_64 {
        (
            endian.u64(bytes, 24).unwrap_or(0),
            endian.u64(bytes, 32).unwrap_or(0),
            endian.u64(bytes, 40).unwrap_or(0),
        )
    } else {
        (
            endian.u32(bytes, 24).unwrap_or(0) as u64,
            endian.u32(bytes, 28).unwrap_or(0) as u64,
            endian.u32(bytes, 32).unwrap_or(0) as u64,
        )
    };

    let (e_ehsize, e_phentsize, e_phnum, e_shentsize, e_shnum) = if is_64 {
        (
            endian.u16(bytes, 52).unwrap_or(0),
            endian.u16(bytes, 54).unwrap_or(0),
            endian.u16(bytes, 56).unwrap_or(0),
            endian.u16(bytes, 58).unwrap_or(0),
            endian.u16(bytes, 60).unwrap_or(0),
        )
    } else {
        (
            endian.u16(bytes, 40).unwrap_or(0),
            endian.u16(bytes, 42).unwrap_or(0),
            endian.u16(bytes, 44).unwrap_or(0),
            endian.u16(bytes, 46).unwrap_or(0),
            endian.u16(bytes, 48).unwrap_or(0),
        )
    };

    if !(1..=4).contains(&e_type) {
        return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
    }
    if (e_ehsize as usize) < header_size {
        return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
    }
    if (e_ehsize as usize) > len {
        return malformed(FormatFamily::Elf, MalformedReason::OutOfBounds);
    }

    let minimum_phentsize = if is_64 { 56usize } else { 32usize };
    let minimum_shentsize = if is_64 { 64usize } else { 40usize };
    let mut has_interp = false;

    if e_phnum == 0xffff {
        // Extended program header count (PN_XNUM): the real count lives in
        // section header 0, so a valid section header 0 must exist.
        if e_shoff == 0 || (e_shentsize as usize) < minimum_shentsize {
            return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
        }
        if checked_region(e_shoff, e_shentsize as u64, len).is_none() {
            return malformed(FormatFamily::Elf, MalformedReason::OutOfBounds);
        }
        // Parsing the extended count is not required for detection; skip the
        // program header scan.
    } else if e_phnum == 0 {
        if e_type == 2 || e_type == 3 {
            // Executable and shared-object ELF files require program headers.
            return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
        }
    } else {
        if (e_phentsize as usize) < minimum_phentsize || e_phoff == 0 {
            return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
        }
        let table_size = (e_phentsize as u64).checked_mul(e_phnum as u64);
        let table_size = match table_size {
            Some(size) => size,
            None => return malformed(FormatFamily::Elf, MalformedReason::OutOfBounds),
        };
        let table_end = match checked_region(e_phoff, table_size, len) {
            Some(end) => end,
            None => return malformed(FormatFamily::Elf, MalformedReason::OutOfBounds),
        };
        let _ = table_end;
        let table_start = e_phoff as usize;
        let entry_size = e_phentsize as usize;
        for index in 0..e_phnum as usize {
            let entry = table_start + index * entry_size;
            let p_type = endian.u32(bytes, entry).unwrap_or(0);
            if p_type == 3 {
                has_interp = true;
            }
            let (p_offset, p_filesz) = if is_64 {
                (
                    endian.u64(bytes, entry + 8).unwrap_or(0),
                    endian.u64(bytes, entry + 32).unwrap_or(0),
                )
            } else {
                (
                    endian.u32(bytes, entry + 4).unwrap_or(0) as u64,
                    endian.u32(bytes, entry + 16).unwrap_or(0) as u64,
                )
            };
            if p_type != 0 && checked_region(p_offset, p_filesz, len).is_none() {
                return malformed(FormatFamily::Elf, MalformedReason::OutOfBounds);
            }
        }
    }

    if e_shnum != 0 && e_shnum != 0xffff {
        if (e_shentsize as usize) < minimum_shentsize || e_shoff == 0 {
            return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
        }
        let table_size = (e_shentsize as u64).checked_mul(e_shnum as u64);
        let table_size = match table_size {
            Some(size) => size,
            None => return malformed(FormatFamily::Elf, MalformedReason::OutOfBounds),
        };
        if checked_region(e_shoff, table_size, len).is_none() {
            return malformed(FormatFamily::Elf, MalformedReason::OutOfBounds);
        }
    } else if e_shoff != 0 {
        // Extended section count: section header 0 holds the real count (and
        // e_shnum == 0xffff signals SHN_XINDEX).
        if (e_shentsize as usize) < minimum_shentsize {
            return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
        }
        if checked_region(e_shoff, e_shentsize as u64, len).is_none() {
            return malformed(FormatFamily::Elf, MalformedReason::OutOfBounds);
        }
    } else if e_shnum == 0xffff {
        // SHN_XINDEX requires a section header table.
        return malformed(FormatFamily::Elf, MalformedReason::InvalidHeader);
    }

    let architecture = architecture_from_elf_machine(e_machine, is_64);
    let kind = match e_type {
        1 => BinaryKind::Object,
        2 => BinaryKind::Executable,
        3 => {
            if has_interp {
                BinaryKind::Executable
            } else {
                BinaryKind::DynamicLibrary
            }
        }
        _ => BinaryKind::Unknown,
    };

    // AppImage type 1/2 stores "AI" + type byte in the ELF identification
    // padding (EI_PAD, bytes 8..11).
    let is_appimage =
        len >= 11 && bytes[8] == b'A' && bytes[9] == b'I' && (bytes[10] == 1 || bytes[10] == 2);
    let format = if is_appimage {
        FormatId::AppImage
    } else {
        base_format
    };
    let kind = if is_appimage {
        BinaryKind::Package
    } else {
        kind
    };
    let entry_point = if e_entry != 0 {
        Some(EntryPoint {
            value: e_entry,
            kind: EntryPointKind::ElfVirtualAddress,
        })
    } else {
        None
    };

    detect_result(
        format,
        mapped_architecture(architecture),
        Some(e_machine as u32),
        entry_point,
        kind,
        None,
    )
}

fn architecture_from_elf_machine(machine: u16, is_64: bool) -> Architecture {
    match machine {
        3 => Architecture::X86,
        62 => Architecture::X86_64,
        40 => Architecture::Arm,
        183 => Architecture::Aarch64,
        243 => {
            if is_64 {
                Architecture::RiscV64
            } else {
                Architecture::RiscV32
            }
        }
        8 => {
            if is_64 {
                Architecture::Mips64
            } else {
                Architecture::Mips
            }
        }
        20 => Architecture::PowerPc,
        21 => Architecture::PowerPc64,
        22 => Architecture::S390x,
        2 => {
            if is_64 {
                Architecture::Sparc64
            } else {
                Architecture::Sparc
            }
        }
        43 => Architecture::Sparc64,
        50 => Architecture::Ia64,
        _ => Architecture::Unknown,
    }
}

// ---------------------------------------------------------------------------
// Mach-O (thin and fat)
// ---------------------------------------------------------------------------

fn detect_macho(bytes: &[u8]) -> Option<DetectionOutcome> {
    let magic = bytes.get(0..4)?;
    match magic {
        [0xFE, 0xED, 0xFA, 0xCE] => Some(detect_macho_thin(bytes, false, Endian::Big)),
        [0xCE, 0xFA, 0xED, 0xFE] => Some(detect_macho_thin(bytes, false, Endian::Little)),
        [0xFE, 0xED, 0xFA, 0xCF] => Some(detect_macho_thin(bytes, true, Endian::Big)),
        [0xCF, 0xFA, 0xED, 0xFE] => Some(detect_macho_thin(bytes, true, Endian::Little)),
        [0xCA, 0xFE, 0xBA, 0xBE] => Some(detect_macho_fat(bytes, Endian::Big, false, true)),
        [0xBE, 0xBA, 0xFE, 0xCA] => Some(detect_macho_fat(bytes, Endian::Little, false, false)),
        [0xCA, 0xFE, 0xBA, 0xBF] => Some(detect_macho_fat(bytes, Endian::Big, true, false)),
        [0xBF, 0xBA, 0xFE, 0xCA] => Some(detect_macho_fat(bytes, Endian::Little, true, false)),
        _ => None,
    }
}

fn architecture_from_macho_cpu(cputype: u32) -> Architecture {
    match cputype {
        7 => Architecture::X86,
        0x0100_0007 => Architecture::X86_64,
        12 => Architecture::Arm,
        0x0100_000C => Architecture::Aarch64,
        0x0200_000C => Architecture::Arm64_32,
        18 => Architecture::PowerPc,
        0x0100_0012 => Architecture::PowerPc64,
        _ => Architecture::Unknown,
    }
}

fn macho_filetype_kind(filetype: u32) -> BinaryKind {
    match filetype {
        1 => BinaryKind::Object,
        2 => BinaryKind::Executable,
        6 | 8 => BinaryKind::DynamicLibrary,
        _ => BinaryKind::Unknown,
    }
}

fn detect_macho_thin(bytes: &[u8], is_64: bool, endian: Endian) -> DetectionOutcome {
    let len = bytes.len();
    let format = if is_64 {
        FormatId::MachO64
    } else {
        FormatId::MachO32
    };
    let header_size = if is_64 { 32usize } else { 28usize };
    if len < header_size {
        return malformed(FormatFamily::MachO, MalformedReason::Truncated);
    }
    let cputype = endian.u32(bytes, 4).unwrap_or(0);
    let filetype = endian.u32(bytes, 12).unwrap_or(0);
    let ncmds = endian.u32(bytes, 16).unwrap_or(0);
    let sizeofcmds = endian.u32(bytes, 20).unwrap_or(0);
    if filetype == 0 || filetype > 12 {
        return malformed(FormatFamily::MachO, MalformedReason::InvalidHeader);
    }
    let commands_end = match checked_region(header_size as u64, sizeofcmds as u64, len) {
        Some(end) => end,
        None => return malformed(FormatFamily::MachO, MalformedReason::OutOfBounds),
    };
    let mut cursor = header_size;
    let mut entry_offset = None;
    for _ in 0..ncmds {
        if cursor.checked_add(8).map_or(true, |end| end > commands_end) {
            return malformed(FormatFamily::MachO, MalformedReason::InvalidLoadCommands);
        }
        let command = endian.u32(bytes, cursor).unwrap_or(0);
        let command_size = endian.u32(bytes, cursor + 4).unwrap_or(0) as usize;
        if command_size < 8
            || command_size % 4 != 0
            || cursor.checked_add(command_size).map_or(true, |end| end > commands_end)
        {
            return malformed(FormatFamily::MachO, MalformedReason::InvalidLoadCommands);
        }
        // LC_MAIN = 0x80000028, layout: cmd, cmdsize, entryoff, stacksize.
        if command == 0x8000_0028 {
            if !is_64 || command_size < 24 {
                return malformed(FormatFamily::MachO, MalformedReason::InvalidLoadCommands);
            }
            entry_offset = endian.u64(bytes, cursor + 8);
        }
        cursor += command_size;
    }
    if cursor != commands_end {
        return malformed(FormatFamily::MachO, MalformedReason::InvalidLoadCommands);
    }

    let architecture = architecture_from_macho_cpu(cputype);
    let entry_point = entry_offset.map(|value| EntryPoint {
        value,
        kind: EntryPointKind::MachOEntryOffset,
    });
    detect_result(
        format,
        mapped_architecture(architecture),
        Some(cputype),
        entry_point,
        macho_filetype_kind(filetype),
        None,
    )
}

/// Returns `(is_64, endian)` for a thin Mach-O header at `offset`.
fn macho_thin_header_at(bytes: &[u8], offset: usize) -> Option<(bool, Endian)> {
    let magic = bytes.get(offset..offset.checked_add(4)?)?;
    match magic {
        [0xFE, 0xED, 0xFA, 0xCE] => Some((false, Endian::Big)),
        [0xCE, 0xFA, 0xED, 0xFE] => Some((false, Endian::Little)),
        [0xFE, 0xED, 0xFA, 0xCF] => Some((true, Endian::Big)),
        [0xCF, 0xFA, 0xED, 0xFE] => Some((true, Endian::Little)),
        _ => None,
    }
}

fn detect_macho_fat(
    bytes: &[u8],
    endian: Endian,
    is_fat_64: bool,
    java_ambiguous: bool,
) -> DetectionOutcome {
    let len = bytes.len();
    if len < 8 {
        return malformed(FormatFamily::MachO, MalformedReason::Truncated);
    }
    let nfat = endian.u32(bytes, 4).unwrap_or(0);
    if nfat == 0 || nfat > MAX_FAT_ARCHES {
        // A Java class file shares the 0xCAFEBABE magic; its bytes 4..8 are
        // minor/major version, so major >= 45. Never misclassify it as Mach-O.
        if java_ambiguous {
            return DetectionOutcome::Unknown;
        }
        return malformed(FormatFamily::MachO, MalformedReason::InvalidHeader);
    }
    let entry_size = if is_fat_64 { 32usize } else { 20usize };
    let table_size = (nfat as usize).checked_mul(entry_size).unwrap_or(usize::MAX);
    let table_end = match 8usize.checked_add(table_size) {
        Some(end) if end <= len => end,
        Some(_) => return malformed(FormatFamily::MachO, MalformedReason::Truncated),
        None => return malformed(FormatFamily::MachO, MalformedReason::OutOfBounds),
    };

    let mut first_kind = BinaryKind::Unknown;
    for index in 0..nfat as usize {
        let entry = 8 + index * entry_size;
        let cputype = endian.u32(bytes, entry).unwrap_or(0);
        let (offset, size, align) = if is_fat_64 {
            (
                endian.u64(bytes, entry + 8).unwrap_or(0),
                endian.u64(bytes, entry + 16).unwrap_or(0),
                endian.u32(bytes, entry + 24).unwrap_or(0),
            )
        } else {
            (
                endian.u32(bytes, entry + 8).unwrap_or(0) as u64,
                endian.u32(bytes, entry + 12).unwrap_or(0) as u64,
                endian.u32(bytes, entry + 16).unwrap_or(0),
            )
        };
        if align > 15 || size < 4 {
            return malformed(FormatFamily::MachO, MalformedReason::InvalidHeader);
        }
        if offset < table_end as u64 {
            return malformed(FormatFamily::MachO, MalformedReason::OutOfBounds);
        }
        let slice_end = match checked_region(offset, size, len) {
            Some(end) => end,
            None => return malformed(FormatFamily::MachO, MalformedReason::OutOfBounds),
        };
        let slice_start = offset as usize;
        let (slice_is_64, slice_endian) = match macho_thin_header_at(bytes, slice_start) {
            Some(info) => info,
            None => return malformed(FormatFamily::MachO, MalformedReason::InvalidHeader),
        };
        let slice_header_size = if slice_is_64 { 32usize } else { 28usize };
        if (slice_end - slice_start) < slice_header_size {
            return malformed(FormatFamily::MachO, MalformedReason::Truncated);
        }
        let slice_cputype = slice_endian.u32(bytes, slice_start + 4).unwrap_or(0);
        if slice_cputype != cputype {
            return malformed(FormatFamily::MachO, MalformedReason::InvalidHeader);
        }
        if index == 0 {
            let filetype = slice_endian.u32(bytes, slice_start + 12).unwrap_or(0);
            first_kind = macho_filetype_kind(filetype);
        }
    }

    detect_result(
        FormatId::MachOFat,
        None,
        None,
        None,
        first_kind,
        Some(nfat),
    )
}

// ---------------------------------------------------------------------------
// ZIP / APK / APK Set / XAPK
// ---------------------------------------------------------------------------

fn ends_with_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> bool {
    if haystack.len() < needle.len() {
        return false;
    }
    haystack[haystack.len() - needle.len()..].eq_ignore_ascii_case(needle)
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    let len = bytes.len();
    if len < 22 {
        return None;
    }
    let minimum = len.saturating_sub(22 + 65535);
    let mut position = len - 22;
    loop {
        if bytes.get(position..position + 4) == Some(&b"PK\x05\x06"[..]) {
            let comment_len = le_u16(bytes, position + 20)? as usize;
            if position + 22 + comment_len == len {
                return Some(position);
            }
        }
        if position == minimum {
            break;
        }
        position -= 1;
    }
    None
}

fn detect_zip(bytes: &[u8]) -> DetectionOutcome {
    let len = bytes.len();
    let eocd = match find_eocd(bytes) {
        Some(position) => position,
        None => return malformed(FormatFamily::Zip, MalformedReason::Truncated),
    };
    let disk_number = le_u16(bytes, eocd + 4).unwrap_or(0);
    let cd_start_disk = le_u16(bytes, eocd + 6).unwrap_or(0);
    let entries_this_disk = le_u16(bytes, eocd + 8).unwrap_or(0);
    let total_entries = le_u16(bytes, eocd + 10).unwrap_or(0);
    let cd_size = le_u32(bytes, eocd + 12).unwrap_or(0);
    let cd_offset = le_u32(bytes, eocd + 16).unwrap_or(0);

    if disk_number == 0xFFFF
        || cd_start_disk == 0xFFFF
        || entries_this_disk == 0xFFFF
        || total_entries == 0xFFFF
        || cd_size == 0xFFFF_FFFF
        || cd_offset == 0xFFFF_FFFF
    {
        // ZIP64 is not parsed by this detector; refuse it explicitly rather
        // than treating sentinel offsets as real values.
        return malformed(FormatFamily::Zip, MalformedReason::UnsupportedVariant);
    }
    if disk_number != 0 || cd_start_disk != 0 || entries_this_disk != total_entries {
        return malformed(FormatFamily::Zip, MalformedReason::UnsupportedVariant);
    }
    let cd_end_u64 = match (cd_offset as u64).checked_add(cd_size as u64) {
        Some(end) => end,
        None => return malformed(FormatFamily::Zip, MalformedReason::InvalidZipStructure),
    };
    if cd_end_u64 != eocd as u64 {
        return malformed(FormatFamily::Zip, MalformedReason::InvalidZipStructure);
    }
    let cd_start = cd_offset as usize;
    let cd_end = eocd;

    let mut cursor = cd_start;
    let mut has_manifest = false;
    let mut has_toc = false;
    let mut has_manifest_json = false;
    let mut apk_entries: u32 = 0;

    for _ in 0..total_entries {
        if cursor.checked_add(46).map_or(true, |end| end > cd_end) {
            return malformed(FormatFamily::Zip, MalformedReason::InvalidZipStructure);
        }
        if bytes.get(cursor..cursor + 4) != Some(&b"PK\x01\x02"[..]) {
            return malformed(FormatFamily::Zip, MalformedReason::InvalidZipStructure);
        }
        let name_len = le_u16(bytes, cursor + 28).unwrap_or(0) as usize;
        let extra_len = le_u16(bytes, cursor + 30).unwrap_or(0) as usize;
        let comment_len = le_u16(bytes, cursor + 32).unwrap_or(0) as usize;
        let disk_start = le_u16(bytes, cursor + 34).unwrap_or(0);
        let local_offset = le_u32(bytes, cursor + 42).unwrap_or(0) as usize;
        if name_len == 0 || disk_start != 0 {
            return malformed(FormatFamily::Zip, MalformedReason::InvalidZipStructure);
        }
        let record_size = 46usize
            .checked_add(name_len)
            .and_then(|v| v.checked_add(extra_len))
            .and_then(|v| v.checked_add(comment_len));
        let record_end = match record_size.and_then(|size| cursor.checked_add(size)) {
            Some(end) if end <= cd_end => end,
            _ => return malformed(FormatFamily::Zip, MalformedReason::InvalidZipStructure),
        };
        let name_start = cursor + 46;
        let name = &bytes[name_start..name_start + name_len];

        // Every entry must point at a local file header before the central
        // directory.
        if local_offset >= cd_start
            || local_offset.checked_add(30).map_or(true, |end| end > len)
            || bytes.get(local_offset..local_offset + 4) != Some(&b"PK\x03\x04"[..])
        {
            return malformed(FormatFamily::Zip, MalformedReason::InvalidZipStructure);
        }

        if name == b"AndroidManifest.xml" {
            has_manifest = true;
        } else if name == b"toc.pb" {
            has_toc = true;
        } else if name == b"manifest.json" {
            has_manifest_json = true;
        }
        if !name.ends_with(b"/") && ends_with_ignore_ascii_case(name, b".apk") {
            apk_entries = apk_entries.saturating_add(1);
        }
        cursor = record_end;
    }

    // An optional central-directory digital signature record may follow the
    // entries and is included in the central directory size.
    if cursor < cd_end {
        if cursor + 6 > cd_end || bytes.get(cursor..cursor + 4) != Some(&b"PK\x05\x05"[..]) {
            return malformed(FormatFamily::Zip, MalformedReason::InvalidZipStructure);
        }
        let signature_len = le_u16(bytes, cursor + 4).unwrap_or(0) as usize;
        if cursor + 6 + signature_len != cd_end {
            return malformed(FormatFamily::Zip, MalformedReason::InvalidZipStructure);
        }
    }

    let (format, kind) = if has_toc && apk_entries > 0 {
        (FormatId::ApkSet, BinaryKind::Package)
    } else if has_manifest_json && apk_entries > 0 {
        (FormatId::Xapk, BinaryKind::Package)
    } else if has_manifest {
        (FormatId::Apk, BinaryKind::Package)
    } else {
        (FormatId::Zip, BinaryKind::Container)
    };
    detect_result(
        format,
        None,
        None,
        None,
        kind,
        Some(total_entries as u32),
    )
}

// ---------------------------------------------------------------------------
// ar archives / Debian packages
// ---------------------------------------------------------------------------

fn parse_decimal_ascii(field: &[u8]) -> Option<usize> {
    let trimmed = trim_ascii_spaces(field);
    if trimmed.is_empty() || trimmed.len() > 10 {
        return None;
    }
    let mut value: usize = 0;
    for &byte in trimmed {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add((byte - b'0') as usize)?;
    }
    Some(value)
}

fn trim_ascii_spaces(mut bytes: &[u8]) -> &[u8] {
    while let Some((first, rest)) = bytes.split_first() {
        if *first == b' ' {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((last, rest)) = bytes.split_last() {
        if *last == b' ' {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn member_name_matches(field: &[u8], expected: &[u8]) -> bool {
    let mut name = trim_ascii_spaces(field);
    if let Some((b'/', rest)) = name.split_last() {
        name = rest;
    }
    name == expected
}

fn member_name_is_tar(field: &[u8], prefix: &[u8]) -> bool {
    let mut name = trim_ascii_spaces(field);
    if let Some((b'/', rest)) = name.split_last() {
        name = rest;
    }
    if !name.starts_with(prefix) {
        return false;
    }
    let rest = &name[prefix.len()..];
    rest.is_empty() || rest == b".gz" || rest == b".xz" || rest == b".zst" || rest == b".bz2"
}

fn detect_ar(bytes: &[u8]) -> DetectionOutcome {
    let len = bytes.len();
    if len == 8 {
        // A valid ar archive with zero members; not a Debian package.
        return DetectionOutcome::Unknown;
    }
    if len < 8 + 60 {
        return malformed(FormatFamily::Ar, MalformedReason::Truncated);
    }
    let mut position = 8usize;
    let mut member_count: u32 = 0;
    let mut first_name: Option<&[u8]> = None;
    let mut first_data: Option<&[u8]> = None;
    let mut has_control = false;
    let mut has_data = false;

    while position < len {
        if position.checked_add(60).map_or(true, |end| end > len) {
            return malformed(FormatFamily::Ar, MalformedReason::Truncated);
        }
        if &bytes[position + 58..position + 60] != b"`\n" {
            return malformed(FormatFamily::Ar, MalformedReason::InvalidHeader);
        }
        let name_field = &bytes[position..position + 16];
        let size_field = &bytes[position + 48..position + 58];
        let size = match parse_decimal_ascii(size_field) {
            Some(size) => size,
            None => return malformed(FormatFamily::Ar, MalformedReason::InvalidHeader),
        };
        let data_start = position + 60;
        let data_end = match data_start.checked_add(size) {
            Some(end) if end <= len => end,
            Some(_) => return malformed(FormatFamily::Ar, MalformedReason::Truncated),
            None => return malformed(FormatFamily::Ar, MalformedReason::OutOfBounds),
        };
        let data = &bytes[data_start..data_end];
        if member_count == 0 {
            first_name = Some(name_field);
            first_data = Some(data);
        }
        if member_name_is_tar(name_field, b"control.tar") {
            has_control = true;
        }
        if member_name_is_tar(name_field, b"data.tar") {
            has_data = true;
        }
        member_count = member_count.saturating_add(1);
        position = match data_end.checked_add(size & 1) {
            Some(next) => next,
            None => return malformed(FormatFamily::Ar, MalformedReason::OutOfBounds),
        };
        if position > len {
            // Missing even-byte padding at end of archive.
            return malformed(FormatFamily::Ar, MalformedReason::Truncated);
        }
    }

    let first_name = match first_name {
        Some(name) => name,
        None => return malformed(FormatFamily::Ar, MalformedReason::Truncated),
    };
    if !member_name_matches(first_name, b"debian-binary") {
        // Structurally valid ar archive, but not a Debian package.
        return DetectionOutcome::Unknown;
    }
    let first_data = first_data.unwrap_or(&[]);
    if first_data != b"2.0\n" {
        return malformed(FormatFamily::Deb, MalformedReason::UnsupportedVariant);
    }
    if !has_control || !has_data {
        return malformed(FormatFamily::Deb, MalformedReason::InvalidHeader);
    }
    detect_result(
        FormatId::Deb,
        None,
        None,
        None,
        BinaryKind::Package,
        Some(member_count),
    )
}

// ---------------------------------------------------------------------------
// RPM
// ---------------------------------------------------------------------------

fn detect_rpm(bytes: &[u8]) -> DetectionOutcome {
    let len = bytes.len();
    if len < 96 + 16 {
        return malformed(FormatFamily::Rpm, MalformedReason::Truncated);
    }
    // RPM lead layout: magic[4], major u8, minor u8, type u16, archnum u16, ...
    let major = bytes[4];
    if major != 3 && major != 4 {
        return malformed(FormatFamily::Rpm, MalformedReason::InvalidHeader);
    }
    let package_type = be_u16(bytes, 6).unwrap_or(0);
    if package_type > 1 {
        return malformed(FormatFamily::Rpm, MalformedReason::InvalidHeader);
    }
    let header = 96usize;
    if bytes.get(header..header + 4) != Some(&[0x8E, 0xAD, 0xE8, 0x01][..]) {
        return malformed(FormatFamily::Rpm, MalformedReason::InvalidHeader);
    }
    let index_entries = be_u32(bytes, header + 8).unwrap_or(0);
    let data_length = be_u32(bytes, header + 12).unwrap_or(0);
    if index_entries > 65536 || data_length > 256 * 1024 * 1024 {
        return malformed(FormatFamily::Rpm, MalformedReason::InvalidHeader);
    }
    let index_bytes = (index_entries as u64).checked_mul(16);
    let total = index_bytes.and_then(|v| v.checked_add(data_length as u64));
    let total = match total {
        Some(value) => value,
        None => return malformed(FormatFamily::Rpm, MalformedReason::OutOfBounds),
    };
    if checked_region(header as u64 + 16, total, len).is_none() {
        return malformed(FormatFamily::Rpm, MalformedReason::OutOfBounds);
    }
    // Validate index entry types (0..=9 are defined by the RPM header format).
    let entries_start = header + 16;
    for index in 0..index_entries as usize {
        let entry = entries_start + index * 16;
        let data_type = be_u32(bytes, entry + 4).unwrap_or(0);
        if data_type > 9 {
            return malformed(FormatFamily::Rpm, MalformedReason::InvalidHeader);
        }
    }
    detect_result(
        FormatId::Rpm,
        None,
        None,
        None,
        BinaryKind::Package,
        Some(index_entries),
    )
}

// ---------------------------------------------------------------------------
// OLE Compound File Binary (MSI / Office containers)
// ---------------------------------------------------------------------------

fn detect_cfb(bytes: &[u8]) -> DetectionOutcome {
    let len = bytes.len();
    if len < 512 {
        return malformed(FormatFamily::Cfb, MalformedReason::Truncated);
    }
    let major_version = le_u16(bytes, 26).unwrap_or(0);
    let byte_order = le_u16(bytes, 28).unwrap_or(0);
    let sector_shift = le_u16(bytes, 30).unwrap_or(0);
    let mini_sector_shift = le_u16(bytes, 32).unwrap_or(0);
    if major_version != 3 && major_version != 4 {
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    if byte_order != 0xFFFE {
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    let expected_shift: u16 = if major_version == 3 { 9 } else { 12 };
    if sector_shift != expected_shift || mini_sector_shift != 6 {
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    let sector_size = 1usize << sector_shift;
    if len % sector_size != 0 {
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    let total_sectors = len / sector_size; // includes the header sector
    if total_sectors < 3 {
        return malformed(FormatFamily::Cfb, MalformedReason::Truncated);
    }
    let number_of_fat_sectors = le_u32(bytes, 44).unwrap_or(0) as usize;
    let first_directory_sector = le_u32(bytes, 48).unwrap_or(0);
    let number_of_difat_sectors = le_u32(bytes, 72).unwrap_or(0) as usize;
    if number_of_fat_sectors == 0 || number_of_fat_sectors > total_sectors - 1 {
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    if number_of_difat_sectors > total_sectors - 1 {
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    if number_of_fat_sectors > 109 && number_of_difat_sectors == 0 {
        // More FAT sectors than fit in the header DIFAT array require at least
        // one DIFAT sector.
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    if first_directory_sector >= 0xFFFF_FFFA {
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    let first_directory_sector = first_directory_sector as usize;
    if first_directory_sector >= total_sectors - 1 {
        return malformed(FormatFamily::Cfb, MalformedReason::OutOfBounds);
    }
    // Validate the DIFAT entries that name FAT sectors directly in the header.
    let direct_fat_entries = number_of_fat_sectors.min(109);
    for entry in 0..direct_fat_entries {
        let sector = le_u32(bytes, 76 + entry * 4).unwrap_or(0xFFFF_FFFF);
        if sector == 0xFFFF_FFFF || (sector as usize) >= total_sectors - 1 {
            return malformed(FormatFamily::Cfb, MalformedReason::OutOfBounds);
        }
    }
    // Validate the first directory sector and its root entry.
    let directory_offset = (first_directory_sector + 1) * sector_size;
    if directory_offset + sector_size > len {
        return malformed(FormatFamily::Cfb, MalformedReason::OutOfBounds);
    }
    let directory = &bytes[directory_offset..directory_offset + sector_size];
    if directory.len() < 128 || directory[66] != 5 {
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    // MS-CFB root directory entry name is "Root Entry" in UTF-16LE.
    let root_name_utf16 = [
        0x52u8, 0x00, 0x6Fu8, 0x00, 0x6Fu8, 0x00, 0x74u8, 0x00, 0x20u8, 0x00, 0x45u8, 0x00, 0x6Eu8,
        0x00, 0x74u8, 0x00, 0x72u8, 0x00, 0x79u8, 0x00,
    ];
    if &directory[..root_name_utf16.len()] != root_name_utf16 {
        return malformed(FormatFamily::Cfb, MalformedReason::InvalidHeader);
    }
    detect_result(
        FormatId::Cfb,
        None,
        None,
        None,
        BinaryKind::Container,
        None,
    )
}

// ---------------------------------------------------------------------------
// XAR (macOS installer packages)
// ---------------------------------------------------------------------------

fn detect_xar(bytes: &[u8]) -> DetectionOutcome {
    let len = bytes.len();
    if len < 28 {
        return malformed(FormatFamily::Xar, MalformedReason::Truncated);
    }
    let header_size = be_u16(bytes, 4).unwrap_or(0) as usize;
    let version = be_u16(bytes, 6).unwrap_or(0);
    if header_size < 28 {
        return malformed(FormatFamily::Xar, MalformedReason::InvalidHeader);
    }
    if version != 1 {
        return malformed(FormatFamily::Xar, MalformedReason::UnsupportedVariant);
    }
    if header_size > len {
        return malformed(FormatFamily::Xar, MalformedReason::OutOfBounds);
    }
    let compressed_toc_length = be_u64(bytes, 8).unwrap_or(0);
    let uncompressed_toc_length = be_u64(bytes, 16).unwrap_or(0);
    if compressed_toc_length == 0 || uncompressed_toc_length == 0 {
        return malformed(FormatFamily::Xar, MalformedReason::InvalidHeader);
    }
    if checked_region(header_size as u64, compressed_toc_length, len).is_none() {
        return malformed(FormatFamily::Xar, MalformedReason::OutOfBounds);
    }
    detect_result(
        FormatId::Xar,
        None,
        None,
        None,
        BinaryKind::Package,
        None,
    )
}

// ---------------------------------------------------------------------------
// DMG (UDIF disk image)
// ---------------------------------------------------------------------------

fn detect_dmg(bytes: &[u8]) -> Option<DetectionOutcome> {
    let len = bytes.len();
    if len < 512 {
        if bytes.starts_with(b"koly") {
            return Some(malformed(FormatFamily::Dmg, MalformedReason::Truncated));
        }
        return None;
    }
    let trailer = len - 512;
    if bytes.get(trailer..trailer + 4) != Some(&b"koly"[..]) {
        return None;
    }
    let version = be_u32(bytes, trailer + 4).unwrap_or(0);
    let header_size = be_u32(bytes, trailer + 8).unwrap_or(0);
    if version != 4 || header_size != 512 {
        return Some(malformed(FormatFamily::Dmg, MalformedReason::InvalidHeader));
    }
    let data_fork_offset = be_u64(bytes, trailer + 24).unwrap_or(0);
    let data_fork_length = be_u64(bytes, trailer + 32).unwrap_or(0);
    if checked_region(data_fork_offset, data_fork_length, len).is_none() {
        return Some(malformed(FormatFamily::Dmg, MalformedReason::OutOfBounds));
    }
    let xml_offset = be_u64(bytes, trailer + 216).unwrap_or(0);
    let xml_length = be_u64(bytes, trailer + 224).unwrap_or(0);
    if xml_length > 0 && checked_region(xml_offset, xml_length, len).is_none() {
        return Some(malformed(FormatFamily::Dmg, MalformedReason::OutOfBounds));
    }
    let sector_count = be_u64(bytes, trailer + 492).unwrap_or(0);
    if sector_count == 0 {
        return Some(malformed(FormatFamily::Dmg, MalformedReason::InvalidHeader));
    }
    Some(detect_result(
        FormatId::Dmg,
        None,
        None,
        None,
        BinaryKind::Package,
        None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_malformed(outcome: DetectionOutcome, family: FormatFamily, reason: MalformedReason) {
        match outcome {
            DetectionOutcome::Malformed(malformed) => {
                assert_eq!(malformed.family, family);
                assert_eq!(malformed.reason, reason);
            }
            other => panic!("expected malformed {family:?}/{reason:?}, got {other:?}"),
        }
    }

    #[test]
    fn empty_input_is_unknown() {
        assert_eq!(detect(&[]), DetectionOutcome::Unknown);
    }

    #[test]
    fn random_bytes_are_unknown() {
        let bytes = [0xAAu8; 64];
        assert_eq!(detect(&bytes), DetectionOutcome::Unknown);
    }

    #[test]
    fn partial_elf_magic_is_unknown() {
        assert_eq!(detect(b"\x7fEL"), DetectionOutcome::Unknown);
    }

    #[test]
    fn truncated_mz_is_malformed_pe() {
        assert_malformed(
            detect(b"MZ"),
            FormatFamily::Pe,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn dos_mz_without_pe_signature_is_unknown() {
        let mut bytes = vec![0u8; 0x80];
        bytes[0] = b'M';
        bytes[1] = b'Z';
        bytes[0x3C] = 0x40;
        assert_eq!(detect(&bytes), DetectionOutcome::Unknown);
    }

    #[test]
    fn truncated_pe_after_signature_is_malformed() {
        let mut bytes = vec![0u8; 0x40];
        bytes[0] = b'M';
        bytes[1] = b'Z';
        bytes[0x3C] = 0x40;
        bytes.extend_from_slice(b"PE\0\0");
        assert_malformed(
            detect(&bytes),
            FormatFamily::Pe,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn truncated_elf_header_is_malformed() {
        let bytes = b"\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00";
        assert_malformed(
            detect(bytes),
            FormatFamily::Elf,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn invalid_elf_class_is_malformed() {
        let mut bytes = [0u8; 64];
        bytes[..8].copy_from_slice(b"\x7fELF\x03\x01\x01\x00");
        assert_malformed(
            detect(&bytes),
            FormatFamily::Elf,
            MalformedReason::InvalidHeader,
        );
    }

    #[test]
    fn truncated_zip_is_malformed() {
        assert_malformed(
            detect(b"PK\x03\x04"),
            FormatFamily::Zip,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn truncated_macho_is_malformed() {
        let bytes = [0xCFu8, 0xFA, 0xED, 0xFE];
        assert_malformed(
            detect(&bytes),
            FormatFamily::MachO,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn java_class_is_not_macho() {
        // CAFEBABE 0000 0034 (Java class major version 52).
        let bytes = [
            0xCAu8, 0xFE, 0xBA, 0xBE, 0x00, 0x00, 0x00, 0x34, 0x00, 0x10, 0x0A, 0x00, 0x01, 0x00,
            0x02, 0x00,
        ];
        assert_eq!(detect(&bytes), DetectionOutcome::Unknown);
    }

    #[test]
    fn truncated_ar_is_malformed() {
        assert_malformed(
            detect(b"!<arch>\npartial"),
            FormatFamily::Ar,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn empty_ar_is_unknown() {
        assert_eq!(detect(b"!<arch>\n"), DetectionOutcome::Unknown);
    }

    #[test]
    fn truncated_rpm_is_malformed() {
        assert_malformed(
            detect(&[0xED, 0xAB, 0xEE, 0xDB, 0, 3]),
            FormatFamily::Rpm,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn truncated_cfb_is_malformed() {
        assert_malformed(
            detect(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]),
            FormatFamily::Cfb,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn truncated_xar_is_malformed() {
        assert_malformed(
            detect(b"xar!"),
            FormatFamily::Xar,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn truncated_dmg_is_malformed() {
        assert_malformed(
            detect(b"koly"),
            FormatFamily::Dmg,
            MalformedReason::Truncated,
        );
    }

    #[test]
    fn koly_at_start_of_large_file_is_not_dmg() {
        let mut bytes = vec![0u8; 1024];
        bytes[..4].copy_from_slice(b"koly");
        assert_eq!(detect(&bytes), DetectionOutcome::Unknown);
    }
}
