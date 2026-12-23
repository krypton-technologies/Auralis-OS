//! Memory-mapping boundary for the ELF64 loader.
//!
//! The loader never installs page tables itself. It expresses all address-space
//! mutations through [`MemoryMapper`], which a future kernel/userspace backend
//! must implement using real process-memory primitives. No such backend exists
//! in this repository; tests use an in-memory mock mapper.
//!
//! Security contract for implementations:
//!
//! * `map` creates a zero-filled, page-aligned mapping at the exact requested
//!   virtual address and rejects overlaps and writable+executable permissions;
//! * `write` and `zero` only touch mapped, writable memory;
//! * `protect` changes permissions on an existing mapping, rejects
//!   writable+executable permissions, and cannot be used to map new memory;
//! * `unmap` removes an existing page-aligned mapping.
//!
//! The loader always maps `PT_LOAD` pages as read/write, non-executable while
//! file bytes and zero fill are copied, then applies the final permissions with
//! `protect`. Arbitrary file contents are therefore never mapped directly into
//! executable memory.

use super::plan::StackPlan;
use super::{ElfError, PAGE_SIZE};
use core::fmt;

/// Maximum number of mapped regions tracked for one image: up to
/// [`super::MAX_LOAD_SEGMENTS`] image segments plus one stack region.
pub const MAX_MAPPED_REGIONS: usize = super::MAX_LOAD_SEGMENTS + 1;

/// Memory access permissions for a mapped region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Permissions {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl Permissions {
    /// No access.
    pub const NONE: Self = Self {
        read: false,
        write: false,
        execute: false,
    };
    /// Read-only.
    pub const READ: Self = Self {
        read: true,
        write: false,
        execute: false,
    };
    /// Write-only.
    pub const WRITE: Self = Self {
        read: false,
        write: true,
        execute: false,
    };
    /// Execute-only.
    pub const EXECUTE: Self = Self {
        read: false,
        write: false,
        execute: true,
    };
    /// Read/write, non-executable (used for data copy and initial mapping).
    pub const READ_WRITE: Self = Self {
        read: true,
        write: true,
        execute: false,
    };
    /// Read/execute (normal executable code).
    pub const READ_EXECUTE: Self = Self {
        read: true,
        write: false,
        execute: true,
    };

    /// Decode ELF `p_flags` permission bits (`PF_R`, `PF_W`, `PF_X`).
    ///
    /// Returns `None` when no permission bit is set or when unknown flag bits
    /// are present. The returned value may represent writable+executable;
    /// callers must check [`Permissions::is_safe`] before mapping.
    pub fn from_elf_flags(flags: u32) -> Option<Self> {
        const PF_X: u32 = 1;
        const PF_W: u32 = 2;
        const PF_R: u32 = 4;
        if flags == 0 || (flags & !(PF_R | PF_W | PF_X)) != 0 {
            return None;
        }
        Some(Self {
            read: (flags & PF_R) != 0,
            write: (flags & PF_W) != 0,
            execute: (flags & PF_X) != 0,
        })
    }

    /// Whether the permissions avoid the unsafe writable+executable pair.
    pub fn is_safe(&self) -> bool {
        !(self.write && self.execute)
    }

    /// Whether no access at all is granted.
    pub fn is_none(&self) -> bool {
        !self.read && !self.write && !self.execute
    }
}

/// Address-space operations required by the ELF64 loader.
///
/// Implementations must follow the module-level security contract. This crate
/// intentionally provides no real kernel implementation.
pub trait MemoryMapper {
    /// Backend-specific error.
    type Error;

    /// Map a zero-filled, page-aligned region `[vaddr, vaddr + len)` with the
    /// requested initial permissions. Must reject unaligned/empty/overlapping
    /// ranges and writable+executable permissions.
    fn map(&mut self, vaddr: u64, len: u64, permissions: Permissions) -> Result<(), Self::Error>;

    /// Unmap a page-aligned region previously mapped with [`MemoryMapper::map`].
    fn unmap(&mut self, vaddr: u64, len: u64) -> Result<(), Self::Error>;

    /// Copy `data` into mapped writable memory starting at `vaddr`.
    fn write(&mut self, vaddr: u64, data: &[u8]) -> Result<(), Self::Error>;

    /// Zero `len` bytes of mapped writable memory starting at `vaddr`.
    fn zero(&mut self, vaddr: u64, len: u64) -> Result<(), Self::Error>;

    /// Apply final permissions to an existing page-aligned mapping.
    fn protect(
        &mut self,
        vaddr: u64,
        len: u64,
        permissions: Permissions,
    ) -> Result<(), Self::Error>;
}

/// Error returned by the mapping/loading pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadError<E> {
    /// ELF parsing, validation, planning, or stack-layout failure.
    Elf(ElfError),
    /// Failure reported by the caller-supplied [`MemoryMapper`].
    Mapper(E),
}

impl<E: fmt::Display> fmt::Display for LoadError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Elf(error) => write!(f, "{error}"),
            LoadError::Mapper(error) => write!(f, "memory mapper error: {error}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> core::error::Error for LoadError<E> {}

impl<E> From<ElfError> for LoadError<E> {
    fn from(error: ElfError) -> Self {
        LoadError::Elf(error)
    }
}

/// Metadata for one mapped region recorded by the loader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MappedRegion {
    pub vaddr: u64,
    pub len: u64,
    pub permissions: Permissions,
}

impl MappedRegion {
    const EMPTY: Self = Self {
        vaddr: 0,
        len: 0,
        permissions: Permissions::NONE,
    };
}

/// Record of all regions mapped for one prepared ELF image.
///
/// A [`MappedElf`] only describes mappings made through a caller-supplied
/// mapper. It is not evidence that a process exists or that code ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedElf {
    regions: [MappedRegion; MAX_MAPPED_REGIONS],
    region_count: usize,
    entry: u64,
    image_start: u64,
    image_end: u64,
    program_header_vaddr: Option<u64>,
    program_header_entry_size: u64,
    program_header_count: u64,
    stack: StackPlan,
    stack_mapped: bool,
}

impl MappedElf {
    pub(crate) fn new(
        entry: u64,
        image_start: u64,
        image_end: u64,
        program_header_vaddr: Option<u64>,
        program_header_entry_size: u64,
        program_header_count: u64,
        stack: StackPlan,
    ) -> Self {
        Self {
            regions: [MappedRegion::EMPTY; MAX_MAPPED_REGIONS],
            region_count: 0,
            entry,
            image_start,
            image_end,
            program_header_vaddr,
            program_header_entry_size,
            program_header_count,
            stack,
            stack_mapped: false,
        }
    }

    /// Entry virtual address from the ELF header.
    pub fn entry(&self) -> u64 {
        self.entry
    }

    /// Lowest mapped image page (inclusive).
    pub fn image_start(&self) -> u64 {
        self.image_start
    }

    /// Highest mapped image page (exclusive).
    pub fn image_end(&self) -> u64 {
        self.image_end
    }

    /// Virtual address of the mapped program-header table, if covered by a
    /// `PT_LOAD` segment.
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

    /// Stack reservation planned for this image.
    pub fn stack(&self) -> StackPlan {
        self.stack
    }

    /// Mapped regions in mapping order (image segments, then stack if set up).
    pub fn regions(&self) -> &[MappedRegion] {
        &self.regions[..self.region_count]
    }

    /// Whether the initial stack has been mapped by
    /// [`super::setup_initial_stack`].
    pub fn stack_mapped(&self) -> bool {
        self.stack_mapped
    }

    pub(crate) fn record_region(
        &mut self,
        vaddr: u64,
        len: u64,
        permissions: Permissions,
    ) -> Result<(), ElfError> {
        if self.region_count >= MAX_MAPPED_REGIONS
            || vaddr == 0
            || vaddr % PAGE_SIZE != 0
            || len == 0
            || len % PAGE_SIZE != 0
            || !permissions.is_safe()
        {
            return Err(ElfError::RegionLimitExceeded);
        }
        self.regions[self.region_count] = MappedRegion {
            vaddr,
            len,
            permissions,
        };
        self.region_count += 1;
        Ok(())
    }

    pub(crate) fn set_last_permissions(&mut self, permissions: Permissions) {
        if self.region_count > 0 {
            let index = self.region_count - 1;
            self.regions[index].permissions = permissions;
        }
    }

    pub(crate) fn remove_last_region(&mut self) -> Option<MappedRegion> {
        if self.region_count == 0 {
            return None;
        }
        self.region_count -= 1;
        let region = self.regions[self.region_count];
        self.regions[self.region_count] = MappedRegion::EMPTY;
        Some(region)
    }

    pub(crate) fn set_stack_mapped(&mut self, mapped: bool) {
        self.stack_mapped = mapped;
    }

    /// Unmap every recorded region in reverse order through `mapper`.
    ///
    /// If an unmap fails, the remaining regions are still unmapped
    /// best-effort and the first error is returned. Consuming `self` prevents
    /// accidental reuse of stale mapping metadata.
    pub fn release<E>(self, mapper: &mut impl MemoryMapper<Error = E>) -> Result<(), E> {
        let mut first_error = None;
        let mut index = self.region_count;
        while index > 0 {
            index -= 1;
            let region = self.regions[index];
            if let Err(error) = mapper.unmap(region.vaddr, region.len) {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}
