//! Native ELF64 x86_64 loader foundation.
//!
//! This module validates statically linked ELF64 `ET_EXEC` executables for
//! `x86_64`, builds a bounded load plan, maps segments through a caller-supplied
//! [`MemoryMapper`], prepares a Linux-style initial user stack, and hands the
//! resulting [`EntryState`] to a caller-supplied [`ExecutionHandoff`].
//!
//! What this module **does**:
//!
//! * parse and structurally validate ELF64 headers and program headers;
//! * reject malformed, overflowing, overlapping, writable+executable, dynamic,
//!   TLS, non-x86_64, non-`ET_EXEC`, and unsupported-OSABI inputs;
//! * compute page-aligned mappings, BSS ranges, permissions, and the entry
//!   check without allocation;
//! * populate a caller-provided address space through [`MemoryMapper`], with
//!   segments mapped non-executable while data is copied and permissions
//!   applied only afterwards (never writable+executable);
//! * lay out argv, envp, auxv, and strings on a non-executable stack;
//! * pass the entry state to an [`ExecutionHandoff`] implementation.
//!
//! What this module **does not do**:
//!
//! * it does not implement kernel paging, privilege transitions, syscalls,
//!   process creation, or sandbox enforcement;
//! * it does not execute any ELF binary on Auralis OS;
//! * it does not add dynamic linking, shared-library loading, PIE/relocation
//!   processing, or TLS setup.
//!
//! Because no real kernel [`MemoryMapper`] or [`ExecutionHandoff`] exists in
//! this repository, the `linux-elf-native` runtime remains
//! `Unavailable(NotImplemented)` in the runtime registry. Detection and even a
//! successful [`LoadPlan`] never imply that an application can be executed.

use core::fmt;

pub mod handoff;
pub mod memory;
pub mod parse;
pub mod plan;
pub mod validate;

pub use handoff::{setup_initial_stack, EntryState, ExecutionHandoff};
pub use memory::{LoadError, MappedElf, MappedRegion, MemoryMapper, Permissions};
pub use parse::{parse_elf64, Elf64Header, ParsedElf, ProgramHeader, ProgramHeaderIter};
pub use plan::{
    build_load_plan, plan_elf64, LoadPlan, LoadSegment, LoaderConfig, StackPlan,
};
pub use validate::{validate_elf64, ValidatedElf};

/// Standard x86_64 page size used by the loader plan.
pub const PAGE_SIZE: u64 = 4096;

/// Low virtual address kept unmapped as a null-pointer guard.
pub const NULL_GUARD_SIZE: u64 = PAGE_SIZE;

/// End (exclusive) of the canonical lower half of x86_64 user address space.
pub const USER_ADDRESS_END: u64 = 0x0000_8000_0000_0000;

/// Largest accepted `p_align` for a loadable segment (1 GiB).
///
/// Alignment values above this are rejected rather than reserving enormous
/// sparse address ranges on low-memory machines.
pub const MAX_SEGMENT_ALIGNMENT: u64 = 1 << 30;

/// Maximum number of program headers parsed or inspected.
pub const MAX_PROGRAM_HEADERS: usize = 128;

/// Maximum number of `PT_LOAD` segments a load plan can hold.
pub const MAX_LOAD_SEGMENTS: usize = 32;

/// Default maximum total mapped image size (512 MiB).
pub const DEFAULT_MAX_IMAGE_BYTES: u64 = 512 * 1024 * 1024;

/// Default top of the initial user stack (one page below the user-space end).
pub const DEFAULT_STACK_TOP: u64 = USER_ADDRESS_END - PAGE_SIZE;

/// Default usable initial stack size (8 MiB).
pub const DEFAULT_STACK_SIZE: u64 = 8 * 1024 * 1024;

/// Default guard size below the initial stack (one page, left unmapped).
pub const DEFAULT_STACK_GUARD_SIZE: u64 = PAGE_SIZE;

/// Errors from parsing, validating, or planning an ELF64 executable.
///
/// These errors are deliberately specific so callers and tests can distinguish
/// malformed input from unsupported features and policy rejections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    /// Input ended before a required header, table, or segment range.
    Truncated,
    /// Leading bytes are not the ELF magic (`7F 45 4C 46`).
    InvalidMagic,
    /// ELF class is not 64-bit (`ELFCLASS64`).
    UnsupportedClass,
    /// ELF data encoding is not little-endian (`ELFDATA2LSB`).
    UnsupportedEndianness,
    /// ELF identification or header version is not 1.
    UnsupportedVersion,
    /// OS/ABI is neither System V (0) nor GNU/Linux (3).
    UnsupportedOsAbi,
    /// ELF type is not a statically linked `ET_EXEC` executable.
    UnsupportedElfType,
    /// Machine is not `EM_X86_64` (62).
    UnsupportedMachine,
    /// A fixed header field was inconsistent (for example `e_ehsize`).
    InvalidHeader,
    /// Program-header table offset, entry size, or arithmetic is invalid.
    InvalidProgramHeaderTable,
    /// Program-header count exceeds [`MAX_PROGRAM_HEADERS`].
    TooManyProgramHeaders,
    /// Extended program/section numbering (`PN_XNUM`/`SHN_XINDEX`) is unsupported.
    UnsupportedExtendedNumbering,
    /// Optional section-header table metadata is invalid or out of bounds.
    InvalidSectionHeaderTable,
    /// Executable has no program headers.
    NoProgramHeaders,
    /// Executable has no `PT_LOAD` segments.
    NoLoadSegments,
    /// More than [`MAX_LOAD_SEGMENTS`] `PT_LOAD` segments were declared.
    TooManyLoadSegments,
    /// A `PT_LOAD` header has invalid sizes, flags, or permissions.
    InvalidSegmentHeader,
    /// A segment requests both write and execute permissions.
    WritableExecutableSegment,
    /// `PT_GNU_STACK` requests an executable stack, which is refused.
    ExecutableStackNotAllowed,
    /// A segment's declared file range lies outside the input.
    SegmentOutOfBounds,
    /// Virtual address arithmetic overflowed `u64`.
    SegmentAddressOverflow,
    /// A segment falls outside the permitted x86_64 user address range or
    /// overlaps the null guard page.
    SegmentOutsideUserAddressSpace,
    /// `p_align` is not a supported power of two.
    InvalidAlignment,
    /// `p_vaddr` and `p_offset` alignment/congruence is inconsistent.
    MisalignedSegment,
    /// Two loadable segments overlap on the same page.
    OverlappingSegments,
    /// Entry point is zero, outside any executable segment, or not file-backed.
    InvalidEntryPoint,
    /// `PT_INTERP` or `PT_DYNAMIC` requires dynamic linking support.
    UnsupportedDynamicLinking,
    /// `PT_TLS` requires thread-local storage setup support.
    UnsupportedTls,
    /// Total mapped image size exceeds the configured limit.
    ImageTooLarge,
    /// A loadable segment or stack region overlaps the stack reservation.
    StackOverlap,
    /// Loader configuration values are zero, unaligned, or out of range.
    InvalidConfig,
    /// Arguments/environment do not fit in the configured stack.
    StackOverflow,
    /// An argument/environment string is invalid (NUL byte or malformed env).
    InvalidStackArgument,
    /// Initial-stack setup was attempted more than once for the same image.
    StackAlreadySetup,
    /// Mapping metadata table is full or the mapping request is invalid.
    RegionLimitExceeded,
    /// Internal stack layout accounting did not match.
    InvalidStackLayout,
}

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            ElfError::Truncated => "ELF input is truncated",
            ElfError::InvalidMagic => "ELF magic is invalid",
            ElfError::UnsupportedClass => "only ELF64 is supported",
            ElfError::UnsupportedEndianness => "only little-endian ELF64 is supported",
            ElfError::UnsupportedVersion => "unsupported ELF version",
            ElfError::UnsupportedOsAbi => "unsupported ELF OS/ABI",
            ElfError::UnsupportedElfType => {
                "only statically linked ET_EXEC ELF executables are supported"
            }
            ElfError::UnsupportedMachine => "only EM_X86_64 executables are supported",
            ElfError::InvalidHeader => "ELF header field is invalid",
            ElfError::InvalidProgramHeaderTable => "ELF program-header table is invalid",
            ElfError::TooManyProgramHeaders => "too many ELF program headers",
            ElfError::UnsupportedExtendedNumbering => {
                "extended ELF header numbering is not supported"
            }
            ElfError::InvalidSectionHeaderTable => "ELF section-header table is invalid",
            ElfError::NoProgramHeaders => "ELF executable has no program headers",
            ElfError::NoLoadSegments => "ELF executable has no loadable segments",
            ElfError::TooManyLoadSegments => "too many ELF loadable segments",
            ElfError::InvalidSegmentHeader => "ELF loadable segment header is invalid",
            ElfError::WritableExecutableSegment => {
                "ELF segment requests writable and executable permissions"
            }
            ElfError::ExecutableStackNotAllowed => "executable ELF stack is not allowed",
            ElfError::SegmentOutOfBounds => "ELF segment range is outside the file",
            ElfError::SegmentAddressOverflow => "ELF segment virtual address overflow",
            ElfError::SegmentOutsideUserAddressSpace => {
                "ELF segment is outside the user address space"
            }
            ElfError::InvalidAlignment => "ELF segment alignment is invalid",
            ElfError::MisalignedSegment => "ELF segment address and file offset are misaligned",
            ElfError::OverlappingSegments => "ELF loadable segments overlap",
            ElfError::InvalidEntryPoint => "ELF entry point is invalid",
            ElfError::UnsupportedDynamicLinking => {
                "dynamic ELF executables and shared objects are not supported"
            }
            ElfError::UnsupportedTls => "ELF thread-local storage is not supported",
            ElfError::ImageTooLarge => "ELF image exceeds the configured size limit",
            ElfError::StackOverlap => "ELF image overlaps the configured stack region",
            ElfError::InvalidConfig => "loader configuration is invalid",
            ElfError::StackOverflow => "initial stack layout exceeds the stack region",
            ElfError::InvalidStackArgument => "initial stack argument or environment is invalid",
            ElfError::StackAlreadySetup => "initial stack was already set up for this image",
            ElfError::RegionLimitExceeded => "mapped-region record limit exceeded",
            ElfError::InvalidStackLayout => "internal initial stack layout mismatch",
        };
        f.write_str(message)
    }
}

impl core::error::Error for ElfError {}

/// High-level ELF64 loader facade.
///
/// The loader is stateless; all configuration is passed per call. `load`
/// populates a caller-supplied address space abstraction and prepares the
/// initial stack. It never performs a CPU privilege transition or executes
/// guest code itself.
pub struct Elf64Loader;

impl Elf64Loader {
    /// Parse, validate, and generate a load plan without performing I/O.
    pub fn plan(bytes: &[u8], config: &LoaderConfig) -> Result<LoadPlan, ElfError> {
        plan_elf64(bytes, config)
    }

    /// Parse, validate, plan, and map an ELF64 executable into `mapper`, then
    /// prepare the initial stack for `args` and `env`.
    ///
    /// The returned [`PreparedProcess`] has **not** started executing. Call
    /// [`PreparedProcess::enter`] to pass the entry state to a caller-provided
    /// [`ExecutionHandoff`]. If mapping or stack setup fails, any mappings made
    /// during this call are released best-effort before returning.
    pub fn load<E>(
        bytes: &[u8],
        config: &LoaderConfig,
        args: &[&str],
        env: &[&str],
        mapper: &mut impl MemoryMapper<Error = E>,
    ) -> Result<PreparedProcess, LoadError<E>> {
        let plan = Self::plan(bytes, config).map_err(LoadError::Elf)?;
        let mut mapped = plan.map(bytes, mapper)?;
        match setup_initial_stack(&mut mapped, mapper, args, env) {
            Ok(state) => Ok(PreparedProcess { mapped, state }),
            Err(error) => {
                let _ = mapped.release(mapper);
                Err(error)
            }
        }
    }
}

/// A mapped process image and its initial user-mode entry state.
///
/// Holding this value means pages were mapped through a caller-supplied
/// [`MemoryMapper`]; it does not mean a kernel process exists or that any code
/// ran. Call [`PreparedProcess::release`] to unmap the image through the same
/// mapper when tearing down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedProcess {
    /// Mapping metadata returned by the mapper step.
    pub mapped: MappedElf,
    /// Entry point and initial stack state prepared for handoff.
    pub state: EntryState,
}

impl PreparedProcess {
    /// Pass the entry state to a caller-supplied handoff implementation.
    ///
    /// This crate provides no real implementation of [`ExecutionHandoff`];
    /// `enter` simply calls the supplied object's `enter` method. A future
    /// kernel/userspace backend is responsible for switching to user mode.
    pub fn enter<E>(
        &self,
        handoff: &mut impl ExecutionHandoff<Error = E>,
    ) -> Result<(), E> {
        handoff.enter(&self.state)
    }

    /// Consume this prepared image and unmap all image and stack regions
    /// through `mapper`, in reverse order.
    pub fn release<E>(
        self,
        mapper: &mut impl MemoryMapper<Error = E>,
    ) -> Result<(), E> {
        self.mapped.release(mapper)
    }
}
