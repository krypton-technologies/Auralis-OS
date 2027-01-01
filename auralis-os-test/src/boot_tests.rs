//! Host tests for Phase 4.5 boot diagnostics, report verification, boot-log
//! classification, Limine configuration validation, boot-image construction,
//! and QEMU harness behavior.
//!
//! All tests exercise the shared production `auralis-boot` and
//! `auralis-boot-tools` implementations; no test-only diagnostic emitter,
//! classifier, filesystem builder, or allocator is present here.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use auralis_boot::{
    category_for_alloc_error, category_for_bootstrap_error, classify_boot_observation,
    compute_usable_bytes, emit_boot_failed, emit_boot_statistics, emit_kernel_panic, emit_marker,
    log_contains_marker, parse_memory_stats_line, validate_limine_config, verify_boot_statistics,
    verify_bootstrap_report, verify_bootstrap_with_allocator, BootClassification, BootStatistics,
    ConfigError, DiagnosticSink, StatsParseError, VerificationError, AURALIS_CONFIG_TEXT,
    BOOTX64_FILE_NAME, CATEGORY_CAPACITY_EXCEEDED, KERNEL_FILE_NAME, KERNEL_PATH,
    LIMINE_BIOS_SYS_FILE, LIMINE_CONFIG_FILE, MARKER_ALLOCATOR_INITIALIZED, MARKER_BOOT_ENTRY,
    MARKER_KERNEL_PANIC, MARKER_LIMINE_VALIDATED, MARKER_MEMORY_MAP_RECEIVED,
    MARKER_MEMORY_VERIFICATION_PASSED, PREFIX_BOOT_FAILED, PREFIX_MEMORY_STATS, UEFI_BOOT_PATH,
};
use auralis_boot_tools::assets::{
    load_verified_limine_assets, verify_limine_provenance, LimineAssets, PINNED_LIMINE_FILES,
};
use auralis_boot_tools::fat32::{
    build_fat32_volume, FatFile, FatVolume, FAT32_MIN_CLUSTERS, SECTOR_SIZE,
};
use auralis_boot_tools::gpt::{
    parse_guid, validate_gpt, BIOS_BOOT_TYPE_GUID, BIOS_PARTITION_BYTE_OFFSET,
    BIOS_PARTITION_END_LBA, BIOS_PARTITION_GUID, BIOS_PARTITION_START_LBA, DISK_GUID,
    DISK_TOTAL_SECTORS, ESP_BYTE_LENGTH, ESP_BYTE_OFFSET, ESP_PARTITION_GUID,
};
use auralis_boot_tools::image::{
    compose_boot_image, image_files, install_limine_bios, validate_boot_image, validate_kernel_elf,
    validate_pe_x86_64, ImageMode, IMAGE_LICENSE_FILE, IMAGE_THIRD_PARTY_FILE,
};
use auralis_boot_tools::qemu::{
    build_qemu_args, BootExpectation, QemuConfig, QemuRunResult, ISA_DEBUG_EXIT_IOBASE,
    ISA_DEBUG_EXIT_IOSIZE,
};
use auralis_memory::address::{PhysAddr, PAGE_SIZE};
use auralis_memory::frame_allocator::{FrameAllocator, DEFAULT_BITMAP_WORDS};
use auralis_memory::limine::{
    initialize_allocator, BootMemoryMap, BootstrapError, BootstrapReport, LimineMemmapEntry,
};
use auralis_memory::types::AllocError;

#[derive(Default)]
struct VecSink(Vec<u8>);

impl DiagnosticSink for VecSink {
    fn write_bytes(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
}

fn captured_text(sink: VecSink) -> String {
    String::from_utf8(sink.0).expect("diagnostic output is ASCII/UTF-8")
}

fn sample_stats() -> BootStatistics {
    BootStatistics {
        entry_count: 3,
        usable_region_count: 2,
        reserved_region_count: 1,
        usable_bytes: 61 * PAGE_SIZE as u64,
        tracked_start: 0,
        tracked_end: 64 * PAGE_SIZE as u64,
        total_tracked_frames: 64,
        available_frames: 60,
        reserved_frames: 4,
        allocatable_frames: 60,
        kernel_start: 8 * PAGE_SIZE as u64,
        kernel_end: 12 * PAGE_SIZE as u64,
        capacity_frames: 128,
        capacity_bytes: 128 * PAGE_SIZE as u64,
    }
}

fn sample_report() -> BootstrapReport {
    BootstrapReport {
        entry_count: 3,
        usable_region_count: 2,
        reserved_region_count: 1,
        capacity_frames: 128,
        total_tracked_frames: 64,
        available_frames: 60,
        reserved_frames: 4,
        allocatable_frames: 60,
        kernel_start: PhysAddr(8 * PAGE_SIZE),
        kernel_end: PhysAddr(12 * PAGE_SIZE),
    }
}

fn emitted_stats_line(stats: &BootStatistics) -> String {
    let mut sink = VecSink::default();
    emit_boot_statistics(&mut sink, stats);
    captured_text(sink)
}

fn success_log_with_stats_line(stats_line: &str) -> String {
    format!(
        "{MARKER_BOOT_ENTRY}\r\n\
         {MARKER_LIMINE_VALIDATED}\r\n\
         {MARKER_MEMORY_MAP_RECEIVED}\r\n\
         {MARKER_ALLOCATOR_INITIALIZED}\r\n\
         {stats_line}\
         {MARKER_MEMORY_VERIFICATION_PASSED}\r\n"
    )
}

fn valid_success_log() -> String {
    success_log_with_stats_line(&emitted_stats_line(&sample_stats()))
}

fn capacity_rejection_log() -> String {
    format!(
        "{MARKER_BOOT_ENTRY}\r\n\
         {MARKER_LIMINE_VALIDATED}\r\n\
         {MARKER_MEMORY_MAP_RECEIVED}\r\n\
         {PREFIX_BOOT_FAILED} {CATEGORY_CAPACITY_EXCEEDED}\r\n"
    )
}

fn synthetic_kernel_elf() -> Vec<u8> {
    const BASE: u64 = 0xffff_ffff_8000_0000;
    const ENTRY: u64 = 0xffff_ffff_8000_0040;
    let mut elf = vec![0u8; 0x200];
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2; // ELFCLASS64
    elf[5] = 1; // ELFDATA2LSB
    elf[6] = 1; // EV_CURRENT
    elf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    elf[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
    elf[24..32].copy_from_slice(&ENTRY.to_le_bytes());
    elf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
    elf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
    elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    elf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum
    let ph = 64;
    elf[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
    elf[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
    elf[ph + 8..ph + 16].copy_from_slice(&0u64.to_le_bytes()); // p_offset
    elf[ph + 16..ph + 24].copy_from_slice(&BASE.to_le_bytes()); // p_vaddr
    elf[ph + 24..ph + 32].copy_from_slice(&BASE.to_le_bytes()); // p_paddr
    elf[ph + 32..ph + 40].copy_from_slice(&0x100u64.to_le_bytes()); // p_filesz
    elf[ph + 40..ph + 48].copy_from_slice(&0x200u64.to_le_bytes()); // p_memsz
    elf[ph + 48..ph + 56].copy_from_slice(&0x1000u64.to_le_bytes()); // p_align
    elf
}

fn synthetic_pe() -> Vec<u8> {
    let mut pe = vec![0u8; 0x100];
    pe[0..2].copy_from_slice(b"MZ");
    pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    pe[0x40..0x44].copy_from_slice(b"PE\0\0");
    pe[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
    pe[0x58..0x5a].copy_from_slice(&0x20bu16.to_le_bytes());
    pe
}

fn synthetic_assets() -> LimineAssets {
    LimineAssets {
        limine_bios_sys: b"synthetic-bi0s-stage2".to_vec(),
        bootx64: synthetic_pe(),
        license: b"synthetic license".to_vec(),
        third_party: b"synthetic third party".to_vec(),
    }
}

fn qemu_result(
    serial_log: &str,
    debugcon_log: &str,
    timed_out: bool,
    exit_code: Option<i32>,
) -> QemuRunResult {
    QemuRunResult {
        command: vec!["qemu-system-x86_64".into()],
        serial_path: PathBuf::from("serial.log"),
        debugcon_path: PathBuf::from("debugcon.log"),
        stdout_path: PathBuf::from("qemu-stdout.log"),
        stderr_path: PathBuf::from("qemu-stderr.log"),
        run_info_path: PathBuf::from("run-info.txt"),
        serial_log: serial_log.to_string(),
        debugcon_log: debugcon_log.to_string(),
        qemu_stdout: String::new(),
        qemu_stderr: String::new(),
        exit_code,
        timed_out,
        infrastructure_error: None,
    }
}

// --- Diagnostic formatting and marker generation ---

#[test]
fn diagnostic_markers_failures_and_panic_use_exact_crlf_tokens() {
    assert_eq!(MARKER_BOOT_ENTRY, "AURALIS_BOOT_ENTRY");
    assert_eq!(MARKER_LIMINE_VALIDATED, "AURALIS_LIMINE_VALIDATED");
    assert_eq!(MARKER_MEMORY_MAP_RECEIVED, "AURALIS_MEMORY_MAP_RECEIVED");
    assert_eq!(
        MARKER_ALLOCATOR_INITIALIZED,
        "AURALIS_ALLOCATOR_INITIALIZED"
    );
    assert_eq!(
        MARKER_MEMORY_VERIFICATION_PASSED,
        "AURALIS_MEMORY_VERIFICATION_PASSED"
    );
    assert_eq!(MARKER_KERNEL_PANIC, "AURALIS_KERNEL_PANIC");

    let mut sink = VecSink::default();
    for marker in [
        MARKER_BOOT_ENTRY,
        MARKER_LIMINE_VALIDATED,
        MARKER_MEMORY_MAP_RECEIVED,
        MARKER_ALLOCATOR_INITIALIZED,
        MARKER_MEMORY_VERIFICATION_PASSED,
    ] {
        emit_marker(&mut sink, marker);
    }
    emit_boot_failed(&mut sink, CATEGORY_CAPACITY_EXCEEDED);
    emit_boot_failed(&mut sink, "VERIFICATION_ALLOCATOR_STATE_MISMATCH");
    emit_kernel_panic(&mut sink);
    let expected = "\
AURALIS_BOOT_ENTRY\r\n\
AURALIS_LIMINE_VALIDATED\r\n\
AURALIS_MEMORY_MAP_RECEIVED\r\n\
AURALIS_ALLOCATOR_INITIALIZED\r\n\
AURALIS_MEMORY_VERIFICATION_PASSED\r\n\
AURALIS_BOOT_FAILED CAPACITY_EXCEEDED\r\n\
AURALIS_BOOT_FAILED VERIFICATION_ALLOCATOR_STATE_MISMATCH\r\n\
AURALIS_KERNEL_PANIC\r\n";
    assert_eq!(captured_text(sink), expected);
}

#[test]
fn diagnostic_error_category_mapping_covers_capacity_and_bootstrap_errors() {
    assert_eq!(
        category_for_alloc_error(AllocError::CapacityExceeded),
        CATEGORY_CAPACITY_EXCEEDED
    );
    assert_eq!(
        category_for_alloc_error(AllocError::OutOfMemory),
        "ALLOCATOR_OUT_OF_MEMORY"
    );
    assert_eq!(
        category_for_alloc_error(AllocError::OutOfBounds),
        "ALLOCATOR_OUT_OF_BOUNDS"
    );
    assert_eq!(
        category_for_bootstrap_error(BootstrapError::Allocator(AllocError::CapacityExceeded)),
        CATEGORY_CAPACITY_EXCEEDED
    );
    assert_eq!(
        category_for_bootstrap_error(BootstrapError::EmptyMemoryMap),
        "EMPTY_MEMORY_MAP"
    );
    assert_eq!(
        category_for_bootstrap_error(BootstrapError::EntryCapacityExceeded),
        "ENTRY_CAPACITY_EXCEEDED"
    );
    assert_eq!(
        category_for_bootstrap_error(BootstrapError::InvalidAlignment),
        "INVALID_ALIGNMENT"
    );
    assert_eq!(
        category_for_bootstrap_error(BootstrapError::Allocator(AllocError::InvalidMemoryMap)),
        "ALLOCATOR_INVALID_MEMORY_MAP"
    );
}

#[test]
fn statistics_formatting_is_exact_and_parses_back_roundtrip() {
    let stats = sample_stats();
    let line = emitted_stats_line(&stats);
    assert_eq!(
        line,
        "AURALIS_MEMORY_STATS entries=3 usable_regions=2 reserved_regions=1 \
usable_bytes=249856 tracked_start=0x0 tracked_end=0x40000 tracked_frames=64 \
available_frames=60 reserved_frames=4 allocatable_frames=60 kernel_start=0x8000 \
kernel_end=0xc000 capacity_frames=128 capacity_bytes=0x80000\r\n"
    );
    let parsed = parse_memory_stats_line(&line).expect("valid emitted statistics");
    assert_eq!(parsed, stats);
    verify_boot_statistics(&parsed).expect("parsed statistics remain consistent");
}

// --- Memory statistics and report consistency ---

#[test]
fn usable_memory_sum_uses_only_available_entries_and_saturates() {
    let entries = [
        LimineMemmapEntry {
            base: 0,
            length: 4096,
            entry_type: 0,
        },
        LimineMemmapEntry {
            base: 4096,
            length: 8192,
            entry_type: 1,
        },
        LimineMemmapEntry {
            base: 12288,
            length: 16384,
            entry_type: 2,
        },
        LimineMemmapEntry {
            base: 28672,
            length: 2048,
            entry_type: 6,
        },
        LimineMemmapEntry {
            base: 30720,
            length: 12288,
            entry_type: 0,
        },
    ];
    assert_eq!(compute_usable_bytes(&entries), 4096 + 12288);
    assert_eq!(compute_usable_bytes(&[]), 0);
    let saturated = [
        LimineMemmapEntry {
            base: 0,
            length: u64::MAX,
            entry_type: 0,
        },
        LimineMemmapEntry {
            base: 0,
            length: 1,
            entry_type: 0,
        },
    ];
    assert_eq!(compute_usable_bytes(&saturated), u64::MAX);
}

#[test]
fn report_conversion_and_consistency_checks_cover_each_invariant() {
    let report = sample_report();
    let stats = BootStatistics::from_bootstrap_report(&report, 61 * PAGE_SIZE as u64);
    assert_eq!(stats, sample_stats());
    verify_bootstrap_report(&report).expect("sample report is consistent");
    verify_boot_statistics(&stats).expect("derived statistics are consistent");

    let base = sample_stats();
    let mut cases: Vec<(BootStatistics, VerificationError)> = Vec::new();

    let mut empty = base;
    empty.entry_count = 0;
    empty.usable_region_count = 0;
    empty.reserved_region_count = 0;
    cases.push((empty, VerificationError::EmptyMemoryMap));

    let mut region_count = base;
    region_count.usable_region_count = 1;
    cases.push((region_count, VerificationError::RegionCountMismatch));

    let mut zero_capacity = base;
    zero_capacity.capacity_frames = 0;
    cases.push((zero_capacity, VerificationError::InvalidCapacity));

    let mut capacity_bytes = base;
    capacity_bytes.capacity_bytes += PAGE_SIZE as u64;
    cases.push((capacity_bytes, VerificationError::CapacityBytesMismatch));

    let mut tracked_end = base;
    tracked_end.tracked_end += 1;
    cases.push((tracked_end, VerificationError::TrackedSpanMismatch));

    let mut tracked_start = base;
    tracked_start.tracked_start = 1;
    cases.push((tracked_start, VerificationError::TrackedSpanMismatch));

    let mut exceeds_capacity = base;
    exceeds_capacity.total_tracked_frames = 129;
    cases.push((exceeds_capacity, VerificationError::TrackedExceedsCapacity));

    let mut accounting = base;
    accounting.reserved_frames = 5;
    cases.push((accounting, VerificationError::FrameAccountingMismatch));

    let mut available = base;
    available.available_frames = 65;
    cases.push((available, VerificationError::AvailableExceedsTracked));

    let mut allocatable = base;
    allocatable.available_frames = 59;
    cases.push((allocatable, VerificationError::AllocatableExceedsAvailable));

    let mut usable_bytes = base;
    usable_bytes.usable_bytes = 60 * PAGE_SIZE as u64 - 1;
    cases.push((usable_bytes, VerificationError::UsableBytesInconsistent));

    let mut reversed_kernel = base;
    reversed_kernel.kernel_end = reversed_kernel.kernel_start;
    cases.push((reversed_kernel, VerificationError::InvalidKernelRange));

    let mut misaligned_kernel = base;
    misaligned_kernel.kernel_start += 1;
    cases.push((misaligned_kernel, VerificationError::KernelMisaligned));

    let mut outside_kernel = base;
    outside_kernel.kernel_end = 65 * PAGE_SIZE as u64;
    cases.push((outside_kernel, VerificationError::KernelOutsideTrackedSpan));

    for (stats, expected) in cases {
        assert_eq!(
            verify_boot_statistics(&stats),
            Err(expected),
            "unexpected result for {expected:?}"
        );
        assert!(!expected.category().is_empty());
    }

    let mut invalid_report = report;
    invalid_report.kernel_end = invalid_report.kernel_start;
    assert_eq!(
        verify_bootstrap_report(&invalid_report),
        Err(VerificationError::InvalidKernelRange)
    );
}

#[test]
fn memory_stats_parser_rejects_missing_malformed_unknown_duplicate_and_inconsistent_lines() {
    assert_eq!(
        parse_memory_stats_line("no statistics here\n"),
        Err(StatsParseError::Missing)
    );

    let valid = emitted_stats_line(&sample_stats());
    assert_eq!(
        parse_memory_stats_line(&valid.replace("entries=3", "entries")),
        Err(StatsParseError::MalformedField)
    );
    assert_eq!(
        parse_memory_stats_line(&valid.replace("entries=3", "bogus=3")),
        Err(StatsParseError::UnknownField)
    );
    assert_eq!(
        parse_memory_stats_line(&valid.replace("entries=3", "entries=3 entries=3")),
        Err(StatsParseError::DuplicateField)
    );
    assert_eq!(
        parse_memory_stats_line(&valid.replace("usable_bytes=249856 ", "")),
        Err(StatsParseError::MissingField)
    );
    assert_eq!(
        parse_memory_stats_line(&valid.replace("usable_bytes=249856", "usable_bytes=not-a-number")),
        Err(StatsParseError::InvalidNumber)
    );
    assert_eq!(
        parse_memory_stats_line(&valid.replace("entries=3", "entries=0x3")),
        Err(StatsParseError::InvalidNumber)
    );
    assert_eq!(
        parse_memory_stats_line(&valid.replace("tracked_start=0x0", "tracked_start=0")),
        Err(StatsParseError::InvalidNumber)
    );
    assert_eq!(
        parse_memory_stats_line(&valid.replace("capacity_bytes=0x80000", "capacity_bytes=0x-1")),
        Err(StatsParseError::InvalidNumber)
    );
    assert_eq!(
        parse_memory_stats_line(&valid.replace("reserved_frames=4", "reserved_frames=5")),
        Err(StatsParseError::Inconsistent(
            VerificationError::FrameAccountingMismatch
        ))
    );

    // Leading unrelated lines are ignored; a prefixed valid line is found.
    let prefixed = format!("bootloader text\r\n{valid}");
    assert_eq!(
        parse_memory_stats_line(&prefixed).expect("finds stats line"),
        sample_stats()
    );
}

#[test]
fn real_allocator_bootstrap_produces_consistent_report_statistics_and_allocator_state() {
    let entries = [
        LimineMemmapEntry {
            base: 0,
            length: 32 * PAGE_SIZE as u64,
            entry_type: 0,
        },
        LimineMemmapEntry {
            base: 32 * PAGE_SIZE as u64,
            length: 16 * PAGE_SIZE as u64,
            entry_type: 1,
        },
        LimineMemmapEntry {
            base: 48 * PAGE_SIZE as u64,
            length: 16 * PAGE_SIZE as u64,
            entry_type: 0,
        },
    ];
    let map = BootMemoryMap::<8>::from_raw_entries(&entries).expect("valid memory map");
    let mut allocator = FrameAllocator::<1>::new(0).expect("zero-frame allocator");
    assert_eq!(FrameAllocator::<1>::capacity_frames(), 64);
    let report = initialize_allocator(
        &mut allocator,
        &map,
        PhysAddr(4 * PAGE_SIZE),
        PhysAddr(8 * PAGE_SIZE),
    )
    .expect("allocator initialization succeeds within capacity");

    assert_eq!(report.entry_count, 3);
    assert_eq!(report.usable_region_count, 2);
    assert_eq!(report.reserved_region_count, 1);
    assert_eq!(report.capacity_frames, 64);
    assert_eq!(report.total_tracked_frames, 64);
    assert_eq!(report.available_frames, 48);
    assert_eq!(report.reserved_frames, 20);
    assert_eq!(report.allocatable_frames, 44);
    assert_eq!(report.kernel_start, PhysAddr(4 * PAGE_SIZE));
    assert_eq!(report.kernel_end, PhysAddr(8 * PAGE_SIZE));
    verify_bootstrap_report(&report).expect("report consistent");
    verify_bootstrap_with_allocator::<1>(&report, &allocator).expect("allocator matches report");

    let usable_bytes = compute_usable_bytes(map.raw_entries());
    assert_eq!(usable_bytes, 48 * PAGE_SIZE as u64);
    let stats = BootStatistics::from_bootstrap_report(&report, usable_bytes);
    assert_eq!(stats.tracked_end, 64 * PAGE_SIZE as u64);
    assert_eq!(stats.capacity_bytes, 64 * PAGE_SIZE as u64);
    verify_boot_statistics(&stats).expect("statistics consistent");
    let parsed = parse_memory_stats_line(&emitted_stats_line(&stats)).expect("stats parse");
    assert_eq!(parsed, stats);

    for frame in 4..8 {
        assert!(allocator.is_frame_reserved(frame));
        assert!(allocator.is_frame_allocated(frame));
    }
    allocator.allocate_frame().expect("one free frame");
    assert_eq!(
        verify_bootstrap_with_allocator::<1>(&report, &allocator),
        Err(VerificationError::AllocatorStateMismatch)
    );
}

#[test]
fn default_allocator_rejects_two_gib_map_without_mutating_state() {
    let entries = [LimineMemmapEntry {
        base: 0,
        length: 2 * 1024 * 1024 * 1024,
        entry_type: 0,
    }];
    let map = BootMemoryMap::<2>::from_raw_entries(&entries).expect("valid 2 GiB entry");
    let mut allocator =
        FrameAllocator::<DEFAULT_BITMAP_WORDS>::new(0).expect("zero-frame allocator");
    assert_eq!(DEFAULT_BITMAP_WORDS, 4096);
    assert_eq!(
        FrameAllocator::<DEFAULT_BITMAP_WORDS>::capacity_frames(),
        262_144
    );
    let error = initialize_allocator(
        &mut allocator,
        &map,
        PhysAddr(4 * PAGE_SIZE),
        PhysAddr(8 * PAGE_SIZE),
    )
    .expect_err("2 GiB exceeds the fixed 1 GiB allocator capacity");
    assert_eq!(
        error,
        BootstrapError::Allocator(AllocError::CapacityExceeded)
    );
    assert_eq!(
        category_for_bootstrap_error(error),
        CATEGORY_CAPACITY_EXCEEDED
    );
    assert_eq!(allocator.total_frame_count(), 0);
    assert_eq!(allocator.reserved_frame_count(), 0);
    assert_eq!(allocator.free_frame_count(), 0);
}

// --- Boot-log classification and QEMU result verification ---

#[test]
fn classifier_accepts_only_ordered_complete_success_and_capacity_rejection_logs() {
    let success = valid_success_log();
    assert_eq!(
        classify_boot_observation(&success, false, false),
        BootClassification::Success
    );

    let capacity = capacity_rejection_log();
    assert_eq!(
        classify_boot_observation(&capacity, false, false),
        BootClassification::ExpectedCapacityRejection
    );
    assert!(!capacity.contains(PREFIX_MEMORY_STATS));
    assert_eq!(BootClassification::Success.label(), "SUCCESS");
    assert_eq!(
        BootClassification::ExpectedCapacityRejection.label(),
        "EXPECTED_CAPACITY_REJECTION"
    );

    // Allocator initialization after a capacity failure is not a pre-init
    // capacity rejection.
    let late_capacity = format!("{capacity}{MARKER_ALLOCATOR_INITIALIZED}\r\n");
    assert_eq!(
        classify_boot_observation(&late_capacity, false, false),
        BootClassification::InitializationFailure {
            category: CATEGORY_CAPACITY_EXCEEDED
        }
    );
    let capacity_without_map = format!(
        "{MARKER_BOOT_ENTRY}\r\n{MARKER_LIMINE_VALIDATED}\r\n\
         {PREFIX_BOOT_FAILED} {CATEGORY_CAPACITY_EXCEEDED}\r\n"
    );
    assert_eq!(
        classify_boot_observation(&capacity_without_map, false, false),
        BootClassification::InitializationFailure {
            category: CATEGORY_CAPACITY_EXCEEDED
        }
    );

    let wrong_order = success.replace(
        &format!("{MARKER_MEMORY_MAP_RECEIVED}\r\n{MARKER_ALLOCATOR_INITIALIZED}"),
        &format!("{MARKER_ALLOCATOR_INITIALIZED}\r\n{MARKER_MEMORY_MAP_RECEIVED}"),
    );
    assert_eq!(
        classify_boot_observation(&wrong_order, false, false),
        BootClassification::ConflictingMarkers
    );

    let without_stats = format!(
        "{MARKER_BOOT_ENTRY}\r\n{MARKER_LIMINE_VALIDATED}\r\n\
         {MARKER_MEMORY_MAP_RECEIVED}\r\n{MARKER_ALLOCATOR_INITIALIZED}\r\n\
         {MARKER_MEMORY_VERIFICATION_PASSED}\r\n"
    );
    assert_eq!(
        classify_boot_observation(&without_stats, false, false),
        BootClassification::IncompleteBoot
    );
    assert_eq!(
        classify_boot_observation(&without_stats, true, false),
        BootClassification::Timeout
    );

    let stats_after_passed = format!(
        "{MARKER_BOOT_ENTRY}\r\n{MARKER_LIMINE_VALIDATED}\r\n\
         {MARKER_MEMORY_MAP_RECEIVED}\r\n{MARKER_ALLOCATOR_INITIALIZED}\r\n\
         {MARKER_MEMORY_VERIFICATION_PASSED}\r\n{}",
        emitted_stats_line(&sample_stats())
    );
    assert_eq!(
        classify_boot_observation(&stats_after_passed, false, false),
        BootClassification::IncompleteBoot
    );

    // A complete marker sequence with statistics is still a timeout if QEMU
    // had to be killed; timeout alone is never success.
    assert_eq!(
        classify_boot_observation(&success, true, false),
        BootClassification::Timeout
    );
}

#[test]
fn classifier_distinguishes_failure_panic_bootloader_missing_and_infrastructure_outcomes() {
    let panic_log = format!("{}{MARKER_KERNEL_PANIC}\r\n", valid_success_log());
    assert_eq!(
        classify_boot_observation(&panic_log, false, false),
        BootClassification::KernelPanic
    );
    assert_eq!(BootClassification::KernelPanic.label(), "KERNEL_PANIC");

    let failure_log = format!(
        "{MARKER_BOOT_ENTRY}\r\n{MARKER_LIMINE_VALIDATED}\r\n\
         {MARKER_MEMORY_MAP_RECEIVED}\r\n{MARKER_ALLOCATOR_INITIALIZED}\r\n\
         {PREFIX_BOOT_FAILED} VERIFICATION_ALLOCATOR_STATE_MISMATCH\r\n"
    );
    assert_eq!(
        classify_boot_observation(&failure_log, false, false),
        BootClassification::InitializationFailure {
            category: "VERIFICATION_ALLOCATOR_STATE_MISMATCH"
        }
    );
    let failure_with_success = format!("{failure_log}{MARKER_MEMORY_VERIFICATION_PASSED}\r\n");
    assert_eq!(
        classify_boot_observation(&failure_with_success, false, false),
        BootClassification::ConflictingMarkers
    );

    assert_eq!(
        classify_boot_observation("limine: loading kernel...\r\n", false, false),
        BootClassification::BootloaderFailure
    );
    assert_eq!(
        BootClassification::BootloaderFailure.label(),
        "BOOTLOADER_FAILURE"
    );
    assert_eq!(
        classify_boot_observation("", false, false),
        BootClassification::MissingDiagnosticOutput
    );
    assert_eq!(
        classify_boot_observation(" \r\n\t\r\n", false, false),
        BootClassification::MissingDiagnosticOutput
    );
    assert_eq!(
        classify_boot_observation(&format!("{MARKER_BOOT_ENTRY}\r\n"), false, false),
        BootClassification::IncompleteBoot
    );
    assert_eq!(
        classify_boot_observation(&format!("{MARKER_BOOT_ENTRY}\r\n"), true, false),
        BootClassification::Timeout
    );
    assert_eq!(
        classify_boot_observation("", false, true),
        BootClassification::InfrastructureFailure
    );
    assert_eq!(
        classify_boot_observation(&valid_success_log(), false, true),
        BootClassification::InfrastructureFailure
    );
}

#[test]
fn classifier_handles_uefi_ansi_prefixed_first_marker_and_requires_complete_token() {
    let log = format!(
        "\x1b[009;001H\x1b[009;001H{MARKER_BOOT_ENTRY}\r\n\
         {MARKER_LIMINE_VALIDATED}\r\n\
         {MARKER_MEMORY_MAP_RECEIVED}\r\n\
         {MARKER_ALLOCATOR_INITIALIZED}\r\n\
         {}\
         {MARKER_MEMORY_VERIFICATION_PASSED}\r\n",
        emitted_stats_line(&sample_stats())
    );
    assert!(log_contains_marker(&log, MARKER_BOOT_ENTRY));
    assert_eq!(
        classify_boot_observation(&log, false, false),
        BootClassification::Success
    );
    assert!(!log_contains_marker(
        "NOT_AURALIS_BOOT_ENTRY_AT_ALL\r\n",
        MARKER_BOOT_ENTRY
    ));
}

#[test]
fn qemu_result_requires_clean_exit_matching_channels_and_consistent_expectations() {
    let stats = sample_stats();
    let success = valid_success_log();
    let success_result = qemu_result(&success, &success, false, Some(1));
    assert_eq!(success_result.classify(), BootClassification::Success);
    success_result
        .verify_expectation(BootExpectation::Success)
        .expect("successful QEMU observation passes");

    let capacity_log = capacity_rejection_log();
    let capacity_result = qemu_result(&capacity_log, &capacity_log, false, Some(5));
    assert_eq!(
        capacity_result.classify(),
        BootClassification::ExpectedCapacityRejection
    );
    capacity_result
        .verify_expectation(BootExpectation::CapacityRejected)
        .expect("expected capacity rejection passes");
    assert!(capacity_result.verified_statistics().is_err());

    // Wrong debug-exit status is rejected even with otherwise valid logs.
    let wrong_exit = qemu_result(&success, &success, false, Some(5));
    let error = wrong_exit
        .verify_expectation(BootExpectation::Success)
        .expect_err("wrong exit status rejected");
    assert!(error.contains("exit status"));

    // Timeout is never accepted, even if every marker and stat was observed.
    let timed_out = qemu_result(&success, &success, true, Some(1));
    assert_eq!(timed_out.classify(), BootClassification::Timeout);
    let error = timed_out
        .verify_expectation(BootExpectation::Success)
        .expect_err("timeout rejected");
    assert!(error.contains("timeout"));

    // Serial and debugcon must agree once kernel entry was observed.
    let debugcon_other_failure = format!(
        "{MARKER_BOOT_ENTRY}\r\n{MARKER_LIMINE_VALIDATED}\r\n\
         {MARKER_MEMORY_MAP_RECEIVED}\r\n\
         {PREFIX_BOOT_FAILED} VERIFICATION_ALLOCATOR_STATE_MISMATCH\r\n"
    );
    let mismatch = qemu_result(&success, &debugcon_other_failure, false, Some(1));
    assert_eq!(mismatch.classify(), BootClassification::ConflictingMarkers);
    assert!(mismatch
        .verify_expectation(BootExpectation::Success)
        .is_err());

    // Missing debugcon output while serial claims success is conflicting.
    let missing_debugcon = qemu_result(&success, "", false, Some(1));
    assert_eq!(
        missing_debugcon.classify(),
        BootClassification::ConflictingMarkers
    );

    // Both channels must carry identical valid statistics.
    let different_stats = BootStatistics {
        usable_bytes: stats.usable_bytes + 1,
        ..stats
    };
    let different_line = emitted_stats_line(&different_stats);
    let different_log = success_log_with_stats_line(&different_line);
    let differing = qemu_result(&success, &different_log, false, Some(1));
    let error = differing
        .verify_expectation(BootExpectation::Success)
        .expect_err("statistics channels differ");
    assert!(error.contains("differ"));

    // Corrupted/malformed statistics fail success verification.
    let malformed_log = success.replace("entries=3", "entries=oops");
    let malformed = qemu_result(&malformed_log, &malformed_log, false, Some(1));
    assert_eq!(malformed.classify(), BootClassification::Success);
    let error = malformed
        .verify_expectation(BootExpectation::Success)
        .expect_err("malformed statistics rejected");
    assert!(error.contains("statistics invalid"));

    // Capacity rejection must not emit statistics.
    let capacity_with_stats = format!("{capacity_log}{}", emitted_stats_line(&stats));
    let bad_capacity = qemu_result(&capacity_with_stats, &capacity_with_stats, false, Some(5));
    let error = bad_capacity
        .verify_expectation(BootExpectation::CapacityRejected)
        .expect_err("stats line during capacity rejection rejected");
    assert!(error.contains("unexpectedly emitted memory statistics"));

    // Expectations do not cross-accept.
    assert!(success_result
        .verify_expectation(BootExpectation::CapacityRejected)
        .is_err());
    assert!(capacity_result
        .verify_expectation(BootExpectation::Success)
        .is_err());

    // Infrastructure errors take precedence over all captured logs.
    let mut infra = qemu_result(&success, &success, false, Some(1));
    infra.infrastructure_error = Some("qemu failed to launch".into());
    assert_eq!(infra.classify(), BootClassification::InfrastructureFailure);
    assert!(infra.verify_expectation(BootExpectation::Success).is_err());
    assert!(infra
        .verify_expectation(BootExpectation::CapacityRejected)
        .is_err());

    assert_eq!(
        BootExpectation::parse("success").expect("success label"),
        BootExpectation::Success
    );
    assert_eq!(
        BootExpectation::parse("capacity-rejection").expect("capacity label"),
        BootExpectation::CapacityRejected
    );
    assert_eq!(
        BootExpectation::parse("capacity_rejected").expect("alt capacity label"),
        BootExpectation::CapacityRejected
    );
    assert!(BootExpectation::parse("anything-else").is_err());
}

// --- Limine configuration and QEMU argument generation ---

#[test]
fn limine_configuration_validation_accepts_canonical_and_rejects_invalid_settings() {
    validate_limine_config(AURALIS_CONFIG_TEXT).expect("canonical config is valid");
    let generic = AURALIS_CONFIG_TEXT.replace(
        "    path: boot():/KERNEL.ELF\n",
        "    kernel_path: boot():/KERNEL.ELF\n",
    );
    validate_limine_config(&generic).expect("kernel_path alias is accepted");
    let no_kaslr = AURALIS_CONFIG_TEXT.replace(
        "    protocol: limine\n",
        "    protocol: limine\n    kaslr: no\n",
    );
    validate_limine_config(&no_kaslr).expect("kaslr: no is accepted");

    let cases: [(&str, ConfigError); 15] = [
        ("", ConfigError::Empty),
        ("# only a comment\n", ConfigError::Empty),
        (
            &AURALIS_CONFIG_TEXT.replace("timeout: 0\n", ""),
            ConfigError::TimeoutNotZero,
        ),
        (
            &AURALIS_CONFIG_TEXT.replace("timeout: 0", "timeout: 5"),
            ConfigError::TimeoutNotZero,
        ),
        (
            &AURALIS_CONFIG_TEXT.replace("serial: yes\n", ""),
            ConfigError::SerialNotEnabled,
        ),
        (
            &AURALIS_CONFIG_TEXT.replace("serial: yes", "serial: no"),
            ConfigError::SerialNotEnabled,
        ),
        (
            &AURALIS_CONFIG_TEXT.replace("verbose: yes", "verbose: maybe"),
            ConfigError::InvalidOptionValue,
        ),
        (
            "timeout: 0\nserial: yes\nnot a key value line\n",
            ConfigError::MalformedLine,
        ),
        ("timeout: 0\nserial: yes\n", ConfigError::NoMenuEntry),
        (
            &AURALIS_CONFIG_TEXT.replace("    protocol: limine\n", ""),
            ConfigError::MissingProtocol,
        ),
        (
            &AURALIS_CONFIG_TEXT.replace("protocol: limine", "protocol: chainload"),
            ConfigError::UnsupportedProtocol,
        ),
        (
            &AURALIS_CONFIG_TEXT.replace("    path: boot():/KERNEL.ELF\n", ""),
            ConfigError::MissingKernelPath,
        ),
        (
            &AURALIS_CONFIG_TEXT.replace("path: boot():/KERNEL.ELF", "path: boot():/OTHER.ELF"),
            ConfigError::InvalidKernelPath,
        ),
        (
            &AURALIS_CONFIG_TEXT.replace(
                "    protocol: limine\n",
                "    protocol: limine\n    kaslr: yes\n",
            ),
            ConfigError::KaslrEnabled,
        ),
        (
            &AURALIS_CONFIG_TEXT.replace(
                "    path: boot():/KERNEL.ELF\n",
                "    path: boot():/KERNEL.ELF\n    bogus: 1\n",
            ),
            ConfigError::UnknownOption,
        ),
    ];
    for (text, expected) in cases {
        assert_eq!(validate_limine_config(text), Err(expected), "{text:?}");
    }

    let duplicate_timeout = format!("timeout: 0\n{AURALIS_CONFIG_TEXT}");
    assert_eq!(
        validate_limine_config(&duplicate_timeout),
        Err(ConfigError::DuplicateOption)
    );
    let duplicate_protocol = AURALIS_CONFIG_TEXT.replace(
        "    protocol: limine\n",
        "    protocol: limine\n    protocol: limine\n",
    );
    assert_eq!(
        validate_limine_config(&duplicate_protocol),
        Err(ConfigError::DuplicateOption)
    );
    let duplicate_path = AURALIS_CONFIG_TEXT.replace(
        "    path: boot():/KERNEL.ELF\n",
        "    path: boot():/KERNEL.ELF\n    path: boot():/KERNEL.ELF\n",
    );
    assert_eq!(
        validate_limine_config(&duplicate_path),
        Err(ConfigError::DuplicateOption)
    );
}

#[test]
fn image_file_sets_include_expected_mode_specific_loader_config_kernel_and_licenses() {
    let kernel = synthetic_kernel_elf();
    let assets = synthetic_assets();
    let bios_files = image_files(ImageMode::Bios, &kernel, &assets);
    let uefi_files = image_files(ImageMode::Uefi, &kernel, &assets);
    let paths =
        |files: &[FatFile]| -> Vec<String> { files.iter().map(|file| file.path.clone()).collect() };

    let bios_paths = paths(&bios_files);
    assert!(bios_paths.contains(&LIMINE_CONFIG_FILE.to_string()));
    assert!(bios_paths.contains(&KERNEL_FILE_NAME.to_string()));
    assert!(bios_paths.contains(&LIMINE_BIOS_SYS_FILE.to_string()));
    assert!(bios_paths.contains(&IMAGE_LICENSE_FILE.to_string()));
    assert!(bios_paths.contains(&IMAGE_THIRD_PARTY_FILE.to_string()));
    assert!(!bios_paths.contains(&UEFI_BOOT_PATH.to_string()));
    assert_eq!(bios_paths.len(), 5);

    let uefi_paths = paths(&uefi_files);
    assert!(uefi_paths.contains(&LIMINE_CONFIG_FILE.to_string()));
    assert!(uefi_paths.contains(&KERNEL_FILE_NAME.to_string()));
    assert!(uefi_paths.contains(&UEFI_BOOT_PATH.to_string()));
    assert!(uefi_paths.contains(&IMAGE_LICENSE_FILE.to_string()));
    assert!(uefi_paths.contains(&IMAGE_THIRD_PARTY_FILE.to_string()));
    assert!(!uefi_paths.contains(&LIMINE_BIOS_SYS_FILE.to_string()));
    assert_eq!(uefi_paths.len(), 5);

    for files in [&bios_files, &uefi_files] {
        let config = files
            .iter()
            .find(|file| file.path == LIMINE_CONFIG_FILE)
            .expect("limine.conf present");
        assert_eq!(config.data, AURALIS_CONFIG_TEXT.as_bytes());
        let kernel_file = files
            .iter()
            .find(|file| file.path == KERNEL_FILE_NAME)
            .expect("kernel present");
        assert_eq!(kernel_file.data, kernel);
        let license = files
            .iter()
            .find(|file| file.path == IMAGE_LICENSE_FILE)
            .expect("license present");
        assert_eq!(license.data, assets.license);
        let third_party = files
            .iter()
            .find(|file| file.path == IMAGE_THIRD_PARTY_FILE)
            .expect("third party notices present");
        assert_eq!(third_party.data, assets.third_party);
    }
    assert_eq!(KERNEL_PATH, "boot():/KERNEL.ELF");
    assert_eq!(BOOTX64_FILE_NAME, "BOOTX64.EFI");
    assert_eq!(UEFI_BOOT_PATH, "EFI/BOOT/BOOTX64.EFI");
}

#[test]
fn qemu_argument_builder_distinguishes_bios_and_uefi_devices_and_rejects_bad_limits() {
    let base = QemuConfig {
        qemu_binary: PathBuf::from("qemu-system-x86_64"),
        image: PathBuf::from("auralis.img"),
        mode: ImageMode::Bios,
        memory_mib: 512,
        timeout: Duration::from_secs(30),
        output_dir: PathBuf::from("out"),
        cpus: 1,
        uefi_code: None,
        uefi_vars: None,
    };
    let args = build_qemu_args(&base, None).expect("bios args");
    let has_arg = |needle: &str| args.iter().any(|arg| arg == needle);
    assert!(has_arg("pc"));
    assert!(has_arg("tcg"));
    assert!(has_arg("512M"));
    assert!(has_arg("1"));
    assert!(has_arg("-display"));
    assert!(has_arg("none"));
    assert!(has_arg("-nic"));
    let serial_arg = format!("file:{}", base.output_dir.join("serial.log").display());
    let debugcon_arg = format!("file:{}", base.output_dir.join("debugcon.log").display());
    assert!(has_arg(&serial_arg));
    assert!(has_arg(&debugcon_arg));
    assert_eq!(ISA_DEBUG_EXIT_IOBASE, 0x501);
    assert_eq!(ISA_DEBUG_EXIT_IOSIZE, 4);
    assert!(has_arg("isa-debug-exit,iobase=0x501,iosize=4"));
    assert!(args
        .iter()
        .any(|arg| arg == "if=ide,format=raw,file=auralis.img,index=0,media=disk"));
    assert!(!args.iter().any(|arg| arg.contains("pflash")));

    let mut uefi = base.clone();
    uefi.mode = ImageMode::Uefi;
    uefi.uefi_code = Some(PathBuf::from("OVMF_CODE.fd"));
    let args = build_qemu_args(&uefi, None).expect("uefi code-only args");
    assert!(args
        .iter()
        .any(|arg| arg == "if=pflash,format=raw,unit=0,readonly=on,file=OVMF_CODE.fd"));
    assert!(!args
        .iter()
        .any(|arg| arg.contains("if=pflash,format=raw,unit=1")));
    assert!(args
        .iter()
        .any(|arg| arg == "if=ide,format=raw,file=auralis.img,index=0,media=disk"));

    uefi.uefi_vars = Some(PathBuf::from("OVMF_VARS.fd"));
    let error = build_qemu_args(&uefi, None).expect_err("vars requires writable copy");
    assert!(error.contains("writable copy"));
    let vars_copy = Path::new("out/ovmf-vars.fd");
    let args = build_qemu_args(&uefi, Some(vars_copy)).expect("uefi args with vars copy");
    let vars_arg = format!("if=pflash,format=raw,unit=1,file={}", vars_copy.display());
    assert!(args.iter().any(|arg| *arg == vars_arg));

    let mut no_code = base.clone();
    no_code.mode = ImageMode::Uefi;
    assert!(build_qemu_args(&no_code, None).is_err());

    let mut zero_memory = base.clone();
    zero_memory.memory_mib = 0;
    assert!(build_qemu_args(&zero_memory, None).is_err());

    let mut two_cpus = base.clone();
    two_cpus.cpus = 2;
    assert!(build_qemu_args(&two_cpus, None).is_err());

    let mut zero_timeout = base.clone();
    zero_timeout.timeout = Duration::ZERO;
    assert!(build_qemu_args(&zero_timeout, None).is_err());

    let mut comma_path = base.clone();
    comma_path.image = PathBuf::from("bad,image.img");
    assert!(build_qemu_args(&comma_path, None).is_err());
}

// --- Firmware/ELF/PE validation and image composition ---

#[test]
fn kernel_elf_and_uefi_pe_validation_accept_real_formats_and_reject_placeholders() {
    let elf = synthetic_kernel_elf();
    let info = validate_kernel_elf(&elf).expect("synthetic higher-half ELF is accepted");
    assert_eq!(info.entry, 0xffff_ffff_8000_0040);
    assert_eq!(info.load_segments, 1);
    assert_eq!(info.min_vaddr, 0xffff_ffff_8000_0000);
    assert_eq!(info.max_vaddr, 0xffff_ffff_8000_0200);
    assert!(validate_kernel_elf(b"not an elf").is_err());

    let mut wrong_machine = elf.clone();
    wrong_machine[18..20].copy_from_slice(&3u16.to_le_bytes());
    assert!(validate_kernel_elf(&wrong_machine).is_err());

    let mut no_program_headers = elf.clone();
    no_program_headers[56..58].copy_from_slice(&0u16.to_le_bytes());
    assert!(validate_kernel_elf(&no_program_headers).is_err());

    let mut entry_outside = elf.clone();
    entry_outside[24..32].copy_from_slice(&0xffff_ffff_8000_0300u64.to_le_bytes());
    assert!(validate_kernel_elf(&entry_outside).is_err());

    let pe = synthetic_pe();
    validate_pe_x86_64(&pe).expect("synthetic PE32+ x86_64 is accepted");
    assert!(validate_pe_x86_64(b"not a pe").is_err());
    let mut mz_missing = pe.clone();
    mz_missing[0..2].copy_from_slice(b"XX");
    assert!(validate_pe_x86_64(&mz_missing).is_err());
    let mut wrong_pe_machine = pe.clone();
    wrong_pe_machine[0x44..0x46].copy_from_slice(&0x14cu16.to_le_bytes());
    assert!(validate_pe_x86_64(&wrong_pe_machine).is_err());
    let mut wrong_optional_magic = pe;
    wrong_optional_magic[0x58..0x5a].copy_from_slice(&0x10bu16.to_le_bytes());
    assert!(validate_pe_x86_64(&wrong_optional_magic).is_err());
}

#[test]
fn bios_and_uefi_images_compose_deterministically_and_validate_with_mode_specific_layout() {
    let kernel = synthetic_kernel_elf();
    let assets = synthetic_assets();

    // UEFI: full image validation including the PE loader and canonical config.
    let uefi = compose_boot_image(ImageMode::Uefi, &kernel, &assets).expect("compose UEFI");
    let uefi_again = compose_boot_image(ImageMode::Uefi, &kernel, &assets).expect("recompose UEFI");
    assert_eq!(uefi, uefi_again, "UEFI composition is deterministic");
    assert_eq!(uefi.len(), DISK_TOTAL_SECTORS as usize * SECTOR_SIZE);
    let uefi_info = validate_boot_image(&uefi, ImageMode::Uefi, &kernel, &assets)
        .expect("validated UEFI image");
    assert!(uefi_info.uefi_loader_valid);
    assert!(!uefi_info.bios_installed);
    assert_eq!(uefi_info.gpt.total_sectors, DISK_TOTAL_SECTORS);
    assert_eq!(
        uefi_info.gpt.disk_guid,
        parse_guid(DISK_GUID).expect("disk GUID")
    );
    assert_eq!(uefi_info.gpt.partitions.len(), 2);
    assert_eq!(
        uefi_info.gpt.partitions[0].start_lba,
        BIOS_PARTITION_START_LBA as u64
    );
    assert_eq!(
        uefi_info.gpt.partitions[0].end_lba,
        BIOS_PARTITION_END_LBA as u64
    );
    assert_eq!(
        uefi_info.gpt.partitions[0].type_guid,
        parse_guid(BIOS_BOOT_TYPE_GUID).expect("BIOS type GUID")
    );
    assert_eq!(
        uefi_info.gpt.partitions[0].unique_guid,
        parse_guid(BIOS_PARTITION_GUID).expect("BIOS partition GUID")
    );
    assert_eq!(
        uefi_info.gpt.partitions[1].unique_guid,
        parse_guid(ESP_PARTITION_GUID).expect("ESP partition GUID")
    );
    assert_eq!(
        uefi_info.files.get(UEFI_BOOT_PATH),
        Some(&assets.bootx64.len())
    );
    assert_eq!(
        uefi_info.files.get(LIMINE_CONFIG_FILE),
        Some(&AURALIS_CONFIG_TEXT.len())
    );
    assert!(!uefi_info.files.contains_key(LIMINE_BIOS_SYS_FILE));
    assert_eq!(uefi_info.kernel.entry, 0xffff_ffff_8000_0040);
    assert_eq!(uefi_info.kernel.load_segments, 1);

    // UEFI composition leaves the BIOS boot partition code area zeroed.
    assert!(
        uefi[BIOS_PARTITION_BYTE_OFFSET..BIOS_PARTITION_BYTE_OFFSET + 4096]
            .iter()
            .all(|byte| *byte == 0)
    );

    // GPT and filesystem corruption are detected.
    let mut corrupt_gpt = uefi.clone();
    corrupt_gpt[SECTOR_SIZE + 16] ^= 0x01;
    let error = validate_gpt(&corrupt_gpt).expect_err("GPT header CRC mismatch");
    assert!(error.contains("CRC"), "{error}");
    assert!(validate_gpt(&uefi[..1000]).is_err());

    let mut corrupt_loader = uefi.clone();
    let machine_bytes = &assets.bootx64[0x44..0x46];
    let esp = &corrupt_loader[ESP_BYTE_OFFSET..ESP_BYTE_OFFSET + ESP_BYTE_LENGTH];
    let machine_offset = esp
        .windows(machine_bytes.len())
        .position(|window| window == machine_bytes)
        .expect("synthetic PE machine signature exists in ESP");
    let absolute = ESP_BYTE_OFFSET + machine_offset;
    corrupt_loader[absolute] ^= 0xff;
    assert!(validate_boot_image(&corrupt_loader, ImageMode::Uefi, &kernel, &assets).is_err());

    // BIOS: composition is deterministic and must not pass validation until
    // Limine's BIOS boot code has been installed. Patch the exact validation
    // markers to test the installed-image acceptance path without invoking an
    // external installer.
    let bios = compose_boot_image(ImageMode::Bios, &kernel, &assets).expect("compose BIOS");
    let bios_again = compose_boot_image(ImageMode::Bios, &kernel, &assets).expect("recompose");
    assert_eq!(bios, bios_again, "BIOS composition is deterministic");
    let uninstalled = validate_boot_image(&bios, ImageMode::Bios, &kernel, &assets)
        .expect_err("uninstalled BIOS image is rejected");
    assert!(uninstalled.contains("MBR boot code"), "{uninstalled}");

    let mut installed = bios;
    installed[0..11].copy_from_slice(b"\xEB\x3C\x90LIMINE  ");
    installed[0x1a4..0x1ac]
        .copy_from_slice(&(BIOS_PARTITION_START_LBA as u64 * SECTOR_SIZE as u64).to_le_bytes());
    installed[BIOS_PARTITION_BYTE_OFFSET..BIOS_PARTITION_BYTE_OFFSET + 4].copy_from_slice(b"STG2");
    let bios_info = validate_boot_image(&installed, ImageMode::Bios, &kernel, &assets)
        .expect("installed BIOS image validates");
    assert!(bios_info.bios_installed);
    assert!(!bios_info.uefi_loader_valid);
    assert_eq!(
        bios_info.files.get(LIMINE_BIOS_SYS_FILE),
        Some(&assets.limine_bios_sys.len())
    );
    assert!(!bios_info.files.contains_key(UEFI_BOOT_PATH));
    assert!(
        installed[BIOS_PARTITION_BYTE_OFFSET..BIOS_PARTITION_BYTE_OFFSET + 4096]
            .iter()
            .any(|byte| *byte != 0)
    );
}

#[test]
fn fat32_builder_roundtrips_lfn_files_and_rejects_duplicates_and_bad_volumes() {
    let files = [
        FatFile {
            path: "limine.conf".to_string(),
            data: b"serial: yes\n".to_vec(),
        },
        FatFile {
            path: "EFI/BOOT/BOOTX64.EFI".to_string(),
            data: vec![0xAB; 600],
        },
        FatFile {
            path: "A long file name with spaces.txt".to_string(),
            data: b"long name contents".to_vec(),
        },
        FatFile {
            path: "EMPTY.BIN".to_string(),
            data: Vec::new(),
        },
    ];
    let volume = build_fat32_volume(67_000, 4096, 0xA0A1_2026, &files).expect("build FAT32 volume");
    assert_eq!(volume.len(), 67_000 * SECTOR_SIZE);
    let again =
        build_fat32_volume(67_000, 4096, 0xA0A1_2026, &files).expect("rebuild FAT32 volume");
    assert_eq!(volume, again, "FAT32 builder is deterministic");

    let parsed = FatVolume::parse(&volume).expect("parse built FAT32 volume");
    assert!(parsed.cluster_count() >= FAT32_MIN_CLUSTERS);
    assert_eq!(parsed.cluster_bytes(), 512);
    for file in &files {
        assert_eq!(
            parsed.read_file(&file.path).expect("file read back"),
            file.data,
            "contents of {}",
            file.path
        );
    }
    assert_eq!(
        parsed
            .read_file("efi/boot/bootx64.efi")
            .expect("case-insensitive path lookup")
            .len(),
        600
    );
    let listed = parsed.list_files().expect("recursive listing");
    assert_eq!(listed.len(), 4);
    assert_eq!(
        listed.get("A long file name with spaces.txt"),
        Some(&files[2].data.len())
    );
    assert_eq!(listed.get("EMPTY.BIN"), Some(&0));

    let duplicate = [
        FatFile {
            path: "FOO".to_string(),
            data: vec![1],
        },
        FatFile {
            path: "foo".to_string(),
            data: vec![2],
        },
    ];
    assert!(build_fat32_volume(67_000, 4096, 1, &duplicate).is_err());

    let mut bad_signature = volume.clone();
    bad_signature[510] = 0;
    assert!(FatVolume::parse(&bad_signature).is_err());
    assert!(FatVolume::parse(&volume[..1024]).is_err());
}

#[test]
fn pinned_limine_provenance_loads_assets_and_rejects_missing_or_tampered_files() {
    let limine_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("build")
        .join("tools")
        .join("limine-v12.12.0")
        .join("binary")
        .join("limine-binary");
    let manifest = verify_limine_provenance(&limine_dir).expect("pinned Limine assets verify");
    assert!(manifest.contains("limine_version=v12.12.0"));
    assert_eq!(PINNED_LIMINE_FILES.len(), 8);
    for pinned in PINNED_LIMINE_FILES {
        assert_eq!(pinned.sha256.len(), 64);
        assert!(manifest.contains(&format!(
            "limine_asset_sha256[{}]={}",
            pinned.relative_path, pinned.sha256
        )));
    }
    let assets = load_verified_limine_assets(&limine_dir).expect("load verified assets");
    validate_pe_x86_64(&assets.bootx64).expect("pinned BOOTX64.EFI is PE32+ x86_64");
    assert_eq!(assets.bootx64.len(), 409_600);
    assert_eq!(assets.limine_bios_sys.len(), 355_740);
    assert!(!assets.license.is_empty());
    assert!(!assets.third_party.is_empty());

    assert!(verify_limine_provenance(Path::new("definitely-missing-limine-dir")).is_err());

    let temp = std::env::temp_dir().join(format!("auralis-provenance-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(temp.join("limine-tool-windows-x86")).expect("create temp dir");
    for pinned in PINNED_LIMINE_FILES {
        let source = limine_dir.join(pinned.relative_path);
        let destination = temp.join(pinned.relative_path);
        fs::create_dir_all(destination.parent().expect("parent")).expect("create parent");
        fs::copy(source, destination).expect("copy pinned asset");
    }
    verify_limine_provenance(&temp).expect("copied pinned assets verify");
    let mut license = fs::read(temp.join("LICENSE")).expect("read copied license");
    license[0] ^= 0x01;
    fs::write(temp.join("LICENSE"), license).expect("tamper license");
    let error = verify_limine_provenance(&temp).expect_err("tampered license rejected");
    assert!(error.contains("SHA-256 mismatch"), "{error}");
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn install_limine_bios_rejects_missing_image_or_tool_before_invoking_installer() {
    let missing_image = install_limine_bios(
        Path::new("missing-auralis-image.img"),
        Path::new("missing-limine-tool"),
    )
    .expect_err("missing image rejected");
    assert!(missing_image.contains("does not exist"));

    let image = std::env::temp_dir().join(format!(
        "auralis-bios-install-test-{}.img",
        std::process::id()
    ));
    fs::write(&image, b"placeholder").expect("write temp image");
    let missing_tool =
        install_limine_bios(&image, Path::new("missing-limine-tool")).expect_err("missing tool");
    let _ = fs::remove_file(&image);
    assert!(missing_tool.contains("Limine host tool"), "{missing_tool}");
}
