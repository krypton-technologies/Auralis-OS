//! ELF64 load-plan generation.
//!
//! A [`LoadPlan`] is the validated, allocation-free description of everything
//! the loader will map: page-aligned `PT_LOAD` segments, permissions, file and
//! BSS ranges, the image extent, and the reserved user stack/guard region. It is
//! produced only after [`super::validate_elf64`] accepts the executable.

use super::memory::{LoadError, MappedElf, MemoryMapper, Permissions};
use super::parse::PT_LOAD;
use super::validate::{validate_elf64, ValidatedElf};
use super::{
    ElfError, MAX_LOAD_SEGMENTS, NULL_GUARD_SIZE, PAGE_SIZE, USER_ADDRESS_END,
};

/// Configuration for static ELF64 loading.
///
/// `Default` reserves an 8 MiB stack with a one-page guard below it and allows
/// up to 512 MiB of mapped image pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoaderConfig {
    /// Maximum sum of page-rounded `PT_LOAD` mapping lengths.
    pub max_image_bytes: u64,
    /// Highest usable stack address (exclusive), page-aligned.
    pub stack_top: u64,
    /// Usable stack size in bytes, a non-zero multiple of the page size.
    pub stack_size: u64,
    /// Unmapped guard size below the stack, a non-zero multiple of the page
    /// size.
    pub stack_guard_size: u64,
}

impl Default for LoaderConfig {
    fn default() -> Self {
        Self {
            max_image_bytes: super::DEFAULT_MAX_IMAGE_BYTES,
            stack_top: super::DEFAULT_STACK_TOP,
            stack_size: super::DEFAULT_STACK_SIZE,
            stack_guard_size: super::DEFAULT_STACK_GUARD_SIZE,
        }
    }
}

/// Reserved initial user stack layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackPlan {
    /// Highest address of the usable stack (exclusive), page-aligned.
    pub top: u64,
    /// Lowest address of the usable stack (inclusive), page-aligned.
    pub bottom: u64,
    /// Usable stack size in bytes (multiple of the page size).
    pub size: u64,
    /// Lowest address of the unmapped guard region (inclusive).
    pub guard_bottom: u64,
    /// Guard-region size in bytes, left unmapped below the stack.
    pub guard_size: u64,
}

impl StackPlan {
    /// Total address range reserved for the stack plus its guard.
    pub fn reserved_start(&self) -> u64 {
        self.guard_bottom
    }

    /// Exclusive end of the reserved stack range.
    pub fn reserved_end(&self) -> u64 {
        self.top
    }
}

/// One page-aligned `PT_LOAD` mapping in a [`LoadPlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadSegment {
    /// Exact segment start virtual address (`p_vaddr`).
    pub vaddr: u64,
    /// Segment memory size (`p_memsz`).
    pub memsz: u64,
    /// File offset of segment contents (`p_offset`).
    pub file_offset: u64,
    /// File-backed size (`p_filesz`).
    pub filesz: u64,
    /// Page-aligned mapping start (`align_down(p_vaddr)`).
    pub map_start: u64,
    /// Page-rounded mapping length.
    pub map_len: u64,
    /// Final page permissions.
    pub permissions: Permissions,
    /// Start of the zero-filled BSS tail (`p_vaddr + p_filesz`).
    pub bss_start: u64,
    /// BSS size in bytes (`p_memsz - p_filesz`).
    pub bss_len: u64,
}

impl LoadSegment {
    /// Exclusive end of the page mapping.
    pub fn map_end(&self) -> u64 {
        self.map_start.saturating_add(self.map_len)
    }
}

const EMPTY_SEGMENT: LoadSegment = LoadSegment {
    vaddr: 0,
    memsz: 0,
    file_offset: 0,
    filesz: 0,
    map_start: 0,
    map_len: 0,
    permissions: Permissions::NONE,
    bss_start: 0,
    bss_len: 0,
};

/// Validated, allocation-free plan for mapping a static ELF64 executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadPlan {
    segments: [LoadSegment; MAX_LOAD_SEGMENTS],
    segment_count: usize,
    entry: u64,
    image_start: u64,
    image_end: u64,
    total_image_bytes: u64,
    program_header_vaddr: Option<u64>,
    program_header_entry_size: u64,
    program_header_count: u64,
    stack: StackPlan,
    max_image_bytes: u64,
}

impl LoadPlan {
    /// Entry virtual address.
    pub fn entry(&self) -> u64 {
        self.entry
    }

    /// Number of loadable segments in the plan.
    pub fn segment_count(&self) -> usize {
        self.segment_count
    }

    /// Loadable segments in file order.
    pub fn segments(&self) -> &[LoadSegment] {
        &self.segments[..self.segment_count]
    }

    /// Lowest mapped image page (inclusive).
    pub fn image_start(&self) -> u64 {
        self.image_start
    }

    /// Highest mapped image page (exclusive).
    pub fn image_end(&self) -> u64 {
        self.image_end
    }

    /// Sum of all page-rounded segment mappings.
    pub fn total_image_bytes(&self) -> u64 {
        self.total_image_bytes
    }

    /// Configured image-size limit used for this plan.
    pub fn max_image_bytes(&self) -> u64 {
        self.max_image_bytes
    }

    /// Virtual address of the program-header table if a `PT_LOAD` segment
    /// covers it.
    pub fn program_header_vaddr(&self) -> Option<u64> {
        self.program_header_vaddr
    }

    /// Program-header entry size from the ELF header.
    pub fn program_header_entry_size(&self) -> u64 {
        self.program_header_entry_size
    }

    /// Program-header count from the ELF header.
    pub fn program_header_count(&self) -> u64 {
        self.program_header_count
    }

    /// Reserved stack and guard layout.
    pub fn stack(&self) -> StackPlan {
        self.stack
    }

    /// Map the planned image into a caller-supplied address space.
    ///
    /// Each `PT_LOAD` segment is mapped read/write and non-executable, zeroed,
    /// filled from its bounded file slice (BSS remains zero), and only then
    /// protected with its final permissions. On any failure, mappings made
    /// during this call are released best-effort before returning.
    ///
    /// This does not map the stack, create a process, or transfer control; use
    /// [`super::Elf64Loader::load`] for the full mapping + initial-stack setup
    /// pipeline.
    pub fn map<E>(
        &self,
        bytes: &[u8],
        mapper: &mut impl MemoryMapper<Error = E>,
    ) -> Result<MappedElf, LoadError<E>> {
        let mut mapped = MappedElf::new(
            self.entry,
            self.image_start,
            self.image_end,
            self.program_header_vaddr,
            self.program_header_entry_size,
            self.program_header_count,
            self.stack,
        );

        for segment in self.segments() {
            let data = match segment_file_slice(segment, bytes) {
                Ok(data) => data,
                Err(error) => {
                    let _ = mapped.release(mapper);
                    return Err(LoadError::Elf(error));
                }
            };

            if let Err(error) = mapper.map(segment.map_start, segment.map_len, Permissions::READ_WRITE) {
                let _ = mapped.release(mapper);
                return Err(LoadError::Mapper(error));
            }
            if let Err(error) = mapped.record_region(
                segment.map_start,
                segment.map_len,
                Permissions::READ_WRITE,
            ) {
                let _ = mapper.unmap(segment.map_start, segment.map_len);
                let _ = mapped.release(mapper);
                return Err(LoadError::Elf(error));
            }

            match load_segment(segment, data, mapper) {
                Ok(()) => mapped.set_last_permissions(segment.permissions),
                Err(error) => {
                    let _ = mapped.release(mapper);
                    return Err(LoadError::Mapper(error));
                }
            }
        }

        Ok(mapped)
    }
}

fn segment_file_slice<'a>(
    segment: &LoadSegment,
    bytes: &'a [u8],
) -> Result<&'a [u8], ElfError> {
    let start = usize::try_from(segment.file_offset).map_err(|_| ElfError::SegmentOutOfBounds)?;
    let len = usize::try_from(segment.filesz).map_err(|_| ElfError::SegmentOutOfBounds)?;
    let end = start
        .checked_add(len)
        .ok_or(ElfError::SegmentOutOfBounds)?;
    bytes.get(start..end).ok_or(ElfError::SegmentOutOfBounds)
}

fn load_segment<E>(
    segment: &LoadSegment,
    data: &[u8],
    mapper: &mut impl MemoryMapper<Error = E>,
) -> Result<(), E> {
    // Zero the full page-rounded mapping first so leading/trailing page
    // padding cannot retain stale host memory. Mappers are also required to
    // zero-fill on map; this makes the guarantee explicit.
    mapper.zero(segment.map_start, segment.map_len)?;
    if !data.is_empty() {
        mapper.write(segment.vaddr, data)?;
    }
    if segment.bss_len > 0 {
        mapper.zero(segment.bss_start, segment.bss_len)?;
    }
    // Final permissions (including executable) are applied only after all
    // bytes are in place. A writable+executable request was rejected earlier.
    mapper.protect(segment.map_start, segment.map_len, segment.permissions)
}

/// Validate a parsed ELF64 executable and build its static load plan.
///
/// Convenience wrapper over [`super::parse_elf64`], [`validate_elf64`], and
/// [`build_load_plan`].
pub fn plan_elf64(bytes: &[u8], config: &LoaderConfig) -> Result<LoadPlan, ElfError> {
    let parsed = super::parse_elf64(bytes)?;
    let validated = validate_elf64(&parsed)?;
    build_load_plan(&validated, config)
}

/// Build a [`LoadPlan`] from an already validated ELF64 executable.
pub fn build_load_plan(
    validated: &ValidatedElf<'_>,
    config: &LoaderConfig,
) -> Result<LoadPlan, ElfError> {
    let stack = validate_config(config)?;
    let mut segments = [EMPTY_SEGMENT; MAX_LOAD_SEGMENTS];
    let mut segment_count = 0usize;
    let mut total_image_bytes = 0u64;
    let mut image_start = u64::MAX;
    let mut image_end = 0u64;
    let mut ranges = [(0u64, 0u64); MAX_LOAD_SEGMENTS];

    for phdr in validated.program_headers() {
        if phdr.p_type != PT_LOAD {
            continue;
        }
        if segment_count >= MAX_LOAD_SEGMENTS {
            return Err(ElfError::TooManyLoadSegments);
        }
        let permissions = Permissions::from_elf_flags(phdr.p_flags)
            .ok_or(ElfError::InvalidSegmentHeader)?;
        if !permissions.is_safe() {
            return Err(ElfError::WritableExecutableSegment);
        }
        if phdr.p_memsz == 0 || phdr.p_filesz > phdr.p_memsz {
            return Err(ElfError::InvalidSegmentHeader);
        }
        if phdr.p_vaddr % PAGE_SIZE != phdr.p_offset % PAGE_SIZE && phdr.p_filesz > 0 {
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
        let map_len = map_end - map_start;

        for &(prior_start, prior_end) in &ranges[..segment_count] {
            if map_start < prior_end && prior_start < map_end {
                return Err(ElfError::OverlappingSegments);
            }
        }
        if map_start < stack.reserved_end() && stack.reserved_start() < map_end {
            return Err(ElfError::StackOverlap);
        }

        total_image_bytes = total_image_bytes
            .checked_add(map_len)
            .ok_or(ElfError::ImageTooLarge)?;
        if total_image_bytes > config.max_image_bytes {
            return Err(ElfError::ImageTooLarge);
        }

        let bss_start = phdr
            .p_vaddr
            .checked_add(phdr.p_filesz)
            .ok_or(ElfError::SegmentAddressOverflow)?;
        let bss_len = phdr.p_memsz - phdr.p_filesz;

        segments[segment_count] = LoadSegment {
            vaddr: phdr.p_vaddr,
            memsz: phdr.p_memsz,
            file_offset: phdr.p_offset,
            filesz: phdr.p_filesz,
            map_start,
            map_len,
            permissions,
            bss_start,
            bss_len,
        };
        ranges[segment_count] = (map_start, map_end);
        segment_count += 1;
        if map_start < image_start {
            image_start = map_start;
        }
        if map_end > image_end {
            image_end = map_end;
        }
    }

    if segment_count == 0 {
        return Err(ElfError::NoLoadSegments);
    }
    if image_start == u64::MAX {
        image_start = 0;
    }

    let header = validated.header();
    Ok(LoadPlan {
        segments,
        segment_count,
        entry: header.e_entry,
        image_start,
        image_end,
        total_image_bytes,
        program_header_vaddr: validated.program_header_vaddr(),
        program_header_entry_size: header.e_phentsize as u64,
        program_header_count: header.e_phnum as u64,
        stack,
        max_image_bytes: config.max_image_bytes,
    })
}

/// Validate and materialize a [`LoaderConfig`]'s stack reservation.
pub(crate) fn validate_config(config: &LoaderConfig) -> Result<StackPlan, ElfError> {
    if config.max_image_bytes == 0 {
        return Err(ElfError::InvalidConfig);
    }
    if config.stack_top == 0
        || config.stack_top > USER_ADDRESS_END
        || config.stack_top % PAGE_SIZE != 0
        || config.stack_size == 0
        || config.stack_size % PAGE_SIZE != 0
        || config.stack_guard_size < PAGE_SIZE
        || config.stack_guard_size % PAGE_SIZE != 0
    {
        return Err(ElfError::InvalidConfig);
    }
    let bottom = config
        .stack_top
        .checked_sub(config.stack_size)
        .ok_or(ElfError::InvalidConfig)?;
    let guard_bottom = bottom
        .checked_sub(config.stack_guard_size)
        .ok_or(ElfError::InvalidConfig)?;
    if guard_bottom < NULL_GUARD_SIZE {
        return Err(ElfError::InvalidConfig);
    }
    Ok(StackPlan {
        top: config.stack_top,
        bottom,
        size: config.stack_size,
        guard_bottom,
        guard_size: config.stack_guard_size,
    })
}

fn align_down(value: u64, alignment: u64) -> u64 {
    value & !(alignment - 1)
}

fn align_up(value: u64, alignment: u64) -> Option<u64> {
    let mask = alignment - 1;
    value.checked_add(mask).map(|rounded| rounded & !mask)
}
