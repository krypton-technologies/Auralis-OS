//! Structural validation for ELF64 x86_64 executables.
//!
//! `parse` decodes headers; this layer enforces the loader's supported subset
//! and security invariants before any address-space operation is planned:
//!
//! * `ET_EXEC`, `EM_X86_64`, System V/GNU Linux OSABI;
//! * bounded, non-overlapping, page-aligned `PT_LOAD` mappings in user space;
//! * no writable+executable segment and no executable stack request;
//! * no `PT_INTERP`, `PT_DYNAMIC`, or `PT_TLS` (not supported in Phase 2);
//! * an entry point that lies inside a file-backed executable segment.

use super::memory::Permissions;
use super::parse::{
    ParsedElf, ProgramHeader, ELF64_SECTION_HEADER_SIZE, ELFOSABI_GNU, ELFOSABI_NONE, EM_X86_64,
    ET_EXEC, PF_R, PF_W, PF_X, PT_DYNAMIC, PT_GNU_STACK, PT_INTERP, PT_LOAD, PT_NULL, PT_TLS,
    SHN_XINDEX,
};
use super::{
    ElfError, MAX_LOAD_SEGMENTS, MAX_SEGMENT_ALIGNMENT, NULL_GUARD_SIZE, PAGE_SIZE,
    USER_ADDRESS_END,
};

/// An ELF64 executable that passed structural and security validation.
#[derive(Debug, Clone, Copy)]
pub struct ValidatedElf<'a> {
    parsed: ParsedElf<'a>,
    load_segment_count: usize,
    program_header_vaddr: Option<u64>,
}

impl<'a> ValidatedElf<'a> {
    /// Access the underlying parsed representation.
    pub fn parsed(&self) -> &ParsedElf<'a> {
        &self.parsed
    }

    /// Decoded ELF64 header.
    pub fn header(&self) -> &super::Elf64Header {
        self.parsed.header()
    }

    /// Original file bytes.
    pub fn bytes(&self) -> &'a [u8] {
        self.parsed.bytes()
    }

    /// Number of validated `PT_LOAD` segments.
    pub fn load_segment_count(&self) -> usize {
        self.load_segment_count
    }

    /// Virtual address at which the program-header table is mapped, when a
    /// `PT_LOAD` segment covers its file range.
    pub fn program_header_vaddr(&self) -> Option<u64> {
        self.program_header_vaddr
    }

    /// Iterate over all decoded program headers.
    pub fn program_headers(&self) -> super::ProgramHeaderIter<'a> {
        self.parsed.program_headers()
    }
}

/// Validate a parsed ELF64 executable for the static x86_64 loader.
pub fn validate_elf64<'a>(parsed: &ParsedElf<'a>) -> Result<ValidatedElf<'a>, ElfError> {
    let header = *parsed.header();

    if header.os_abi != ELFOSABI_NONE && header.os_abi != ELFOSABI_GNU {
        return Err(ElfError::UnsupportedOsAbi);
    }
    if header.e_type != ET_EXEC {
        return Err(ElfError::UnsupportedElfType);
    }
    if header.e_machine != EM_X86_64 {
        return Err(ElfError::UnsupportedMachine);
    }
    if header.e_version != 1 {
        return Err(ElfError::UnsupportedVersion);
    }
    if header.e_phnum == 0 {
        return Err(ElfError::NoProgramHeaders);
    }

    validate_section_headers(parsed)?;

    let file_len = parsed.bytes().len() as u64;
    let phdr_table_start = parsed.program_header_table_offset() as u64;
    let phdr_table_size = parsed.program_header_table_size() as u64;
    let phdr_table_end = phdr_table_start
        .checked_add(phdr_table_size)
        .ok_or(ElfError::InvalidProgramHeaderTable)?;

    let mut load_ranges = [(0u64, 0u64); MAX_LOAD_SEGMENTS];
    let mut load_count = 0usize;
    let mut entry_is_valid = false;
    let mut program_header_vaddr = None;

    for phdr in parsed.program_headers() {
        match phdr.p_type {
            PT_NULL => continue,
            PT_LOAD => {
                let (map_start, map_end) =
                    validate_load_header(&phdr, file_len, load_count, &load_ranges[..load_count])?;
                load_ranges[load_count] = (map_start, map_end);
                load_count += 1;

                if (phdr.p_flags & PF_X) != 0 {
                    let file_backed_end = phdr
                        .p_vaddr
                        .checked_add(phdr.p_filesz)
                        .ok_or(ElfError::SegmentAddressOverflow)?;
                    if header.e_entry >= phdr.p_vaddr && header.e_entry < file_backed_end {
                        entry_is_valid = true;
                    }
                }

                if program_header_vaddr.is_none() && phdr.p_filesz > 0 {
                    let segment_file_end = phdr
                        .p_offset
                        .checked_add(phdr.p_filesz)
                        .ok_or(ElfError::SegmentOutOfBounds)?;
                    if phdr_table_start >= phdr.p_offset && phdr_table_end <= segment_file_end {
                        let delta = phdr_table_start - phdr.p_offset;
                        let vaddr = phdr
                            .p_vaddr
                            .checked_add(delta)
                            .ok_or(ElfError::SegmentAddressOverflow)?;
                        program_header_vaddr = Some(vaddr);
                    }
                }
            }
            PT_DYNAMIC | PT_INTERP => return Err(ElfError::UnsupportedDynamicLinking),
            PT_TLS => return Err(ElfError::UnsupportedTls),
            PT_GNU_STACK => {
                if (phdr.p_flags & PF_X) != 0 {
                    return Err(ElfError::ExecutableStackNotAllowed);
                }
            }
            _ => {
                // Non-load metadata segments must still not point outside the
                // file when they declare file-backed bytes.
                if phdr.p_filesz > 0 {
                    let end = phdr
                        .p_offset
                        .checked_add(phdr.p_filesz)
                        .ok_or(ElfError::SegmentOutOfBounds)?;
                    if end > file_len {
                        return Err(ElfError::SegmentOutOfBounds);
                    }
                }
            }
        }
    }

    if load_count == 0 {
        return Err(ElfError::NoLoadSegments);
    }
    if header.e_entry == 0 || !entry_is_valid {
        return Err(ElfError::InvalidEntryPoint);
    }

    Ok(ValidatedElf {
        parsed: *parsed,
        load_segment_count: load_count,
        program_header_vaddr,
    })
}

fn validate_load_header(
    phdr: &ProgramHeader,
    file_len: u64,
    load_count: usize,
    previous_ranges: &[(u64, u64)],
) -> Result<(u64, u64), ElfError> {
    if load_count >= MAX_LOAD_SEGMENTS {
        return Err(ElfError::TooManyLoadSegments);
    }

    if (phdr.p_flags & !(PF_R | PF_W | PF_X)) != 0 || phdr.p_flags == 0 {
        return Err(ElfError::InvalidSegmentHeader);
    }
    let permissions =
        Permissions::from_elf_flags(phdr.p_flags).ok_or(ElfError::InvalidSegmentHeader)?;
    if !permissions.is_safe() {
        return Err(ElfError::WritableExecutableSegment);
    }

    if phdr.p_memsz == 0 || phdr.p_filesz > phdr.p_memsz {
        return Err(ElfError::InvalidSegmentHeader);
    }

    // File range must be fully present. Even a zero-filesz segment must not
    // declare an offset beyond the input.
    if phdr.p_offset > file_len {
        return Err(ElfError::SegmentOutOfBounds);
    }
    let file_end = phdr
        .p_offset
        .checked_add(phdr.p_filesz)
        .ok_or(ElfError::SegmentOutOfBounds)?;
    if file_end > file_len {
        return Err(ElfError::SegmentOutOfBounds);
    }

    // Alignment rules: p_align is 0/1 or a supported power of two; congruent
    // vaddr/offset; file-backed segments must be page-congruent so a mapper can
    // establish the page mapping safely (the loader copies after zeroing).
    if phdr.p_align != 0 && phdr.p_align != 1 {
        if !phdr.p_align.is_power_of_two() || phdr.p_align > MAX_SEGMENT_ALIGNMENT {
            return Err(ElfError::InvalidAlignment);
        }
        if phdr.p_vaddr % phdr.p_align != phdr.p_offset % phdr.p_align {
            return Err(ElfError::InvalidAlignment);
        }
    }
    if phdr.p_filesz > 0 && (phdr.p_vaddr % PAGE_SIZE) != (phdr.p_offset % PAGE_SIZE) {
        return Err(ElfError::MisalignedSegment);
    }

    let end = phdr
        .p_vaddr
        .checked_add(phdr.p_memsz)
        .ok_or(ElfError::SegmentAddressOverflow)?;
    let map_start = align_down(phdr.p_vaddr, PAGE_SIZE);
    let map_end = align_up(end, PAGE_SIZE).ok_or(ElfError::SegmentAddressOverflow)?;
    if map_start < NULL_GUARD_SIZE || map_end > USER_ADDRESS_END {
        return Err(ElfError::SegmentOutsideUserAddressSpace);
    }

    for &(start, prior_end) in previous_ranges {
        if map_start < prior_end && start < map_end {
            return Err(ElfError::OverlappingSegments);
        }
    }

    Ok((map_start, map_end))
}

fn validate_section_headers(parsed: &ParsedElf<'_>) -> Result<(), ElfError> {
    let header = parsed.header();
    let file_len = parsed.bytes().len() as u64;

    if header.e_shoff == 0 {
        if header.e_shnum != 0 || header.e_shstrndx != 0 {
            return Err(ElfError::InvalidSectionHeaderTable);
        }
        return Ok(());
    }

    if header.e_shnum == 0 || header.e_shnum == SHN_XINDEX || header.e_shstrndx == SHN_XINDEX {
        return Err(ElfError::UnsupportedExtendedNumbering);
    }
    if (header.e_shentsize as usize) < ELF64_SECTION_HEADER_SIZE {
        return Err(ElfError::InvalidSectionHeaderTable);
    }
    let table_size = (header.e_shentsize as u64)
        .checked_mul(header.e_shnum as u64)
        .ok_or(ElfError::InvalidSectionHeaderTable)?;
    let table_end = header
        .e_shoff
        .checked_add(table_size)
        .ok_or(ElfError::InvalidSectionHeaderTable)?;
    if table_end > file_len {
        return Err(ElfError::InvalidSectionHeaderTable);
    }
    Ok(())
}

fn align_down(value: u64, alignment: u64) -> u64 {
    value & !(alignment - 1)
}

fn align_up(value: u64, alignment: u64) -> Option<u64> {
    let mask = alignment - 1;
    value.checked_add(mask).map(|rounded| rounded & !mask)
}
