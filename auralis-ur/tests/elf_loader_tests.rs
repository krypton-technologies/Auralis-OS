//! Tests for the `no_std` static ELF64 loader foundation.
//!
//! Real fixtures prove parsing/planning/mapping against `rustc` + `rust-lld`
//! output. All other ELF byte layouts here are constructed in-test (synthetic)
//! to cover specific malformed, overflow, alignment, permission, BSS, and stack
//! cases. No test enters user mode or executes an ELF binary; the mapper and
//! handoff are mocks that only record operations in host memory.

use auralis_ur::elf::handoff::{
    setup_initial_stack, AT_BASE, AT_ENTRY, AT_FLAGS, AT_NULL, AT_PAGESZ, AT_PHDR, AT_PHENT,
    AT_PHNUM,
};
use auralis_ur::elf::{
    build_load_plan, parse_elf64, plan_elf64, validate_elf64, Elf64Loader, ElfError, EntryState,
    ExecutionHandoff, LoadError, LoaderConfig, MemoryMapper, Permissions, PreparedProcess,
    DEFAULT_STACK_GUARD_SIZE, DEFAULT_STACK_SIZE, DEFAULT_STACK_TOP, PAGE_SIZE, USER_ADDRESS_END,
};
use std::path::{Path, PathBuf};

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture_path(name))
        .unwrap_or_else(|error| panic!("could not read fixture {name}: {error}"))
}

// ---------------------------------------------------------------------------
// Test doubles for the memory-mapping and execution-handoff boundaries.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum MockError {
    BadRequest,
    Overlap,
    Unmapped,
    NotWritable,
    UnsafePermissions,
    FailMap,
    FailWrite,
    FailZero,
    FailProtect,
    HandoffFailure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Map {
        vaddr: u64,
        len: u64,
        permissions: Permissions,
    },
    Unmap {
        vaddr: u64,
        len: u64,
    },
    Write {
        vaddr: u64,
        len: usize,
    },
    Zero {
        vaddr: u64,
        len: u64,
    },
    Protect {
        vaddr: u64,
        len: u64,
        permissions: Permissions,
    },
}

#[derive(Debug, Clone)]
struct MockRegion {
    vaddr: u64,
    len: u64,
    permissions: Permissions,
    data: Vec<u8>,
}

#[derive(Debug, Clone)]
struct MockMapper {
    regions: Vec<MockRegion>,
    ops: Vec<Op>,
    map_calls: usize,
    write_calls: usize,
    zero_calls: usize,
    protect_calls: usize,
    unmap_calls: usize,
    fail_at_map_call: Option<usize>,
    fail_at_write_call: Option<usize>,
    fail_at_zero_call: Option<usize>,
    fail_at_protect_call: Option<usize>,
}

impl MockMapper {
    fn new() -> Self {
        Self {
            regions: Vec::new(),
            ops: Vec::new(),
            map_calls: 0,
            write_calls: 0,
            zero_calls: 0,
            protect_calls: 0,
            unmap_calls: 0,
            fail_at_map_call: None,
            fail_at_write_call: None,
            fail_at_zero_call: None,
            fail_at_protect_call: None,
        }
    }

    fn region_at(&self, vaddr: u64) -> Option<&MockRegion> {
        self.regions
            .iter()
            .find(|region| region.vaddr == vaddr)
    }

    fn read_bytes(&self, vaddr: u64, len: usize) -> Option<Vec<u8>> {
        let end = vaddr.checked_add(len as u64)?;
        let region = self.regions.iter().find(|region| {
            vaddr >= region.vaddr && end <= region.vaddr + region.len
        })?;
        let start = (vaddr - region.vaddr) as usize;
        Some(region.data[start..start + len].to_vec())
    }

    fn read_u64(&self, vaddr: u64) -> Option<u64> {
        let bytes = self.read_bytes(vaddr, 8)?;
        Some(u64::from_le_bytes(bytes.try_into().ok()?))
    }

    fn read_c_string(&self, mut vaddr: u64) -> String {
        let mut bytes = Vec::new();
        loop {
            let byte = self.read_bytes(vaddr, 1).expect("string address mapped")[0];
            if byte == 0 {
                break;
            }
            bytes.push(byte);
            vaddr += 1;
        }
        String::from_utf8(bytes).expect("valid UTF-8 test string")
    }

    fn assert_all_permissions_safe(&self) {
        for region in &self.regions {
            assert!(region.permissions.is_safe(), "unsafe mapped permissions");
        }
        for op in &self.ops {
            match op {
                Op::Map { permissions, .. } | Op::Protect { permissions, .. } => {
                    assert!(permissions.is_safe(), "unsafe mapper permission op: {op:?}");
                }
                _ => {}
            }
        }
    }
}

impl MemoryMapper for MockMapper {
    type Error = MockError;

    fn map(&mut self, vaddr: u64, len: u64, permissions: Permissions) -> Result<(), MockError> {
        self.map_calls += 1;
        if self.fail_at_map_call == Some(self.map_calls) {
            return Err(MockError::FailMap);
        }
        if vaddr == 0
            || vaddr % PAGE_SIZE != 0
            || len == 0
            || len % PAGE_SIZE != 0
            || permissions.is_none()
        {
            return Err(MockError::BadRequest);
        }
        if !permissions.is_safe() {
            return Err(MockError::UnsafePermissions);
        }
        let end = vaddr.checked_add(len).ok_or(MockError::BadRequest)?;
        for region in &self.regions {
            if vaddr < region.vaddr + region.len && region.vaddr < end {
                return Err(MockError::Overlap);
            }
        }
        let size = usize::try_from(len).map_err(|_| MockError::BadRequest)?;
        self.regions.push(MockRegion {
            vaddr,
            len,
            permissions,
            data: vec![0u8; size],
        });
        self.ops.push(Op::Map {
            vaddr,
            len,
            permissions,
        });
        Ok(())
    }

    fn unmap(&mut self, vaddr: u64, len: u64) -> Result<(), MockError> {
        self.unmap_calls += 1;
        let index = self
            .regions
            .iter()
            .position(|region| region.vaddr == vaddr && region.len == len)
            .ok_or(MockError::Unmapped)?;
        self.regions.remove(index);
        self.ops.push(Op::Unmap { vaddr, len });
        Ok(())
    }

    fn write(&mut self, vaddr: u64, data: &[u8]) -> Result<(), MockError> {
        self.write_calls += 1;
        if self.fail_at_write_call == Some(self.write_calls) {
            return Err(MockError::FailWrite);
        }
        let end = vaddr
            .checked_add(data.len() as u64)
            .ok_or(MockError::BadRequest)?;
        let region = self
            .regions
            .iter_mut()
            .find(|region| vaddr >= region.vaddr && end <= region.vaddr + region.len)
            .ok_or(MockError::Unmapped)?;
        if !region.permissions.write {
            return Err(MockError::NotWritable);
        }
        let start = (vaddr - region.vaddr) as usize;
        region.data[start..start + data.len()].copy_from_slice(data);
        self.ops.push(Op::Write {
            vaddr,
            len: data.len(),
        });
        Ok(())
    }

    fn zero(&mut self, vaddr: u64, len: u64) -> Result<(), MockError> {
        self.zero_calls += 1;
        if self.fail_at_zero_call == Some(self.zero_calls) {
            return Err(MockError::FailZero);
        }
        let end = vaddr.checked_add(len).ok_or(MockError::BadRequest)?;
        let region = self
            .regions
            .iter_mut()
            .find(|region| vaddr >= region.vaddr && end <= region.vaddr + region.len)
            .ok_or(MockError::Unmapped)?;
        if !region.permissions.write {
            return Err(MockError::NotWritable);
        }
        let start = (vaddr - region.vaddr) as usize;
        let count = usize::try_from(len).map_err(|_| MockError::BadRequest)?;
        region.data[start..start + count].fill(0);
        self.ops.push(Op::Zero { vaddr, len });
        Ok(())
    }

    fn protect(
        &mut self,
        vaddr: u64,
        len: u64,
        permissions: Permissions,
    ) -> Result<(), MockError> {
        self.protect_calls += 1;
        if self.fail_at_protect_call == Some(self.protect_calls) {
            return Err(MockError::FailProtect);
        }
        if vaddr % PAGE_SIZE != 0 || len == 0 || len % PAGE_SIZE != 0 || permissions.is_none() {
            return Err(MockError::BadRequest);
        }
        if !permissions.is_safe() {
            return Err(MockError::UnsafePermissions);
        }
        let region = self
            .regions
            .iter_mut()
            .find(|region| region.vaddr == vaddr && region.len == len)
            .ok_or(MockError::Unmapped)?;
        region.permissions = permissions;
        self.ops.push(Op::Protect {
            vaddr,
            len,
            permissions,
        });
        Ok(())
    }
}

#[derive(Default)]
struct RecordingHandoff {
    entered: Option<EntryState>,
}

impl ExecutionHandoff for RecordingHandoff {
    type Error = MockError;

    fn enter(&mut self, state: &EntryState) -> Result<(), MockError> {
        self.entered = Some(*state);
        Ok(())
    }
}

struct FailingHandoff;

impl ExecutionHandoff for FailingHandoff {
    type Error = MockError;

    fn enter(&mut self, _state: &EntryState) -> Result<(), MockError> {
        Err(MockError::HandoffFailure)
    }
}

// ---------------------------------------------------------------------------
// Synthetic ELF64 builder (constructed in-test, not a toolchain binary).
// ---------------------------------------------------------------------------

const EHDR_SIZE: usize = 64;
const PHDR_SIZE: usize = 56;
const PH0: usize = EHDR_SIZE;
const PH1: usize = EHDR_SIZE + PHDR_SIZE;

const E_TYPE: usize = 16;
const E_MACHINE: usize = 18;
const E_VERSION: usize = 20;
const E_ENTRY: usize = 24;
const E_PHOFF: usize = 32;
const E_SHOFF: usize = 40;
const E_EHSIZE: usize = 52;
const E_PHENTSIZE: usize = 54;
const E_PHNUM: usize = 56;
const E_SHENTSIZE: usize = 58;
const E_SHNUM: usize = 60;
const E_SHSTRNDX: usize = 62;

const P_TYPE: usize = 0;
const P_FLAGS: usize = 4;
const P_OFFSET: usize = 8;
const P_VADDR: usize = 16;
const P_FILESZ: usize = 32;
const P_MEMSZ: usize = 40;
const P_ALIGN: usize = 48;

const RX_VADDR: u64 = 0x0040_1000;
const RX_OFFSET: u64 = 0x1000;
const RX_FILESZ: u64 = 0x100;
const RW_VADDR: u64 = 0x0040_2000;
const RW_OFFSET: u64 = 0x2000;
const RW_FILESZ: u64 = 0x10;
const RW_MEMSZ: u64 = 0x50;
const SYNTHETIC_ENTRY: u64 = RX_VADDR + 0x10;
const SYNTHETIC_FILE_LEN: usize = 0x2010;

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn synthetic_elf64() -> Vec<u8> {
    let mut bytes = vec![0u8; SYNTHETIC_FILE_LEN];
    bytes[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
    bytes[4] = 2; // ELFCLASS64
    bytes[5] = 1; // ELFDATA2LSB
    bytes[6] = 1; // EV_CURRENT
    bytes[7] = 0; // ELFOSABI_NONE

    put_u16(&mut bytes, E_TYPE, 2); // ET_EXEC
    put_u16(&mut bytes, E_MACHINE, 62); // EM_X86_64
    put_u32(&mut bytes, E_VERSION, 1);
    put_u64(&mut bytes, E_ENTRY, SYNTHETIC_ENTRY);
    put_u64(&mut bytes, E_PHOFF, EHDR_SIZE as u64);
    put_u64(&mut bytes, E_SHOFF, 0);
    put_u16(&mut bytes, E_EHSIZE, EHDR_SIZE as u16);
    put_u16(&mut bytes, E_PHENTSIZE, PHDR_SIZE as u16);
    put_u16(&mut bytes, E_PHNUM, 2);
    put_u16(&mut bytes, E_SHENTSIZE, 0);
    put_u16(&mut bytes, E_SHNUM, 0);
    put_u16(&mut bytes, E_SHSTRNDX, 0);

    // PT_LOAD, PF_R | PF_X, one page of file-backed code.
    put_u32(&mut bytes, PH0 + P_TYPE, 1);
    put_u32(&mut bytes, PH0 + P_FLAGS, 4 | 1);
    put_u64(&mut bytes, PH0 + P_OFFSET, RX_OFFSET);
    put_u64(&mut bytes, PH0 + P_VADDR, RX_VADDR);
    put_u64(&mut bytes, PH0 + P_FILESZ, RX_FILESZ);
    put_u64(&mut bytes, PH0 + P_MEMSZ, RX_FILESZ);
    put_u64(&mut bytes, PH0 + P_ALIGN, PAGE_SIZE);

    // PT_LOAD, PF_R | PF_W, 16 file bytes followed by 64 bytes of BSS.
    put_u32(&mut bytes, PH1 + P_TYPE, 1);
    put_u32(&mut bytes, PH1 + P_FLAGS, 4 | 2);
    put_u64(&mut bytes, PH1 + P_OFFSET, RW_OFFSET);
    put_u64(&mut bytes, PH1 + P_VADDR, RW_VADDR);
    put_u64(&mut bytes, PH1 + P_FILESZ, RW_FILESZ);
    put_u64(&mut bytes, PH1 + P_MEMSZ, RW_MEMSZ);
    put_u64(&mut bytes, PH1 + P_ALIGN, PAGE_SIZE);

    bytes[RX_OFFSET as usize..(RX_OFFSET + RX_FILESZ) as usize].fill(0xC3);
    bytes[RW_OFFSET as usize..(RW_OFFSET + RW_FILESZ) as usize].fill(0xA5);
    bytes
}

fn plan_error(bytes: &[u8]) -> ElfError {
    Elf64Loader::plan(bytes, &LoaderConfig::default()).unwrap_err()
}

fn read_auxv(mapper: &MockMapper, mut address: u64) -> Vec<(u64, u64)> {
    let mut entries = Vec::new();
    loop {
        let tag = mapper.read_u64(address).expect("auxv tag mapped");
        let value = mapper.read_u64(address + 8).expect("auxv value mapped");
        entries.push((tag, value));
        address += 16;
        if tag == AT_NULL {
            return entries;
        }
        assert!(entries.len() <= 16, "unterminated auxv");
    }
}

// ---------------------------------------------------------------------------
// Valid ELF64: real toolchain fixture and synthetic BSS fixture.
// ---------------------------------------------------------------------------

#[test]
fn real_elf64_executable_parses_validates_and_plans() {
    let bytes = fixture_bytes("elf64_x86_64_real_executable");

    let parsed = parse_elf64(&bytes).expect("real ELF64 parses");
    assert_eq!(parsed.header().e_type, 2);
    assert_eq!(parsed.header().e_machine, 62);
    assert_eq!(parsed.header().e_entry, 0x201130);
    assert_eq!(parsed.program_header_count(), 4);
    assert_eq!(parsed.program_header_entry_size(), 56);
    assert_eq!(parsed.program_headers().count(), 4);

    let validated = validate_elf64(&parsed).expect("real ELF64 validates");
    assert_eq!(validated.load_segment_count(), 2);
    assert_eq!(validated.program_header_vaddr(), Some(0x200040));

    let plan = build_load_plan(&validated, &LoaderConfig::default()).expect("plan builds");
    assert_eq!(plan.entry(), 0x201130);
    assert_eq!(plan.segment_count(), 2);
    assert_eq!(plan.image_start(), 0x200000);
    assert_eq!(plan.image_end(), 0x202000);
    assert_eq!(plan.total_image_bytes(), 8192);
    assert_eq!(plan.program_header_vaddr(), Some(0x200040));
    assert_eq!(plan.program_header_count(), 4);
    assert_eq!(plan.program_header_entry_size(), 56);

    let segments = plan.segments();
    assert_eq!(segments[0].vaddr, 0x200000);
    assert_eq!(segments[0].file_offset, 0);
    assert_eq!(segments[0].filesz, 288);
    assert_eq!(segments[0].memsz, 288);
    assert_eq!(segments[0].map_start, 0x200000);
    assert_eq!(segments[0].map_len, PAGE_SIZE);
    assert_eq!(segments[0].permissions, Permissions::READ);
    assert_eq!(segments[0].bss_len, 0);

    assert_eq!(segments[1].vaddr, 0x201120);
    assert_eq!(segments[1].file_offset, 0x120);
    assert_eq!(segments[1].filesz, 34);
    assert_eq!(segments[1].memsz, 34);
    assert_eq!(segments[1].map_start, 0x201000);
    assert_eq!(segments[1].map_len, PAGE_SIZE);
    assert_eq!(segments[1].permissions, Permissions::READ_EXECUTE);
    assert_eq!(segments[1].bss_len, 0);

    let stack = plan.stack();
    assert_eq!(stack.top, DEFAULT_STACK_TOP);
    assert_eq!(stack.size, DEFAULT_STACK_SIZE);
    assert_eq!(stack.guard_size, DEFAULT_STACK_GUARD_SIZE);
    assert_eq!(stack.bottom, DEFAULT_STACK_TOP - DEFAULT_STACK_SIZE);
    assert_eq!(stack.guard_bottom, stack.bottom - DEFAULT_STACK_GUARD_SIZE);

    let mut mapper = MockMapper::new();
    let mapped = plan.map(&bytes, &mut mapper).expect("plan maps");
    assert_eq!(mapped.regions().len(), 2);
    assert_eq!(mapped.regions()[0].permissions, Permissions::READ);
    assert_eq!(mapped.regions()[1].permissions, Permissions::READ_EXECUTE);
    assert_eq!(
        mapper.read_bytes(0x201120, 34).unwrap(),
        bytes[0x120..0x142]
    );
    mapper.assert_all_permissions_safe();

    // Every map/protect request was safe, and no file bytes were mapped
    // directly with execute permission.
    for op in &mapper.ops {
        match op {
            Op::Map { permissions, .. } => {
                assert_eq!(*permissions, Permissions::READ_WRITE);
                assert!(!permissions.execute);
                assert!(!permissions.write || !permissions.execute);
            }
            Op::Protect { .. } => {}
            _ => {}
        }
    }
    mapped.release(&mut mapper).expect("release unmaps");
    assert!(mapper.regions.is_empty());
    assert_eq!(mapper.unmap_calls, 2);
}

#[test]
fn load_prepares_real_elf64_and_linux_style_stack_without_executing() {
    let bytes = fixture_bytes("elf64_x86_64_real_executable");
    let args = ["/bin/demo", "arg with spaces"];
    let env = ["A=1", "B=two=three"];
    let mut mapper = MockMapper::new();

    let prepared: PreparedProcess = Elf64Loader::load(
        &bytes,
        &LoaderConfig::default(),
        &args,
        &env,
        &mut mapper,
    )
    .expect("load maps and prepares stack");

    let state = prepared.state;
    assert_eq!(state.entry, 0x201130);
    assert_eq!(state.argument_count, 2);
    assert_eq!(state.environment_count, 2);
    assert_eq!(state.stack_bottom, DEFAULT_STACK_TOP - DEFAULT_STACK_SIZE);
    assert_eq!(state.stack_top, DEFAULT_STACK_TOP);
    assert_eq!(state.stack_pointer % 16, 0);
    assert!(state.stack_pointer >= state.stack_bottom);
    assert!(state.stack_pointer < state.stack_top);
    assert!(prepared.mapped.stack_mapped());
    assert_eq!(prepared.mapped.regions().len(), 3);
    assert_eq!(
        prepared.mapped.regions()[2].vaddr,
        state.stack_bottom
    );
    assert_eq!(prepared.mapped.regions()[2].len, DEFAULT_STACK_SIZE);
    assert_eq!(
        prepared.mapped.regions()[2].permissions,
        Permissions::READ_WRITE
    );
    assert!(mapper.region_at(state.stack_bottom - PAGE_SIZE).is_none());

    // argc followed by NULL-terminated argv pointers and strings.
    assert_eq!(mapper.read_u64(state.stack_pointer), Some(2));
    assert_eq!(state.argv_pointer, state.stack_pointer + 8);
    let argv0 = mapper.read_u64(state.argv_pointer).unwrap();
    let argv1 = mapper.read_u64(state.argv_pointer + 8).unwrap();
    assert_eq!(mapper.read_u64(state.argv_pointer + 16), Some(0));
    assert_eq!(mapper.read_c_string(argv0), "/bin/demo");
    assert_eq!(mapper.read_c_string(argv1), "arg with spaces");
    assert!(argv0 < argv1);
    assert!(argv1 < state.stack_top);

    // NULL-terminated envp pointers and strings.
    let envp0 = mapper.read_u64(state.envp_pointer).unwrap();
    let envp1 = mapper.read_u64(state.envp_pointer + 8).unwrap();
    assert_eq!(mapper.read_u64(state.envp_pointer + 16), Some(0));
    assert_eq!(mapper.read_c_string(envp0), "A=1");
    assert_eq!(mapper.read_c_string(envp1), "B=two=three");
    assert!(envp0 < envp1);

    // Auxiliary vector describes the static image; no AT_RANDOM is invented.
    let auxv = read_auxv(&mapper, state.auxv_pointer);
    assert_eq!(
        auxv,
        vec![
            (AT_PHDR, 0x200040),
            (AT_PHENT, 56),
            (AT_PHNUM, 4),
            (AT_PAGESZ, PAGE_SIZE),
            (AT_BASE, 0),
            (AT_FLAGS, 0),
            (AT_ENTRY, 0x201130),
            (AT_NULL, 0),
        ]
    );
    assert!(!auxv.iter().any(|(tag, _)| *tag == 25)); // AT_RANDOM absent
    mapper.assert_all_permissions_safe();

    // The handoff boundary records the state; it does not run the fixture.
    let mut handoff = RecordingHandoff::default();
    prepared.enter(&mut handoff).expect("mock handoff");
    assert_eq!(handoff.entered, Some(state));

    prepared.release(&mut mapper).expect("release");
    assert!(mapper.regions.is_empty());
    assert_eq!(mapper.unmap_calls, 3);
}

#[test]
fn handoff_errors_propagate() {
    let bytes = fixture_bytes("elf64_x86_64_real_executable");
    let mut mapper = MockMapper::new();
    let prepared =
        Elf64Loader::load(&bytes, &LoaderConfig::default(), &[], &[], &mut mapper).unwrap();
    assert_eq!(
        prepared.enter(&mut FailingHandoff),
        Err(MockError::HandoffFailure)
    );
    prepared.release(&mut mapper).unwrap();
}

#[test]
fn synthetic_elf64_with_bss_maps_data_and_zeroes_bss() {
    let bytes = synthetic_elf64();
    let plan = plan_elf64(&bytes, &LoaderConfig::default()).expect("synthetic ELF plans");
    assert_eq!(plan.segment_count(), 2);
    assert_eq!(plan.total_image_bytes(), 8192);
    assert_eq!(plan.program_header_vaddr(), None);

    let rw = plan.segments()[1];
    assert_eq!(rw.vaddr, RW_VADDR);
    assert_eq!(rw.filesz, RW_FILESZ);
    assert_eq!(rw.memsz, RW_MEMSZ);
    assert_eq!(rw.bss_start, RW_VADDR + RW_FILESZ);
    assert_eq!(rw.bss_len, RW_MEMSZ - RW_FILESZ);
    assert_eq!(rw.permissions, Permissions::READ_WRITE);
    assert_eq!(rw.map_start, RW_VADDR);
    assert_eq!(rw.map_len, PAGE_SIZE);

    let mut mapper = MockMapper::new();
    let prepared = Elf64Loader::load(
        &bytes,
        &LoaderConfig::default(),
        &["/bin/synthetic"],
        &["MODE=test"],
        &mut mapper,
    )
    .expect("synthetic load");

    assert_eq!(
        mapper.read_bytes(RX_VADDR, RX_FILESZ as usize).unwrap(),
        vec![0xC3; RX_FILESZ as usize]
    );
    assert_eq!(
        mapper.read_bytes(RW_VADDR, RW_FILESZ as usize).unwrap(),
        vec![0xA5; RW_FILESZ as usize]
    );
    assert_eq!(
        mapper.read_bytes(RW_VADDR + RW_FILESZ, rw.bss_len as usize).unwrap(),
        vec![0u8; rw.bss_len as usize]
    );
    // Page padding outside p_memsz is also zero.
    let padding_start = RW_VADDR + RW_MEMSZ;
    let padding_len = (rw.map_start + rw.map_len - padding_start) as usize;
    assert_eq!(
        mapper.read_bytes(padding_start, padding_len).unwrap(),
        vec![0u8; padding_len]
    );

    let auxv = read_auxv(&mapper, prepared.state.auxv_pointer);
    assert!(auxv.iter().all(|(tag, _)| *tag != AT_PHDR));
    assert!(auxv.contains(&(AT_PAGESZ, PAGE_SIZE)));
    assert!(auxv.contains(&(AT_ENTRY, SYNTHETIC_ENTRY)));
    assert_eq!(auxv.last(), Some(&(AT_NULL, 0)));

    prepared.release(&mut mapper).unwrap();
    assert!(mapper.regions.is_empty());
}

#[test]
fn validate_and_plan_accept_minimal_empty_args_env() {
    let bytes = synthetic_elf64();
    let mut mapper = MockMapper::new();
    let prepared =
        Elf64Loader::load(&bytes, &LoaderConfig::default(), &[], &[], &mut mapper).unwrap();
    let state = prepared.state;
    assert_eq!(state.argument_count, 0);
    assert_eq!(state.environment_count, 0);
    assert_eq!(mapper.read_u64(state.stack_pointer), Some(0));
    assert_eq!(mapper.read_u64(state.argv_pointer), Some(0));
    assert_eq!(mapper.read_u64(state.envp_pointer), Some(0));
    assert_eq!(mapper.read_u64(state.auxv_pointer), Some(AT_PHENT));
    prepared.release(&mut mapper).unwrap();
}

// ---------------------------------------------------------------------------
// Malformed / unsupported ELF inputs.
// ---------------------------------------------------------------------------

#[test]
fn parser_rejects_magic_truncation_class_and_section_metadata() {
    assert_eq!(plan_error(&[]), ElfError::Truncated);
    assert_eq!(plan_error(&[0x7F, b'E', b'L']), ElfError::Truncated);
    let mut bytes = synthetic_elf64();
    bytes[0] = 0;
    assert_eq!(plan_error(&bytes), ElfError::InvalidMagic);

    let bytes = synthetic_elf64();
    assert_eq!(plan_error(&bytes[..32]), ElfError::Truncated);
    assert_eq!(plan_error(&bytes[..EHDR_SIZE]), ElfError::Truncated);

    assert_eq!(
        plan_error(&fixture_bytes("malformed_elf_bad_class")),
        ElfError::UnsupportedClass
    );
    assert_eq!(
        plan_error(&fixture_bytes("malformed_elf_truncated_program_headers")),
        ElfError::Truncated
    );

    let mut bytes = synthetic_elf64();
    bytes[5] = 2;
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedEndianness);

    let mut bytes = synthetic_elf64();
    bytes[6] = 2;
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedVersion);

    let mut bytes = synthetic_elf64();
    put_u32(&mut bytes, E_VERSION, 2);
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedVersion);

    let mut bytes = synthetic_elf64();
    put_u16(&mut bytes, E_EHSIZE, 63);
    assert_eq!(plan_error(&bytes), ElfError::InvalidHeader);
}

#[test]
fn parser_rejects_invalid_program_header_tables() {
    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_PHOFF, 0);
    assert_eq!(plan_error(&bytes), ElfError::InvalidProgramHeaderTable);

    let mut bytes = synthetic_elf64();
    put_u16(&mut bytes, E_PHENTSIZE, 55);
    assert_eq!(plan_error(&bytes), ElfError::InvalidProgramHeaderTable);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_PHOFF, u64::MAX);
    assert_eq!(plan_error(&bytes), ElfError::InvalidProgramHeaderTable);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_PHOFF, 0x10000);
    assert_eq!(plan_error(&bytes), ElfError::Truncated);

    let mut bytes = synthetic_elf64();
    put_u16(&mut bytes, E_PHNUM, 129);
    assert_eq!(plan_error(&bytes), ElfError::TooManyProgramHeaders);

    let mut bytes = synthetic_elf64();
    put_u16(&mut bytes, E_PHNUM, 0xFFFF);
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedExtendedNumbering);

    let mut bytes = synthetic_elf64();
    put_u16(&mut bytes, E_PHNUM, 0);
    put_u64(&mut bytes, E_PHOFF, 0);
    assert_eq!(plan_error(&bytes), ElfError::NoProgramHeaders);
}

#[test]
fn validator_rejects_invalid_section_header_tables() {
    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_SHOFF, 0x2000);
    put_u16(&mut bytes, E_SHNUM, 1);
    put_u16(&mut bytes, E_SHENTSIZE, 64);
    assert_eq!(plan_error(&bytes), ElfError::InvalidSectionHeaderTable);

    let mut bytes = synthetic_elf64();
    put_u16(&mut bytes, E_SHNUM, 1);
    assert_eq!(plan_error(&bytes), ElfError::InvalidSectionHeaderTable);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_SHOFF, 0x2000);
    put_u16(&mut bytes, E_SHENTSIZE, 64);
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedExtendedNumbering);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_SHOFF, 0x2000);
    put_u16(&mut bytes, E_SHNUM, 1);
    put_u16(&mut bytes, E_SHENTSIZE, 64);
    put_u16(&mut bytes, E_SHSTRNDX, 0xFFFF);
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedExtendedNumbering);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_SHOFF, 0x2000);
    put_u16(&mut bytes, E_SHNUM, 1);
    put_u16(&mut bytes, E_SHENTSIZE, 32);
    assert_eq!(plan_error(&bytes), ElfError::InvalidSectionHeaderTable);
}

#[test]
fn validator_rejects_unsupported_types_machine_abi_and_endianness() {
    let mut bytes = synthetic_elf64();
    put_u16(&mut bytes, E_MACHINE, 40); // EM_ARM
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedMachine);

    let mut bytes = synthetic_elf64();
    put_u16(&mut bytes, E_TYPE, 3); // ET_DYN
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedElfType);

    let mut bytes = synthetic_elf64();
    bytes[7] = 0xFF; // unsupported OS/ABI
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedOsAbi);

    assert_eq!(
        plan_error(&fixture_bytes("elf32_arm")),
        ElfError::UnsupportedClass
    );
    assert_eq!(
        plan_error(&fixture_bytes("elf64_ppc64_be.o")),
        ElfError::UnsupportedEndianness
    );
    assert_eq!(
        plan_error(&fixture_bytes("elf64_x86_64_real.o")),
        ElfError::UnsupportedElfType
    );
    assert_eq!(
        plan_error(&fixture_bytes("elf64_x86_64_real_shared.so")),
        ElfError::UnsupportedElfType
    );
}

#[test]
fn validator_rejects_dynamic_linking_tls_and_executable_stack() {
    let mut bytes = synthetic_elf64();
    put_u32(&mut bytes, PH1 + P_TYPE, 2); // PT_DYNAMIC
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedDynamicLinking);

    let mut bytes = synthetic_elf64();
    put_u32(&mut bytes, PH1 + P_TYPE, 3); // PT_INTERP
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedDynamicLinking);

    let mut bytes = synthetic_elf64();
    put_u32(&mut bytes, PH1 + P_TYPE, 7); // PT_TLS
    assert_eq!(plan_error(&bytes), ElfError::UnsupportedTls);

    let mut bytes = synthetic_elf64();
    put_u32(&mut bytes, PH1 + P_TYPE, 0x6474_e551); // PT_GNU_STACK
    put_u32(&mut bytes, PH1 + P_FLAGS, 4 | 1); // PF_R | PF_X
    assert_eq!(plan_error(&bytes), ElfError::ExecutableStackNotAllowed);
}

#[test]
fn validator_rejects_out_of_bounds_and_overflowing_segments() {
    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_OFFSET, 0x10000);
    assert_eq!(plan_error(&bytes), ElfError::SegmentOutOfBounds);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_FILESZ, u64::MAX);
    put_u64(&mut bytes, PH0 + P_MEMSZ, u64::MAX);
    assert_eq!(plan_error(&bytes), ElfError::SegmentOutOfBounds);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_MEMSZ, u64::MAX);
    assert_eq!(plan_error(&bytes), ElfError::SegmentAddressOverflow);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_VADDR, USER_ADDRESS_END - PAGE_SIZE);
    put_u64(&mut bytes, PH0 + P_MEMSZ, PAGE_SIZE * 2);
    assert_eq!(
        plan_error(&bytes),
        ElfError::SegmentOutsideUserAddressSpace
    );

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_OFFSET, 0x800);
    put_u64(&mut bytes, PH0 + P_VADDR, 0x800);
    put_u64(&mut bytes, PH0 + P_FILESZ, 0x10);
    put_u64(&mut bytes, PH0 + P_MEMSZ, 0x10);
    put_u64(&mut bytes, E_ENTRY, 0x800);
    assert_eq!(
        plan_error(&bytes),
        ElfError::SegmentOutsideUserAddressSpace
    );

    // Page-congruent start near the top of u64; page rounding overflows.
    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_VADDR, u64::MAX - 0xFFF);
    put_u64(&mut bytes, PH0 + P_MEMSZ, 0x100);
    assert_eq!(plan_error(&bytes), ElfError::SegmentAddressOverflow);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_OFFSET, u64::MAX);
    put_u64(&mut bytes, PH0 + P_FILESZ, 0x10);
    assert_eq!(plan_error(&bytes), ElfError::SegmentOutOfBounds);

    let bytes = synthetic_elf64();
    let mut config = LoaderConfig::default();
    config.max_image_bytes = PAGE_SIZE;
    assert_eq!(plan_error_with(&bytes, &config), ElfError::ImageTooLarge);
}

fn plan_error_with(bytes: &[u8], config: &LoaderConfig) -> ElfError {
    Elf64Loader::plan(bytes, config).unwrap_err()
}

#[test]
fn validator_rejects_invalid_segment_headers_alignment_and_overlaps() {
    let mut bytes = synthetic_elf64();
    put_u32(&mut bytes, PH0 + P_FLAGS, 0);
    assert_eq!(plan_error(&bytes), ElfError::InvalidSegmentHeader);

    let mut bytes = synthetic_elf64();
    put_u32(&mut bytes, PH0 + P_FLAGS, 4 | 8); // unknown flag bit
    assert_eq!(plan_error(&bytes), ElfError::InvalidSegmentHeader);

    let mut bytes = synthetic_elf64();
    put_u32(&mut bytes, PH0 + P_FLAGS, 4 | 2 | 1); // W+X
    assert_eq!(plan_error(&bytes), ElfError::WritableExecutableSegment);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH1 + P_FILESZ, RW_MEMSZ + 1);
    assert_eq!(plan_error(&bytes), ElfError::InvalidSegmentHeader);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH1 + P_FILESZ, 0);
    put_u64(&mut bytes, PH1 + P_MEMSZ, 0);
    assert_eq!(plan_error(&bytes), ElfError::InvalidSegmentHeader);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_ALIGN, 3);
    assert_eq!(plan_error(&bytes), ElfError::InvalidAlignment);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_ALIGN, 1u64 << 31);
    assert_eq!(plan_error(&bytes), ElfError::InvalidAlignment);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_OFFSET, RX_OFFSET + 8);
    assert_eq!(plan_error(&bytes), ElfError::InvalidAlignment);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_OFFSET, RX_OFFSET + 8);
    put_u64(&mut bytes, PH0 + P_ALIGN, 1);
    assert_eq!(plan_error(&bytes), ElfError::MisalignedSegment);

    // Move the RW segment onto the RX segment's first page.
    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH1 + P_OFFSET, 0x1800);
    put_u64(&mut bytes, PH1 + P_VADDR, 0x401800);
    assert_eq!(plan_error(&bytes), ElfError::OverlappingSegments);

    // Conflicting permissions on overlapping segments are refused even earlier.
    let mut bytes = synthetic_elf64();
    put_u32(&mut bytes, PH1 + P_FLAGS, 4 | 2 | 1);
    assert_eq!(plan_error(&bytes), ElfError::WritableExecutableSegment);
}

#[test]
fn validator_rejects_invalid_entry_points() {
    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_ENTRY, 0);
    assert_eq!(plan_error(&bytes), ElfError::InvalidEntryPoint);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_ENTRY, RX_VADDR + RX_FILESZ);
    assert_eq!(plan_error(&bytes), ElfError::InvalidEntryPoint);

    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, E_ENTRY, RW_VADDR);
    assert_eq!(plan_error(&bytes), ElfError::InvalidEntryPoint);

    // Entry in an executable segment's zero-filled BSS tail is not file-backed.
    let mut bytes = synthetic_elf64();
    put_u64(&mut bytes, PH0 + P_FILESZ, 0x80);
    put_u64(&mut bytes, PH0 + P_MEMSZ, RX_FILESZ);
    put_u64(&mut bytes, E_ENTRY, RX_VADDR + 0x90);
    assert_eq!(plan_error(&bytes), ElfError::InvalidEntryPoint);

    let bytes = synthetic_elf64();
    assert!(plan_elf64(&bytes, &LoaderConfig::default()).is_ok());
}

// ---------------------------------------------------------------------------
// Configuration, stack, and failure cleanup.
// ---------------------------------------------------------------------------

#[test]
fn config_validation_and_stack_overlap_are_enforced() {
    let bytes = synthetic_elf64();
    let mut config = LoaderConfig::default();
    config.max_image_bytes = 0;
    assert_eq!(plan_error_with(&bytes, &config), ElfError::InvalidConfig);

    let mut config = LoaderConfig::default();
    config.stack_top += 1;
    assert_eq!(plan_error_with(&bytes, &config), ElfError::InvalidConfig);

    let mut config = LoaderConfig::default();
    config.stack_size = 0;
    assert_eq!(plan_error_with(&bytes, &config), ElfError::InvalidConfig);

    let mut config = LoaderConfig::default();
    config.stack_guard_size = 0;
    assert_eq!(plan_error_with(&bytes, &config), ElfError::InvalidConfig);

    let mut config = LoaderConfig::default();
    config.stack_top = PAGE_SIZE;
    config.stack_size = PAGE_SIZE;
    config.stack_guard_size = PAGE_SIZE;
    assert_eq!(plan_error_with(&bytes, &config), ElfError::InvalidConfig);

    let mut config = LoaderConfig::default();
    config.stack_top = 0x403000;
    config.stack_size = PAGE_SIZE;
    config.stack_guard_size = PAGE_SIZE;
    assert_eq!(plan_error_with(&bytes, &config), ElfError::StackOverlap);
}

#[test]
fn invalid_arguments_and_stack_overflow_are_rejected_with_cleanup() {
    let bytes = synthetic_elf64();
    let mut mapper = MockMapper::new();
    let error = Elf64Loader::load(
        &bytes,
        &LoaderConfig::default(),
        &["bad\0arg"],
        &[],
        &mut mapper,
    )
    .unwrap_err();
    assert_eq!(error, LoadError::Elf(ElfError::InvalidStackArgument));
    assert!(mapper.regions.is_empty());
    assert_eq!(mapper.unmap_calls, 2);

    for bad_env in ["NO_EQUALS", "=value"] {
        let mut mapper = MockMapper::new();
        let error = Elf64Loader::load(
            &bytes,
            &LoaderConfig::default(),
            &["/bin/demo"],
            &[bad_env],
            &mut mapper,
        )
        .unwrap_err();
        assert_eq!(error, LoadError::Elf(ElfError::InvalidStackArgument));
        assert!(mapper.regions.is_empty());
    }

    let mut config = LoaderConfig::default();
    config.stack_size = PAGE_SIZE;
    let long_arg = "x".repeat((PAGE_SIZE as usize) + 1);
    let mut mapper = MockMapper::new();
    let error = Elf64Loader::load(
        &bytes,
        &config,
        &[long_arg.as_str()],
        &[],
        &mut mapper,
    )
    .unwrap_err();
    assert_eq!(error, LoadError::Elf(ElfError::StackOverflow));
    assert!(mapper.regions.is_empty());
}

#[test]
fn setup_initial_stack_cannot_run_twice_for_one_image() {
    let bytes = synthetic_elf64();
    let config = LoaderConfig::default();
    let plan = plan_elf64(&bytes, &config).unwrap();
    let mut mapper = MockMapper::new();
    let mut mapped = plan.map(&bytes, &mut mapper).unwrap();

    let state = setup_initial_stack(&mut mapped, &mut mapper, &["/bin/demo"], &["K=V"]).unwrap();
    assert_eq!(state.entry, SYNTHETIC_ENTRY);
    let second = setup_initial_stack(&mut mapped, &mut mapper, &[], &[]).unwrap_err();
    assert_eq!(second, LoadError::Elf(ElfError::StackAlreadySetup));

    mapped.release(&mut mapper).unwrap();
    assert!(mapper.regions.is_empty());
}

#[test]
fn mapper_failures_release_all_partial_mappings() {
    let bytes = synthetic_elf64();
    let config = LoaderConfig::default();

    // Fail while mapping the second image segment: first segment is released.
    let mut mapper = MockMapper::new();
    mapper.fail_at_map_call = Some(2);
    let error = Elf64Loader::load(&bytes, &config, &[], &[], &mut mapper).unwrap_err();
    assert_eq!(error, LoadError::Mapper(MockError::FailMap));
    assert!(mapper.regions.is_empty());
    assert_eq!(mapper.unmap_calls, 1);

    // Fail protecting the second segment after both were mapped.
    let mut mapper = MockMapper::new();
    mapper.fail_at_protect_call = Some(2);
    let error = Elf64Loader::load(&bytes, &config, &[], &[], &mut mapper).unwrap_err();
    assert_eq!(error, LoadError::Mapper(MockError::FailProtect));
    assert!(mapper.regions.is_empty());
    assert_eq!(mapper.unmap_calls, 2);

    // Zero calls before the stack: RX map, RW map, RW BSS. Fail on the
    // stack zero call (call 4), after the stack mapping was recorded.
    let mut mapper = MockMapper::new();
    mapper.fail_at_zero_call = Some(4);
    let error = Elf64Loader::load(&bytes, &config, &["/bin/demo"], &[], &mut mapper).unwrap_err();
    assert_eq!(error, LoadError::Mapper(MockError::FailZero));
    assert!(mapper.regions.is_empty());
    assert_eq!(mapper.unmap_calls, 3);
}

#[test]
fn permissions_validation_and_mapping_contract() {
    let permissions = Permissions::from_elf_flags(4 | 2 | 1).unwrap();
    assert!(permissions.read && permissions.write && permissions.execute);
    assert!(!permissions.is_safe());
    assert_eq!(Permissions::from_elf_flags(0), None);
    assert_eq!(Permissions::from_elf_flags(0x10), None);
    assert_eq!(
        Permissions::from_elf_flags(4 | 1),
        Some(Permissions::READ_EXECUTE)
    );
    assert!(Permissions::READ_EXECUTE.is_safe());
    assert!(Permissions::READ_WRITE.is_safe());
    assert_eq!(Permissions::default(), Permissions::NONE);

    let unsafe_permissions = Permissions {
        read: true,
        write: true,
        execute: true,
    };
    let mut mapper = MockMapper::new();
    assert_eq!(
        mapper.map(0x1000, PAGE_SIZE, unsafe_permissions),
        Err(MockError::UnsafePermissions)
    );
    assert_eq!(
        mapper.map(0x1001, PAGE_SIZE, Permissions::READ_WRITE),
        Err(MockError::BadRequest)
    );
    assert!(mapper.regions.is_empty());
}

#[test]
fn load_plan_rejects_bytes_too_short_for_the_planned_segments() {
    let bytes = synthetic_elf64();
    let plan = plan_elf64(&bytes, &LoaderConfig::default()).unwrap();
    let mut mapper = MockMapper::new();
    let truncated = &bytes[..0x1010];
    let error = plan.map(truncated, &mut mapper).unwrap_err();
    assert_eq!(error, LoadError::Elf(ElfError::SegmentOutOfBounds));
    assert!(mapper.regions.is_empty());
}
