//! Integration tests proving that the runtime registry reports availability
//! honestly and never turns a successful detection into an execution claim.

use auralis_ur::{
    detect_file, Architecture, Availability, Capability, DetectionOutcome, DetectionResult,
    ExecutionError, FormatId, RegistryError, RuntimeEntry, RuntimeRegistry, UnavailableReason,
};
use std::path::{Path, PathBuf};

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

fn detected_fixture(name: &str) -> DetectionResult {
    match detect_file(&fixture_path(name)).unwrap() {
        DetectionOutcome::Detected(result) => result,
        other => panic!("expected {name} detected, got {other:?}"),
    }
}

fn all_detected_fixtures() -> &'static [&'static str] {
    &[
        "pe32_x86.exe",
        "pe32plus_x86_64_synthetic.exe",
        "pe32plus_arm64_dll.dll",
        "pe32plus_x86_64_real.exe",
        "pe32plus_x86_64_real.dll",
        "elf32_arm",
        "elf64_ppc64_be.o",
        "elf64_x86_64_real.o",
        "elf64_x86_64_real_executable",
        "elf64_x86_64_real_shared.so",
        "appimage64_x86_64_synthetic.appimage",
        "macho64_x86_64_exec_synthetic",
        "macho64_arm64_dylib_synthetic",
        "macho32_ppc_be.o",
        "macho_fat_universal",
        "apk_valid.apk",
        "apks_valid.apks",
        "xapk_valid.xapk",
        "zip_plain.zip",
        "zip_empty.zip",
        "deb_valid.deb",
        "rpm_valid.rpm",
        "xar_valid.pkg",
        "dmg_valid.dmg",
        "cfb_valid.cfb",
    ]
}

#[test]
fn builtin_registry_reports_every_candidate_unavailable() {
    let registry = RuntimeRegistry::with_builtin_candidates();
    assert_eq!(registry.len(), 7);
    assert!(!registry.is_empty());

    let expected_ids = [
        "linux-elf-native",
        "wine",
        "box64",
        "fex",
        "qemu-user",
        "android-art",
        "darling",
    ];
    for id in expected_ids {
        let entry = registry.get(id).unwrap_or_else(|| panic!("missing candidate {id}"));
        assert_eq!(
            entry.availability,
            Availability::Unavailable(UnavailableReason::NotImplemented),
            "{id} claimed to be available"
        );
        assert_eq!(entry.capability, Capability::SandboxedExecution);
        for &format in entry.formats {
            for &architecture in entry.architectures {
                assert!(
                    !entry.can_execute(format, Some(architecture)),
                    "{id} claimed it can execute {format} on {architecture}"
                );
                assert!(registry.available_for(format, Some(architecture)).is_none());
            }
        }
    }

    // The default registry is the honesty-first builtin registry.
    let default_registry = RuntimeRegistry::default();
    assert_eq!(default_registry.len(), registry.len());
    for entry in default_registry.entries() {
        assert!(!entry.availability.is_available());
    }
}

#[test]
fn no_detected_fixture_can_be_planned_for_execution() {
    let registry = RuntimeRegistry::with_builtin_candidates();

    for name in all_detected_fixtures() {
        let result = detected_fixture(name);
        let error = registry
            .plan_execution(&result)
            .expect_err(&format!("{name} was planned for execution despite no runtime"));
        match result.architecture {
            Some(architecture) => assert_eq!(
                error,
                ExecutionError::NoRuntimeAvailable {
                    format: result.format,
                    architecture,
                },
                "{name}"
            ),
            None => assert_eq!(error, ExecutionError::ArchitectureUnknown, "{name}"),
        }
    }
}

#[test]
fn detected_binary_kind_does_not_imply_execution() {
    let registry = RuntimeRegistry::with_builtin_candidates();

    // Even when detection calls a file "Executable", planning must fail
    // because no execution runtime is actually available.
    for name in [
        "pe32plus_x86_64_real.exe",
        "elf64_x86_64_real_executable",
        "macho64_x86_64_exec_synthetic",
    ] {
        let result = detected_fixture(name);
        assert_eq!(result.kind, auralis_ur::BinaryKind::Executable);
        let error = registry.plan_execution(&result).unwrap_err();
        assert!(matches!(error, ExecutionError::NoRuntimeAvailable { .. }));
        assert!(registry
            .available_for(result.format, result.architecture)
            .is_none());
    }
}

#[test]
fn architecture_is_never_guessed_for_containers() {
    let registry = RuntimeRegistry::with_builtin_candidates();
    for name in ["apk_valid.apk", "macho_fat_universal", "zip_plain.zip"] {
        let result = detected_fixture(name);
        assert_eq!(result.architecture, None);
        assert_eq!(
            registry.plan_execution(&result),
            Err(ExecutionError::ArchitectureUnknown),
            "{name}"
        );
    }
}

#[test]
fn mock_available_runtime_validates_planning_logic() {
    // Mock entries are only used here to verify the registry's matching and
    // planning logic. The production builtin registry never uses Available.
    let mut registry = RuntimeRegistry::new();
    let mock = RuntimeEntry::new(
        "mock-pe64",
        "Mock PE64 runtime",
        &[FormatId::Pe32Plus],
        &[Architecture::X86_64],
        Capability::SandboxedExecution,
        Availability::Available,
    );
    registry.register(mock).unwrap();

    let pe = detected_fixture("pe32plus_x86_64_synthetic.exe");
    let plan = registry.plan_execution(&pe).unwrap();
    assert_eq!(plan.runtime_id, "mock-pe64");
    assert_eq!(plan.format, FormatId::Pe32Plus);
    assert_eq!(plan.architecture, Architecture::X86_64);
    assert!(plan.sandbox_required);
    assert!(plan.permissions_required);

    // Different detected format/architecture must not match.
    let elf = detected_fixture("elf64_x86_64_real_executable");
    assert!(matches!(
        registry.plan_execution(&elf),
        Err(ExecutionError::NoRuntimeAvailable { .. })
    ));
    let arm_pe = detected_fixture("pe32plus_arm64_dll.dll");
    assert!(matches!(
        registry.plan_execution(&arm_pe),
        Err(ExecutionError::NoRuntimeAvailable { .. })
    ));

    // Even a mock runtime that claims APK support cannot plan execution for a
    // detected APK because detection exposes no architecture for it.
    let mut apk_registry = RuntimeRegistry::new();
    let apk_mock = RuntimeEntry::new(
        "mock-apk",
        "Mock APK runtime",
        &[FormatId::Apk],
        &[Architecture::Aarch64],
        Capability::SandboxedExecution,
        Availability::Available,
    );
    apk_registry.register(apk_mock).unwrap();
    let apk = detected_fixture("apk_valid.apk");
    assert_eq!(
        apk_registry.plan_execution(&apk),
        Err(ExecutionError::ArchitectureUnknown)
    );
}

#[test]
fn detection_only_and_unavailable_runtimes_are_never_planned() {
    let mut registry = RuntimeRegistry::new();
    let inspector = RuntimeEntry::new(
        "inspector",
        "Detection-only inspector",
        &[FormatId::Pe32Plus],
        &[Architecture::X86_64],
        Capability::DetectionOnly,
        Availability::Available,
    );
    let missing = RuntimeEntry::new(
        "missing",
        "Not installed runtime",
        &[FormatId::Pe32Plus],
        &[Architecture::X86_64],
        Capability::SandboxedExecution,
        Availability::Unavailable(UnavailableReason::NotInstalled),
    );
    registry.register(inspector).unwrap();
    registry.register(missing).unwrap();

    let pe = detected_fixture("pe32plus_x86_64_real.exe");
    assert!(matches!(
        registry.plan_execution(&pe),
        Err(ExecutionError::NoRuntimeAvailable { .. })
    ));
    assert_eq!(
        registry.register(missing),
        Err(RegistryError::DuplicateRuntimeId)
    );
}
