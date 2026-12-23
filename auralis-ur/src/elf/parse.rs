//! ELF64 response-free parsing.
//!
//! This layer reads the ELF64 identification, fixed header, and program-header
//! table using bounds-checked slice access and returns plain data structures.
//! Semantic validation lives in [`super::validate`].

use super::ElfError;

/// ELF identification magic bytes.
pub const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];

/// Size of the ELF64 file header (`Elf64_Ehdr`).
pub const ELF64_HEADER_SIZE: usize = 64;

/// Size of the standard ELF64 program header (`Elf64_Phdr`).
pub const ELF64_PROGRAM_HEADER_SIZE: usize = 56;

/// Size of the standard ELF64 section header (`Elf64_Shdr`).
pub const ELF64_SECTION_HEADER_SIZE: usize = 64;

/// Extended program-header count sentinel (`PN_XNUM`).
pub const PN_XNUM: u16 = 0xffff;

/// Extended section-header count sentinel (`SHN_XINDEX`).
pub const SHN_XINDEX: u16 = 0xffff;

// ELF class/data values.
pub const ELFCLASS64: u8 = 2;
pub const ELFDATA2LSB: u8 = 1;

// ELF OS/ABI values accepted by the loader.
pub const ELFOSABI_NONE: u8 = 0;
pub const ELFOSABI_GNU: u8 = 3;

// ELF object types.
pub const ET_EXEC: u16 = 2;
pub const ET_DYN: u16 = 3;

// x86_64 machine id.
pub const EM_X86_64: u16 = 62;

// Program header types.
pub const PT_NULL: u32 = 0;
pub const PT_LOAD: u32 = 1;
pub const PT_DYNAMIC: u32 = 2;
pub const PT_INTERP: u32 = 3;
pub const PT_NOTE: u32 = 4;
pub const PT_SHLIB: u32 = 5;
pub const PT_PHDR: u32 = 6;
pub const PT_TLS: u32 = 7;
pub const PT_GNU_STACK: u32 = 0x6474_e551;

// Program header permission flags.
pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;

/// Raw ELF64 header fields needed by the loader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elf64Header {
    pub os_abi: u8,
    pub abi_version: u8,
    pub e_type: u16,
    pub e_machine: u16,
    pub e_version: u32,
    pub e_entry: u64,
    pub e_phoff: u64,
    pub e_shoff: u64,
    pub e_flags: u32,
    pub e_ehsize: u16,
    pub e_phentsize: u16,
    pub e_phnum: u16,
    pub e_shentsize: u16,
    pub e_shnum: u16,
    pub e_shstrndx: u16,
}

/// Raw decoded program header (`Elf64_Phdr`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramHeader {
    pub p_type: u32,
    pub p_flags: u32,
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_paddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_align: u64,
}

impl ProgramHeader {
    fn from_bytes(bytes: &[u8], offset: usize) -> Option<Self> {
        Some(Self {
            p_type: read_u32_le(bytes, offset)?,
            p_flags: read_u32_le(bytes, offset.checked_add(4)?)?,
            p_offset: read_u64_le(bytes, offset.checked_add(8)?)?,
            p_vaddr: read_u64_le(bytes, offset.checked_add(16)?)?,
            p_paddr: read_u64_le(bytes, offset.checked_add(24)?)?,
            p_filesz: read_u64_le(bytes, offset.checked_add(32)?)?,
            p_memsz: read_u64_le(bytes, offset.checked_add(40)?)?,
            p_align: read_u64_le(bytes, offset.checked_add(48)?)?,
        })
    }
}

/// Borrowed ELF64 that has valid leading identification, a complete fixed
/// header, and a bounded program-header table.
///
/// Construction does not store or allocate a program-header array. Headers are
/// decoded on demand by [`ParsedElf::program_header`] and the iterator.
#[derive(Debug, Clone, Copy)]
pub struct ParsedElf<'a> {
    bytes: &'a [u8],
    header: Elf64Header,
    program_header_table_offset: usize,
    program_header_entry_size: usize,
    program_header_count: usize,
    program_header_table_size: usize,
}

impl<'a> ParsedElf<'a> {
    /// Application bytes from which this header was parsed.
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// Decoded ELF64 header.
    pub fn header(&self) -> &Elf64Header {
        &self.header
    }

    /// File offset of the program-header table (0 when there are no headers).
    pub fn program_header_table_offset(&self) -> usize {
        self.program_header_table_offset
    }

    /// Stride between program-header entries in bytes as declared by `e_phentsize`.
    pub fn program_header_entry_size(&self) -> usize {
        self.program_header_entry_size
    }

    /// Validated number of program headers.
    pub fn program_header_count(&self) -> usize {
        self.program_header_count
    }

    /// Total byte size of the program-header table as declared on disk.
    pub fn program_header_table_size(&self) -> usize {
        self.program_header_table_size
    }

    /// Decode program header `index`, or `None` if it is out of range.
    pub fn program_header(&self, index: usize) -> Option<ProgramHeader> {
        if index >= self.program_header_count {
            return None;
        }
        let offset = self
            .program_header_table_offset
            .checked_add(index.checked_mul(self.program_header_entry_size)?)?;
        ProgramHeader::from_bytes(self.bytes, offset)
    }

    /// Iterate over all program headers in file order.
    pub fn program_headers(&self) -> ProgramHeaderIter<'a> {
        ProgramHeaderIter {
            parsed: *self,
            index: 0,
        }
    }
}

/// Iterator over the program headers of a [`ParsedElf`].
#[derive(Debug, Clone)]
pub struct ProgramHeaderIter<'a> {
    parsed: ParsedElf<'a>,
    index: usize,
}

impl Iterator for ProgramHeaderIter<'_> {
    type Item = ProgramHeader;

    fn next(&mut self) -> Option<Self::Item> {
        if self.index >= self.parsed.program_header_count {
            return None;
        }
        let header = self.parsed.program_header(self.index)?;
        self.index += 1;
        Some(header)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self
            .parsed
            .program_header_count
            .saturating_sub(self.index);
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for ProgramHeaderIter<'_> {
    fn len(&self) -> usize {
        self.parsed
            .program_header_count
            .saturating_sub(self.index)
    }
}

/// Parse an ELF64 header and validate the bounds of its program-header table.
///
/// Rejections here are limited to identification/header/table issues:
///
/// * truncated magic or header -> [`ElfError::Truncated`];
/// * bad magic -> [`ElfError::InvalidMagic`];
/// * class/data/version mismatch -> corresponding unsupported error;
/// * table offset/entry size/arithmetic -> [`ElfError::InvalidProgramHeaderTable`];
/// * table extends past the input -> [`ElfError::Truncated`].
pub fn parse_elf64(bytes: &[u8]) -> Result<ParsedElf<'_>, ElfError> {
    let available = bytes.len().min(ELF_MAGIC.len());
    if bytes.get(..available) != Some(&ELF_MAGIC[..available]) {
        return Err(ElfError::InvalidMagic);
    }
    if available < ELF_MAGIC.len() {
        return Err(ElfError::Truncated);
    }
    if bytes.len() < ELF64_HEADER_SIZE {
        return Err(ElfError::Truncated);
    }

    if bytes[4] != ELFCLASS64 {
        return Err(ElfError::UnsupportedClass);
    }
    if bytes[5] != ELFDATA2LSB {
        return Err(ElfError::UnsupportedEndianness);
    }
    if bytes[6] != 1 {
        return Err(ElfError::UnsupportedVersion);
    }

    let header = Elf64Header {
        os_abi: bytes[7],
        abi_version: bytes[8],
        e_type: read_u16_le(bytes, 16).ok_or(ElfError::Truncated)?,
        e_machine: read_u16_le(bytes, 18).ok_or(ElfError::Truncated)?,
        e_version: read_u32_le(bytes, 20).ok_or(ElfError::Truncated)?,
        e_entry: read_u64_le(bytes, 24).ok_or(ElfError::Truncated)?,
        e_phoff: read_u64_le(bytes, 32).ok_or(ElfError::Truncated)?,
        e_shoff: read_u64_le(bytes, 40).ok_or(ElfError::Truncated)?,
        e_flags: read_u32_le(bytes, 48).ok_or(ElfError::Truncated)?,
        e_ehsize: read_u16_le(bytes, 52).ok_or(ElfError::Truncated)?,
        e_phentsize: read_u16_le(bytes, 54).ok_or(ElfError::Truncated)?,
        e_phnum: read_u16_le(bytes, 56).ok_or(ElfError::Truncated)?,
        e_shentsize: read_u16_le(bytes, 58).ok_or(ElfError::Truncated)?,
        e_shnum: read_u16_le(bytes, 60).ok_or(ElfError::Truncated)?,
        e_shstrndx: read_u16_le(bytes, 62).ok_or(ElfError::Truncated)?,
    };

    if header.e_version != 1 {
        return Err(ElfError::UnsupportedVersion);
    }
    if header.e_ehsize as usize != ELF64_HEADER_SIZE {
        return Err(ElfError::InvalidHeader);
    }
    if header.e_phnum == PN_XNUM {
        return Err(ElfError::UnsupportedExtendedNumbering);
    }
    if header.e_phnum as usize > super::MAX_PROGRAM_HEADERS {
        return Err(ElfError::TooManyProgramHeaders);
    }

    if header.e_phnum == 0 {
        if header.e_phoff != 0 {
            return Err(ElfError::InvalidProgramHeaderTable);
        }
        return Ok(ParsedElf {
            bytes,
            header,
            program_header_table_offset: 0,
            program_header_entry_size: 0,
            program_header_count: 0,
            program_header_table_size: 0,
        });
    }

    if header.e_phoff == 0 || (header.e_phentsize as usize) < ELF64_PROGRAM_HEADER_SIZE {
        return Err(ElfError::InvalidProgramHeaderTable);
    }

    let table_size = (header.e_phentsize as u64)
        .checked_mul(header.e_phnum as u64)
        .ok_or(ElfError::InvalidProgramHeaderTable)?;
    let table_end = header
        .e_phoff
        .checked_add(table_size)
        .ok_or(ElfError::InvalidProgramHeaderTable)?;
    if table_end > bytes.len() as u64 {
        return Err(ElfError::Truncated);
    }
    let program_header_table_offset =
        usize::try_from(header.e_phoff).map_err(|_| ElfError::InvalidProgramHeaderTable)?;
    let program_header_table_size =
        usize::try_from(table_size).map_err(|_| ElfError::InvalidProgramHeaderTable)?;

    Ok(ParsedElf {
        bytes,
        header,
        program_header_table_offset,
        program_header_entry_size: header.e_phentsize as usize,
        program_header_count: header.e_phnum as usize,
        program_header_table_size,
    })
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let slice = bytes.get(offset..end)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3],
    ]))
}

fn read_u64_le(bytes: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let slice = bytes.get(offset..end)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}
