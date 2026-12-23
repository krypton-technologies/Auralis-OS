//! Integration tests for content-based detection using committed fixtures.
//!
//! Fixture provenance (synthetic vs. real toolchain output) is documented in
//! `tests/fixtures/README.md`. Tests here assert only what the detector claims:
//! format identification and structural validation, never executability.

use auralis_ur::{
    detect, detect_file, Architecture, BinaryKind, DetectionOutcome, DetectionResult, EntryPoint,
    EntryPointKind, FormatFamily, FormatId, MalformedReason, MAX_DETECTION_FILE_SIZE,
};
use std::path::{Path, PathBuf};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

fn fixture_path(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

fn detect_fixture(name: &str) -> DetectionOutcome {
    let path = fixture_path(name);
    detect_file(&path)
        .unwrap_or_else(|error| panic!("could not read fixture {}: {error}", path.display()))
}

fn detected(name: &str) -> DetectionResult {
    match detect_fixture(name) {
        DetectionOutcome::Detected(result) => result,
        other => panic!("expected {name} to be detected, got {other:?}"),
    }
}

fn assert_malformed(name: &str, family: FormatFamily, reason: MalformedReason) {
    match detect_fixture(name) {
        DetectionOutcome::Malformed(malformed) => {
            assert_eq!(malformed.family, family, "{name}: family");
            assert_eq!(malformed.reason, reason, "{name}: reason");
        }
        other => panic!("expected {name} malformed, got {other:?}"),
    }
}

fn assert_unknown(name: &str) {
    assert_eq!(detect_fixture(name), DetectionOutcome::Unknown, "{name}");
}

#[test]
fn pe_synthetic_fixtures_detected_with_metadata() {
    let pe32 = detected("pe32_x86.exe");
    assert_eq!(pe32.format, FormatId::Pe32);
    assert_eq!(pe32.architecture, Some(Architecture::X86));
    assert_eq!(pe32.machine_raw, Some(0x014c));
    assert_eq!(
        pe32.entry_point,
        Some(EntryPoint {
            value: 0x1000,
            kind: EntryPointKind::PeRva,
        })
    );
    assert_eq!(pe32.kind, BinaryKind::Executable);
    assert_eq!(pe32.container_entries, None);

    let pe64 = detected("pe32plus_x86_64_synthetic.exe");
    assert_eq!(pe64.format, FormatId::Pe32Plus);
    assert_eq!(pe64.architecture, Some(Architecture::X86_64));
    assert_eq!(pe64.machine_raw, Some(0x8664));
    assert_eq!(
        pe64.entry_point,
        Some(EntryPoint {
            value: 0x1000,
            kind: EntryPointKind::PeRva,
        })
    );
    assert_eq!(pe64.kind, BinaryKind::Executable);

    let dll = detected("pe32plus_arm64_dll.dll");
    assert_eq!(dll.format, FormatId::Pe32Plus);
    assert_eq!(dll.architecture, Some(Architecture::Aarch64));
    assert_eq!(dll.machine_raw, Some(0xaa64));
    assert_eq!(
        dll.entry_point,
        Some(EntryPoint {
            value: 0x1000,
            kind: EntryPointKind::PeRva,
        })
    );
    assert_eq!(dll.kind, BinaryKind::DynamicLibrary);
}

#[test]
fn pe_real_toolchain_fixtures_detected() {
    let exe = detected("pe32plus_x86_64_real.exe");
    assert_eq!(exe.format, FormatId::Pe32Plus);
    assert_eq!(exe.architecture, Some(Architecture::X86_64));
    assert_eq!(exe.machine_raw, Some(0x8664));
    assert_eq!(exe.kind, BinaryKind::Executable);
    match exe.entry_point {
        Some(entry) => {
            assert_eq!(entry.kind, EntryPointKind::PeRva);
            assert_ne!(entry.value, 0);
        }
        None => panic!("real PE executable has no detected entry point"),
    }

    let dll = detected("pe32plus_x86_64_real.dll");
    assert_eq!(dll.format, FormatId::Pe32Plus);
    assert_eq!(dll.architecture, Some(Architecture::X86_64));
    assert_eq!(dll.machine_raw, Some(0x8664));
    assert_eq!(dll.kind, BinaryKind::DynamicLibrary);
    // The minimal DLL is linked with /noentry (AddressOfEntryPoint == 0).
    assert_eq!(dll.entry_point, None);
}

#[test]
fn elf_synthetic_fixtures_detected_with_metadata() {
    let arm = detected("elf32_arm");
    assert_eq!(arm.format, FormatId::Elf32);
    assert_eq!(arm.architecture, Some(Architecture::Arm));
    assert_eq!(arm.machine_raw, Some(40));
    assert_eq!(
        arm.entry_point,
        Some(EntryPoint {
            value: 0x10000,
            kind: EntryPointKind::ElfVirtualAddress,
        })
    );
    assert_eq!(arm.kind, BinaryKind::Executable);
    assert_eq!(arm.container_entries, None);

    let ppc = detected("elf64_ppc64_be.o");
    assert_eq!(ppc.format, FormatId::Elf64);
    assert_eq!(ppc.architecture, Some(Architecture::PowerPc64));
    assert_eq!(ppc.machine_raw, Some(21));
    assert_eq!(ppc.entry_point, None);
    assert_eq!(ppc.kind, BinaryKind::Object);
}

#[test]
fn elf_real_toolchain_fixtures_detected() {
    let object = detected("elf64_x86_64_real.o");
    assert_eq!(object.format, FormatId::Elf64);
    assert_eq!(object.architecture, Some(Architecture::X86_64));
    assert_eq!(object.machine_raw, Some(62));
    assert_eq!(object.kind, BinaryKind::Object);
    assert_eq!(object.entry_point, None);

    let executable = detected("elf64_x86_64_real_executable");
    assert_eq!(executable.format, FormatId::Elf64);
    assert_eq!(executable.architecture, Some(Architecture::X86_64));
    assert_eq!(executable.kind, BinaryKind::Executable);
    match executable.entry_point {
        Some(entry) => {
            assert_eq!(entry.kind, EntryPointKind::ElfVirtualAddress);
            assert_ne!(entry.value, 0);
        }
        None => panic!("real ELF executable has no detected entry point"),
    }

    let shared = detected("elf64_x86_64_real_shared.so");
    assert_eq!(shared.format, FormatId::Elf64);
    assert_eq!(shared.architecture, Some(Architecture::X86_64));
    assert_eq!(shared.kind, BinaryKind::DynamicLibrary);
    match shared.entry_point {
        Some(entry) => assert_eq!(entry.kind, EntryPointKind::ElfVirtualAddress),
        None => panic!("expected e_entry to be reported for the shared object"),
    }
}

#[test]
fn macho_synthetic_fixtures_detected_with_metadata() {
    let x86_exec = detected("macho64_x86_64_exec_synthetic");
    assert_eq!(x86_exec.format, FormatId::MachO64);
    assert_eq!(x86_exec.architecture, Some(Architecture::X86_64));
    assert_eq!(x86_exec.machine_raw, Some(0x0100_0007));
    assert_eq!(
        x86_exec.entry_point,
        Some(EntryPoint {
            value: 0x1000,
            kind: EntryPointKind::MachOEntryOffset,
        })
    );
    assert_eq!(x86_exec.kind, BinaryKind::Executable);

    let arm_dylib = detected("macho64_arm64_dylib_synthetic");
    assert_eq!(arm_dylib.format, FormatId::MachO64);
    assert_eq!(arm_dylib.architecture, Some(Architecture::Aarch64));
    assert_eq!(arm_dylib.machine_raw, Some(0x0100_000c));
    assert_eq!(arm_dylib.entry_point, None);
    assert_eq!(arm_dylib.kind, BinaryKind::DynamicLibrary);

    let ppc_object = detected("macho32_ppc_be.o");
    assert_eq!(ppc_object.format, FormatId::MachO32);
    assert_eq!(ppc_object.architecture, Some(Architecture::PowerPc));
    assert_eq!(ppc_object.machine_raw, Some(18));
    assert_eq!(ppc_object.kind, BinaryKind::Object);
    assert_eq!(ppc_object.entry_point, None);

    let fat = detected("macho_fat_universal");
    assert_eq!(fat.format, FormatId::MachOFat);
    assert_eq!(fat.architecture, None);
    assert_eq!(fat.machine_raw, None);
    assert_eq!(fat.entry_point, None);
    assert_eq!(fat.kind, BinaryKind::Executable);
    assert_eq!(fat.container_entries, Some(2));
}

#[test]
fn android_and_zip_fixtures_detected() {
    let apk = detected("apk_valid.apk");
    assert_eq!(apk.format, FormatId::Apk);
    assert_eq!(apk.kind, BinaryKind::Package);
    assert_eq!(apk.architecture, None);
    assert_eq!(apk.entry_point, None);
    assert_eq!(apk.container_entries, Some(4));

    let apks = detected("apks_valid.apks");
    assert_eq!(apks.format, FormatId::ApkSet);
    assert_eq!(apks.kind, BinaryKind::Package);
    assert_eq!(apks.container_entries, Some(3));

    let xapk = detected("xapk_valid.xapk");
    assert_eq!(xapk.format, FormatId::Xapk);
    assert_eq!(xapk.kind, BinaryKind::Package);
    assert_eq!(xapk.container_entries, Some(3));

    let zip = detected("zip_plain.zip");
    assert_eq!(zip.format, FormatId::Zip);
    assert_eq!(zip.kind, BinaryKind::Container);
    assert_eq!(zip.container_entries, Some(2));

    let empty_zip = detected("zip_empty.zip");
    assert_eq!(empty_zip.format, FormatId::Zip);
    assert_eq!(empty_zip.kind, BinaryKind::Container);
    assert_eq!(empty_zip.container_entries, Some(0));
}

#[test]
fn appimage_fixture_detected() {
    let appimage = detected("appimage64_x86_64_synthetic.appimage");
    assert_eq!(appimage.format, FormatId::AppImage);
    assert_eq!(appimage.format.ecosystem(), auralis_ur::Ecosystem::Linux);
    assert_eq!(appimage.architecture, Some(Architecture::X86_64));
    assert_eq!(appimage.machine_raw, Some(62));
    assert_eq!(appimage.kind, BinaryKind::Package);
    match appimage.entry_point {
        Some(entry) => assert_eq!(entry.kind, EntryPointKind::ElfVirtualAddress),
        None => panic!("AppImage fixture is based on an ELF executable with e_entry"),
    }
}

#[test]
fn package_and_container_fixtures_detected() {
    let deb = detected("deb_valid.deb");
    assert_eq!(deb.format, FormatId::Deb);
    assert_eq!(deb.kind, BinaryKind::Package);
    assert_eq!(deb.container_entries, Some(3));

    let rpm = detected("rpm_valid.rpm");
    assert_eq!(rpm.format, FormatId::Rpm);
    assert_eq!(rpm.kind, BinaryKind::Package);
    assert_eq!(rpm.container_entries, Some(0));

    let xar = detected("xar_valid.pkg");
    assert_eq!(xar.format, FormatId::Xar);
    assert_eq!(xar.kind, BinaryKind::Package);

    let dmg = detected("dmg_valid.dmg");
    assert_eq!(dmg.format, FormatId::Dmg);
    assert_eq!(dmg.kind, BinaryKind::Package);

    let cfb = detected("cfb_valid.cfb");
    assert_eq!(cfb.format, FormatId::Cfb);
    assert_eq!(cfb.kind, BinaryKind::Container);
}

#[test]
fn unknown_empty_and_java_class_are_unknown() {
    assert_unknown("unknown.bin");
    assert_unknown("empty.bin");
    // Java class files share the 0xCAFEBABE magic with big-endian fat Mach-O;
    // the detector must not misclassify them as Mach-O.
    assert_unknown("java_class.cafebabe");
    // Valid ar archives that are not Debian packages.
    assert_unknown("ar_valid_non_deb.a");
    assert_unknown("ar_empty_valid.a");
}

#[test]
fn malformed_fixtures_are_safely_rejected() {
    assert_malformed(
        "malformed_pe_truncated_header.exe",
        FormatFamily::Pe,
        MalformedReason::Truncated,
    );
    assert_malformed(
        "malformed_pe_bad_optional_magic.exe",
        FormatFamily::Pe,
        MalformedReason::InvalidHeader,
    );
    assert_malformed(
        "malformed_pe_section_out_of_bounds.exe",
        FormatFamily::Pe,
        MalformedReason::OutOfBounds,
    );
    assert_malformed(
        "malformed_elf_bad_class",
        FormatFamily::Elf,
        MalformedReason::InvalidHeader,
    );
    assert_malformed(
        "malformed_elf_truncated_program_headers",
        FormatFamily::Elf,
        MalformedReason::OutOfBounds,
    );
    assert_malformed(
        "malformed_macho_bad_load_commands",
        FormatFamily::MachO,
        MalformedReason::InvalidLoadCommands,
    );
    assert_malformed(
        "malformed_zip_truncated.apk",
        FormatFamily::Zip,
        MalformedReason::Truncated,
    );
    assert_malformed(
        "malformed_zip_bad_central_directory.zip",
        FormatFamily::Zip,
        MalformedReason::InvalidZipStructure,
    );
    assert_malformed(
        "malformed_ar_partial_header.a",
        FormatFamily::Ar,
        MalformedReason::Truncated,
    );
    assert_malformed(
        "malformed_deb_bad_version.deb",
        FormatFamily::Deb,
        MalformedReason::UnsupportedVariant,
    );
    assert_malformed(
        "malformed_dmg_bad_version.dmg",
        FormatFamily::Dmg,
        MalformedReason::InvalidHeader,
    );
}

#[test]
fn file_extension_is_ignored() {
    let spoofed_pe = detected("spoofed_pe_as_text.txt");
    assert_eq!(spoofed_pe, detected("pe32plus_x86_64_synthetic.exe"));

    assert_unknown("spoofed_text_as_exe.exe");

    // The byte-level API must agree with the file API.
    let bytes = std::fs::read(fixture_path("apk_valid.apk")).unwrap();
    assert_eq!(detect(&bytes), detect_fixture("apk_valid.apk"));
}

#[test]
fn detect_file_validates_inputs() {
    assert_eq!(MAX_DETECTION_FILE_SIZE, 256 * 1024 * 1024);

    let outcome = detect_file(&fixture_path("elf64_x86_64_real.o")).unwrap();
    assert!(matches!(outcome, DetectionOutcome::Detected(_)));

    let directory_error = detect_file(&fixtures_dir()).unwrap_err();
    assert_eq!(directory_error.kind(), std::io::ErrorKind::InvalidInput);

    let missing_error = detect_file(&fixture_path("does-not-exist.bin")).unwrap_err();
    assert_eq!(missing_error.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn host_notepad_pe_detected_when_available() {
    let Some(system_root) = std::env::var_os("SystemRoot") else {
        return;
    };
    let path = PathBuf::from(system_root).join("System32").join("notepad.exe");
    if !path.is_file() {
        return;
    }
    let outcome = detect_file(&path).expect("reading host notepad.exe");
    match outcome {
        DetectionOutcome::Detected(result) => {
            assert!(
                matches!(result.format, FormatId::Pe32 | FormatId::Pe32Plus),
                "unexpected format for host notepad.exe: {result:?}"
            );
            assert_eq!(result.kind, BinaryKind::Executable);
            assert!(result.architecture.is_some());
        }
        other => panic!("host notepad.exe was not detected as PE: {other:?}"),
    }
}
