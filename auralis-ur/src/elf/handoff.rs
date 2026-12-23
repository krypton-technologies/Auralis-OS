//! Initial user-stack layout and execution-handoff interface.
//!
//! [`setup_initial_stack`] maps a non-executable stack through [`MemoryMapper`]
//! and lays out a Linux-x86_64-style initial stack: `argc`, `argv` pointers,
//! `envp` pointers, an auxiliary vector, and NUL-terminated argument/environment
//! strings. [`ExecutionHandoff`] is the boundary a future kernel/userspace
//! backend must implement to enter user mode; this crate supplies no real
//! implementation and executes nothing.

use super::memory::{LoadError, MappedElf, MemoryMapper, Permissions};
use super::{ElfError, PAGE_SIZE};

/// `AT_NULL` — end of auxiliary vector.
pub const AT_NULL: u64 = 0;
/// `AT_PHDR` — virtual address of program headers in memory.
pub const AT_PHDR: u64 = 3;
/// `AT_PHENT` — size of one program-header entry.
pub const AT_PHENT: u64 = 4;
/// `AT_PHNUM` — number of program headers.
pub const AT_PHNUM: u64 = 5;
/// `AT_PAGESZ` — system page size.
pub const AT_PAGESZ: u64 = 6;
/// `AT_BASE` — interpreter base address (zero: no interpreter).
pub const AT_BASE: u64 = 7;
/// `AT_FLAGS` — processor-specific flags (zero).
pub const AT_FLAGS: u64 = 8;
/// `AT_ENTRY` — executable entry point.
pub const AT_ENTRY: u64 = 9;

/// Initial register/entry state for a prepared user process.
///
/// `stack_pointer` points at `argc` on the prepared stack and is 16-byte
/// aligned. This value has not been loaded into any CPU; a real
/// [`ExecutionHandoff`] would perform the ring-3 transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryState {
    /// Instruction pointer for user-mode entry (`e_entry`).
    pub entry: u64,
    /// Initial `%rsp`, 16-byte aligned, pointing at `argc`.
    pub stack_pointer: u64,
    /// Number of `argv` strings.
    pub argument_count: u64,
    /// Number of environment strings.
    pub environment_count: u64,
    /// Address of the `argv[0]` pointer slot (NULL-terminated array).
    pub argv_pointer: u64,
    /// Address of the `envp[0]` pointer slot (NULL-terminated array).
    pub envp_pointer: u64,
    /// Address of the first auxiliary-vector `(type, value)` pair.
    pub auxv_pointer: u64,
    /// Lowest usable stack address.
    pub stack_bottom: u64,
    /// Highest usable stack address (exclusive).
    pub stack_top: u64,
}

/// Responsibility boundary for actually entering user mode.
///
/// No production implementation exists in this repository. A future backend
/// must combine the mapped address space, a ring-3 code/data segment setup,
/// user-mode page permissions, syscall/interrupt entry, and process isolation
/// before calling `enter`. Implementing this trait does not by itself make the
/// runtime registry report `linux-elf-native` as available.
pub trait ExecutionHandoff {
    /// Backend-specific error.
    type Error;

    /// Transfer control to `state.entry` with the prepared user stack.
    fn enter(&mut self, state: &EntryState) -> Result<(), Self::Error>;
}

struct StackLayout {
    rsp: u64,
    strings_base: u64,
    argv_pointer: u64,
    envp_pointer: u64,
    auxv_pointer: u64,
    argument_count: u64,
    environment_count: u64,
}

/// Map the configured stack, write the initial stack image, and return the
/// entry state.
///
/// Arguments are placed verbatim on the stack; `argv[0]` is not synthesized.
/// Environment entries must have the form `KEY=VALUE` with a non-empty key.
/// Interior NUL bytes are rejected.
///
/// Auxiliary vector entries written are `AT_PHDR` (when the program-header
/// table is covered by a loaded segment), `AT_PHENT`, `AT_PHNUM`, `AT_PAGESZ`,
/// `AT_BASE` (0), `AT_FLAGS` (0), `AT_ENTRY`, and `AT_NULL`. `AT_RANDOM` is
/// intentionally **not** supplied: there is no kernel entropy source yet, and
/// the loader will not fabricate security-sensitive random bytes.
pub fn setup_initial_stack<E>(
    mapped: &mut MappedElf,
    mapper: &mut impl MemoryMapper<Error = E>,
    args: &[&str],
    env: &[&str],
) -> Result<EntryState, LoadError<E>> {
    if mapped.stack_mapped() {
        return Err(LoadError::Elf(ElfError::StackAlreadySetup));
    }

    let stack = mapped.stack();
    let layout = compute_layout(mapped, stack.bottom, stack.top, stack.size, args, env)
        .map_err(LoadError::Elf)?;

    if let Err(error) = mapper.map(stack.bottom, stack.size, Permissions::READ_WRITE) {
        return Err(LoadError::Mapper(error));
    }
    if let Err(error) = mapped.record_region(stack.bottom, stack.size, Permissions::READ_WRITE) {
        let _ = mapper.unmap(stack.bottom, stack.size);
        return Err(LoadError::Elf(error));
    }

    if let Err(error) = write_stack(mapped, &layout, args, env, mapper) {
        let _ = mapped.remove_last_region();
        let _ = mapper.unmap(stack.bottom, stack.size);
        return Err(LoadError::Mapper(error));
    }
    mapped.set_stack_mapped(true);

    Ok(EntryState {
        entry: mapped.entry(),
        stack_pointer: layout.rsp,
        argument_count: layout.argument_count,
        environment_count: layout.environment_count,
        argv_pointer: layout.argv_pointer,
        envp_pointer: layout.envp_pointer,
        auxv_pointer: layout.auxv_pointer,
        stack_bottom: stack.bottom,
        stack_top: stack.top,
    })
}

fn compute_layout(
    mapped: &MappedElf,
    stack_bottom: u64,
    stack_top: u64,
    stack_size: u64,
    args: &[&str],
    env: &[&str],
) -> Result<StackLayout, ElfError> {
    validate_arguments(args, env)?;

    let argument_count = u64::try_from(args.len()).map_err(|_| ElfError::StackOverflow)?;
    let environment_count = u64::try_from(env.len()).map_err(|_| ElfError::StackOverflow)?;

    let mut string_bytes = 0u64;
    for text in args.iter().chain(env.iter()) {
        let len = u64::try_from(text.len()).map_err(|_| ElfError::StackOverflow)?;
        string_bytes = string_bytes
            .checked_add(len)
            .and_then(|value| value.checked_add(1))
            .ok_or(ElfError::StackOverflow)?;
    }
    if string_bytes > stack_size {
        return Err(ElfError::StackOverflow);
    }
    let strings_base = stack_top
        .checked_sub(string_bytes)
        .ok_or(ElfError::StackOverflow)?;
    if strings_base < stack_bottom {
        return Err(ElfError::StackOverflow);
    }

    let auxv_entries = if mapped.program_header_vaddr().is_some() {
        8u64
    } else {
        7u64
    };
    let words = 1u64
        .checked_add(argument_count)
        .and_then(|value| value.checked_add(1))
        .and_then(|value| value.checked_add(environment_count))
        .and_then(|value| value.checked_add(1))
        .and_then(|value| value.checked_add(auxv_entries.checked_mul(2)?))
        .ok_or(ElfError::StackOverflow)?;
    let data_bytes = words.checked_mul(8).ok_or(ElfError::StackOverflow)?;
    let raw_rsp = strings_base
        .checked_sub(data_bytes)
        .ok_or(ElfError::StackOverflow)?;
    if raw_rsp < stack_bottom {
        return Err(ElfError::StackOverflow);
    }
    let rsp = raw_rsp & !15u64;
    if rsp < stack_bottom {
        return Err(ElfError::StackOverflow);
    }

    let argv_pointer = rsp.checked_add(8).ok_or(ElfError::StackOverflow)?;
    let envp_pointer = argv_pointer
        .checked_add(
            argument_count
                .checked_add(1)
                .and_then(|value| value.checked_mul(8))
                .ok_or(ElfError::StackOverflow)?,
        )
        .ok_or(ElfError::StackOverflow)?;
    let auxv_pointer = envp_pointer
        .checked_add(
            environment_count
                .checked_add(1)
                .and_then(|value| value.checked_mul(8))
                .ok_or(ElfError::StackOverflow)?,
        )
        .ok_or(ElfError::StackOverflow)?;
    let table_end = auxv_pointer
        .checked_add(
            auxv_entries
                .checked_mul(16)
                .ok_or(ElfError::StackOverflow)?,
        )
        .ok_or(ElfError::StackOverflow)?;
    if table_end != rsp.checked_add(data_bytes).ok_or(ElfError::StackOverflow)? {
        return Err(ElfError::InvalidStackLayout);
    }

    Ok(StackLayout {
        rsp,
        strings_base,
        argv_pointer,
        envp_pointer,
        auxv_pointer,
        argument_count,
        environment_count,
    })
}

fn validate_arguments(args: &[&str], env: &[&str]) -> Result<(), ElfError> {
    for arg in args {
        if arg.as_bytes().contains(&0) {
            return Err(ElfError::InvalidStackArgument);
        }
    }
    for entry in env {
        let bytes = entry.as_bytes();
        if bytes.contains(&0) {
            return Err(ElfError::InvalidStackArgument);
        }
        match bytes.iter().position(|&byte| byte == b'=') {
            Some(0) | None => return Err(ElfError::InvalidStackArgument),
            Some(_) => {}
        }
    }
    Ok(())
}

fn write_stack<E>(
    mapped: &MappedElf,
    layout: &StackLayout,
    args: &[&str],
    env: &[&str],
    mapper: &mut impl MemoryMapper<Error = E>,
) -> Result<(), E> {
    let stack = mapped.stack();
    mapper.zero(stack.bottom, stack.size)?;

    // Place argument and environment strings contiguously from the high end
    // of the usable stack upward.
    let mut string_cursor = layout.strings_base;
    for text in args.iter().chain(env.iter()) {
        let bytes = text.as_bytes();
        if !bytes.is_empty() {
            mapper.write(string_cursor, bytes)?;
            string_cursor += bytes.len() as u64;
        }
        mapper.write(string_cursor, &[0])?;
        string_cursor += 1;
    }

    let mut table_cursor = layout.rsp;
    write_u64(mapper, table_cursor, layout.argument_count)?;
    table_cursor += 8;

    let mut pointer_cursor = layout.strings_base;
    for arg in args {
        write_u64(mapper, table_cursor, pointer_cursor)?;
        table_cursor += 8;
        pointer_cursor += arg.len() as u64 + 1;
    }
    write_u64(mapper, table_cursor, 0)?;
    table_cursor += 8;

    for entry in env {
        write_u64(mapper, table_cursor, pointer_cursor)?;
        table_cursor += 8;
        pointer_cursor += entry.len() as u64 + 1;
    }
    write_u64(mapper, table_cursor, 0)?;

    let mut auxv_cursor = layout.auxv_pointer;
    if let Some(phdr_vaddr) = mapped.program_header_vaddr() {
        write_auxv(mapper, &mut auxv_cursor, AT_PHDR, phdr_vaddr)?;
    }
    write_auxv(
        mapper,
        &mut auxv_cursor,
        AT_PHENT,
        mapped.program_header_entry_size(),
    )?;
    write_auxv(
        mapper,
        &mut auxv_cursor,
        AT_PHNUM,
        mapped.program_header_count(),
    )?;
    write_auxv(mapper, &mut auxv_cursor, AT_PAGESZ, PAGE_SIZE)?;
    write_auxv(mapper, &mut auxv_cursor, AT_BASE, 0)?;
    write_auxv(mapper, &mut auxv_cursor, AT_FLAGS, 0)?;
    write_auxv(mapper, &mut auxv_cursor, AT_ENTRY, mapped.entry())?;
    write_auxv(mapper, &mut auxv_cursor, AT_NULL, 0)?;
    Ok(())
}

fn write_auxv<E>(
    mapper: &mut impl MemoryMapper<Error = E>,
    cursor: &mut u64,
    tag: u64,
    value: u64,
) -> Result<(), E> {
    write_u64(mapper, *cursor, tag)?;
    write_u64(mapper, *cursor + 8, value)?;
    *cursor += 16;
    Ok(())
}

fn write_u64<E>(
    mapper: &mut impl MemoryMapper<Error = E>,
    address: u64,
    value: u64,
) -> Result<(), E> {
    mapper.write(address, &value.to_le_bytes())
}
