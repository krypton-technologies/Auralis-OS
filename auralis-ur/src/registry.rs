//! Runtime registry foundation.
//!
//! The registry tracks compatibility runtimes, the formats and architectures
//! they are designed to handle, and whether they are actually available on the
//! running system.
//!
//! Honesty rules enforced by this module:
//!
//! * Detection never implies execution. A [`Capability`] of
//!   [`Capability::SandboxedExecution`] describes a runtime's *design*, not its
//!   availability.
//! * [`RuntimeEntry::can_execute`] requires both an available runtime and a
//!   sandboxed-execution capability.
//! * The built-in candidate registry registers every known runtime as
//!   [`Availability::Unavailable`] because no execution backend is implemented
//!   or integrated yet. There is no code in this crate that launches a process.
//! * When a runtime becomes available in the future, availability must come
//!   from a real probe of that runtime. The registry does not probe the
//!   filesystem or spawn processes itself.

use crate::detect::{Architecture, DetectionResult, FormatId};
use core::fmt;

/// Maximum number of runtimes a [`RuntimeRegistry`] can hold without allocation.
pub const MAX_RUNTIMES: usize = 16;

/// A runtime's maximum designed capability.
///
/// This is a declaration about what the runtime is intended to do. Availability
/// is tracked separately; see [`Availability`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// The runtime can only identify or inspect files; it cannot execute them.
    DetectionOnly,
    /// The runtime is designed to execute applications under AUR's sandbox.
    SandboxedExecution,
}

/// Why a runtime cannot currently be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnavailableReason {
    /// No execution backend or integration exists in Auralis OS yet.
    NotImplemented,
    /// Integration exists in principle, but the runtime is not installed.
    NotInstalled,
    /// The runtime is installed but has been disabled by configuration.
    Disabled,
    /// The runtime cannot run on this host platform/architecture.
    HostUnsupported,
}

impl UnavailableReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            UnavailableReason::NotImplemented => "not implemented",
            UnavailableReason::NotInstalled => "not installed",
            UnavailableReason::Disabled => "disabled",
            UnavailableReason::HostUnsupported => "host unsupported",
        }
    }
}

/// Whether a runtime can actually be used right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    /// A real availability probe confirmed the runtime can be used.
    Available,
    /// The runtime is not usable, with an honest reason.
    Unavailable(UnavailableReason),
}

impl Availability {
    pub const fn is_available(self) -> bool {
        matches!(self, Availability::Available)
    }
}

/// Description and current status of a compatibility runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeEntry {
    /// Stable unique identifier (for example `"wine"`).
    pub id: &'static str,
    /// Human-readable name.
    pub name: &'static str,
    /// Formats this runtime is designed to handle.
    pub formats: &'static [FormatId],
    /// Target-binary architectures this runtime is designed to handle.
    pub architectures: &'static [Architecture],
    /// Maximum designed capability. Does not imply availability.
    pub capability: Capability,
    /// Current availability, supplied by a real probe or set to unavailable.
    pub availability: Availability,
}

impl RuntimeEntry {
    /// Construct a runtime entry.
    pub const fn new(
        id: &'static str,
        name: &'static str,
        formats: &'static [FormatId],
        architectures: &'static [Architecture],
        capability: Capability,
        availability: Availability,
    ) -> Self {
        Self {
            id,
            name,
            formats,
            architectures,
            capability,
            availability,
        }
    }

    /// True when the runtime lists the format and can handle the architecture.
    ///
    /// When `architecture` is `None`, the check is format-level only.
    pub fn supports_format(&self, format: FormatId, architecture: Option<Architecture>) -> bool {
        if !self.formats.contains(&format) {
            return false;
        }
        match architecture {
            Some(arch) => self.architectures.is_empty() || self.architectures.contains(&arch),
            None => true,
        }
    }

    /// True only when the runtime is available, designed for sandboxed
    /// execution, and supports the format and architecture.
    pub fn can_execute(&self, format: FormatId, architecture: Option<Architecture>) -> bool {
        self.availability.is_available()
            && self.capability == Capability::SandboxedExecution
            && self.supports_format(format, architecture)
    }
}

/// Errors returned when registering a runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryError {
    /// No free slot remains in the registry.
    RegistryFull,
    /// A runtime with the same id is already registered.
    DuplicateRuntimeId,
    /// The descriptor has an empty id/name or no supported formats.
    InvalidDescriptor,
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RegistryError::RegistryFull => "runtime registry is full",
            RegistryError::DuplicateRuntimeId => "runtime id is already registered",
            RegistryError::InvalidDescriptor => "runtime descriptor is invalid",
        })
    }
}

/// A plan describing how an application *could* be started in a sandbox.
///
/// Producing a plan does not execute anything. This crate contains no process
/// launch code; an execution backend would have to honour this plan and the
/// sandbox requirements before any application could run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionPlan {
    /// Selected runtime identifier.
    pub runtime_id: &'static str,
    /// Detected format the plan applies to.
    pub format: FormatId,
    /// Detected binary architecture the plan applies to.
    pub architecture: Architecture,
    /// Always `true`: strict-by-default sandboxing is mandatory.
    pub sandbox_required: bool,
    /// Always `true`: explicit per-application permissions are mandatory.
    pub permissions_required: bool,
}

/// Reason execution planning failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionError {
    /// The detected format does not expose a CPU architecture, so no runtime
    /// can be selected safely yet.
    ArchitectureUnknown,
    /// No available runtime can execute this format and architecture.
    NoRuntimeAvailable {
        format: FormatId,
        architecture: Architecture,
    },
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExecutionError::ArchitectureUnknown => {
                f.write_str("detected format does not expose a CPU architecture")
            }
            ExecutionError::NoRuntimeAvailable {
                format,
                architecture,
            } => write!(
                f,
                "no available runtime supports {format} ({architecture})"
            ),
        }
    }
}

/// Fixed-capacity, allocation-free registry of compatibility runtimes.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeRegistry {
    entries: [Option<RuntimeEntry>; MAX_RUNTIMES],
    count: usize,
}

impl RuntimeRegistry {
    /// Create an empty registry.
    pub const fn new() -> Self {
        Self {
            entries: [None; MAX_RUNTIMES],
            count: 0,
        }
    }

    /// Create a registry pre-populated with the known runtime candidates,
    /// every one marked unavailable because no backend is implemented yet.
    pub fn with_builtin_candidates() -> Self {
        let mut registry = Self::new();
        for entry in BUILTIN_CANDIDATES {
            // The candidate table is static and fits in MAX_RUNTIMES.
            let _ = registry.register(entry);
        }
        registry
    }

    /// Register a runtime descriptor.
    pub fn register(&mut self, entry: RuntimeEntry) -> Result<(), RegistryError> {
        if entry.id.is_empty() || entry.name.is_empty() || entry.formats.is_empty() {
            return Err(RegistryError::InvalidDescriptor);
        }
        if self.get(entry.id).is_some() {
            return Err(RegistryError::DuplicateRuntimeId);
        }
        if self.count >= MAX_RUNTIMES {
            return Err(RegistryError::RegistryFull);
        }
        self.entries[self.count] = Some(entry);
        self.count += 1;
        Ok(())
    }

    /// Look up a runtime by its stable id.
    pub fn get(&self, id: &str) -> Option<RuntimeEntry> {
        self.entries()
            .find(|entry| entry.id == id)
    }

    /// Iterate over all registered runtimes in registration order.
    pub fn entries(&self) -> impl Iterator<Item = RuntimeEntry> + '_ {
        self.entries[..self.count]
            .iter()
            .filter_map(|entry| *entry)
    }

    /// Number of registered runtimes.
    pub const fn len(&self) -> usize {
        self.count
    }

    /// True when no runtimes are registered.
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Return the first available runtime that can execute the format and
    /// architecture. With `architecture == None`, matching is format-level.
    pub fn available_for(
        &self,
        format: FormatId,
        architecture: Option<Architecture>,
    ) -> Option<RuntimeEntry> {
        self.entries()
            .find(|entry| entry.can_execute(format, architecture))
    }

    /// Produce an execution plan for a detected application.
    ///
    /// This never executes the application. It fails with
    /// [`ExecutionError::NoRuntimeAvailable`] whenever no genuinely available
    /// sandboxed runtime supports the detected format and architecture.
    pub fn plan_execution(
        &self,
        detection: &DetectionResult,
    ) -> Result<ExecutionPlan, ExecutionError> {
        let architecture = detection
            .architecture
            .ok_or(ExecutionError::ArchitectureUnknown)?;
        let runtime = self
            .available_for(detection.format, Some(architecture))
            .ok_or(ExecutionError::NoRuntimeAvailable {
                format: detection.format,
                architecture,
            })?;
        Ok(ExecutionPlan {
            runtime_id: runtime.id,
            format: detection.format,
            architecture,
            sandbox_required: true,
            permissions_required: true,
        })
    }
}

impl Default for RuntimeRegistry {
    fn default() -> Self {
        Self::with_builtin_candidates()
    }
}

// Note: `RuntimeEntry::architectures` lists the guest/target-binary
// architectures a runtime is designed to handle, not the host CPU it runs on.
// Host requirements (for example Box64 and FEX only running on non-x86_64
// hosts) are documented in docs/AUR_THIRD_PARTY_AUDIT.md and must be enforced
// by a real availability probe when an integration exists.

const PE_FORMATS: &[FormatId] = &[FormatId::Pe32, FormatId::Pe32Plus];
const ELF64_FORMATS: &[FormatId] = &[FormatId::Elf64];
const ELF_FORMATS: &[FormatId] = &[FormatId::Elf32, FormatId::Elf64];
const ANDROID_FORMATS: &[FormatId] = &[FormatId::Apk, FormatId::ApkSet, FormatId::Xapk];
const MACHO_FORMATS: &[FormatId] = &[FormatId::MachO64, FormatId::MachOFat];

const ARCH_X86_64: &[Architecture] = &[Architecture::X86_64];
const ARCH_WINE: &[Architecture] = &[Architecture::X86_64, Architecture::X86];
// Box64 translates x86_64 guest binaries to non-x86_64 hosts.
const ARCH_BOX64: &[Architecture] = &[Architecture::X86_64];
// FEX translates x86 and x86_64 guest binaries to ARM64 hosts.
const ARCH_FEX: &[Architecture] = &[Architecture::X86, Architecture::X86_64];
const ARCH_QEMU_USER: &[Architecture] = &[
    Architecture::X86,
    Architecture::X86_64,
    Architecture::Arm,
    Architecture::Aarch64,
    Architecture::RiscV32,
    Architecture::RiscV64,
    Architecture::Mips,
    Architecture::Mips64,
    Architecture::PowerPc,
    Architecture::PowerPc64,
];
const ARCH_ANDROID: &[Architecture] = &[
    Architecture::Aarch64,
    Architecture::Arm,
    Architecture::X86_64,
    Architecture::X86,
];

const NOT_IMPLEMENTED: Availability =
    Availability::Unavailable(UnavailableReason::NotImplemented);

/// Known runtime integration candidates. None of these are available on
/// Auralis OS today; they are listed so callers get an honest "unavailable"
/// answer instead of a false "unsupported" or a false "available".
const BUILTIN_CANDIDATES: [RuntimeEntry; 7] = [
    RuntimeEntry::new(
        "linux-elf-native",
        "Auralis native ELF loader (planned)",
        ELF64_FORMATS,
        ARCH_X86_64,
        Capability::SandboxedExecution,
        NOT_IMPLEMENTED,
    ),
    RuntimeEntry::new(
        "wine",
        "Wine (planned Windows PE compatibility layer)",
        PE_FORMATS,
        ARCH_WINE,
        Capability::SandboxedExecution,
        NOT_IMPLEMENTED,
    ),
    RuntimeEntry::new(
        "box64",
        "Box64 (planned x86_64 user-mode translator for non-x86_64 hosts)",
        ELF64_FORMATS,
        ARCH_BOX64,
        Capability::SandboxedExecution,
        NOT_IMPLEMENTED,
    ),
    RuntimeEntry::new(
        "fex",
        "FEX (planned x86/x86_64 translator for ARM64 hosts)",
        ELF_FORMATS,
        ARCH_FEX,
        Capability::SandboxedExecution,
        NOT_IMPLEMENTED,
    ),
    RuntimeEntry::new(
        "qemu-user",
        "QEMU user-mode emulation (planned)",
        ELF_FORMATS,
        ARCH_QEMU_USER,
        Capability::SandboxedExecution,
        NOT_IMPLEMENTED,
    ),
    RuntimeEntry::new(
        "android-art",
        "Android runtime / ART (planned)",
        ANDROID_FORMATS,
        ARCH_ANDROID,
        Capability::SandboxedExecution,
        NOT_IMPLEMENTED,
    ),
    RuntimeEntry::new(
        "darling",
        "Darling macOS compatibility layer (planned)",
        MACHO_FORMATS,
        ARCH_X86_64,
        Capability::SandboxedExecution,
        NOT_IMPLEMENTED,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{BinaryKind, DetectionResult, EntryPoint, EntryPointKind};

    fn pe_result() -> DetectionResult {
        DetectionResult {
            format: FormatId::Pe32Plus,
            architecture: Some(Architecture::X86_64),
            machine_raw: Some(0x8664),
            entry_point: Some(EntryPoint {
                value: 0x1000,
                kind: EntryPointKind::PeRva,
            }),
            kind: BinaryKind::Executable,
            container_entries: None,
        }
    }

    fn elf_result() -> DetectionResult {
        DetectionResult {
            format: FormatId::Elf64,
            architecture: Some(Architecture::X86_64),
            machine_raw: Some(62),
            entry_point: Some(EntryPoint {
                value: 0x401000,
                kind: EntryPointKind::ElfVirtualAddress,
            }),
            kind: BinaryKind::Executable,
            container_entries: None,
        }
    }

    fn empty_result() -> DetectionResult {
        DetectionResult {
            format: FormatId::Apk,
            architecture: None,
            machine_raw: None,
            entry_point: None,
            kind: BinaryKind::Package,
            container_entries: Some(3),
        }
    }

    #[test]
    fn builtin_registry_has_no_available_runtimes() {
        let registry = RuntimeRegistry::with_builtin_candidates();
        assert_eq!(registry.len(), 7);
        for entry in registry.entries() {
            assert!(!entry.availability.is_available(), "{} claimed available", entry.id);
            assert!(matches!(
                entry.availability,
                Availability::Unavailable(UnavailableReason::NotImplemented)
            ));
        }
        for (format, arch) in [
            (FormatId::Pe32Plus, Architecture::X86_64),
            (FormatId::Elf64, Architecture::X86_64),
            (FormatId::Apk, Architecture::Aarch64),
        ] {
            assert!(registry.available_for(format, Some(arch)).is_none());
        }
    }

    #[test]
    fn builtin_registry_refuses_to_plan_execution() {
        let registry = RuntimeRegistry::with_builtin_candidates();
        assert_eq!(
            registry.plan_execution(&pe_result()),
            Err(ExecutionError::NoRuntimeAvailable {
                format: FormatId::Pe32Plus,
                architecture: Architecture::X86_64,
            })
        );
        assert_eq!(
            registry.plan_execution(&elf_result()),
            Err(ExecutionError::NoRuntimeAvailable {
                format: FormatId::Elf64,
                architecture: Architecture::X86_64,
            })
        );
        assert_eq!(
            registry.plan_execution(&empty_result()),
            Err(ExecutionError::ArchitectureUnknown)
        );
    }

    #[test]
    fn registration_rejects_duplicates_and_invalid_descriptors() {
        let mut registry = RuntimeRegistry::new();
        let entry = RuntimeEntry::new(
            "test",
            "Test runtime",
            &[FormatId::Elf64],
            &[Architecture::X86_64],
            Capability::DetectionOnly,
            Availability::Unavailable(UnavailableReason::NotInstalled),
        );
        assert!(registry.register(entry).is_ok());
        assert_eq!(
            registry.register(entry),
            Err(RegistryError::DuplicateRuntimeId)
        );
        let invalid = RuntimeEntry::new("", "No id", &[FormatId::Elf64], &[], Capability::DetectionOnly, Availability::Available);
        assert_eq!(registry.register(invalid), Err(RegistryError::InvalidDescriptor));
    }

    #[test]
    fn registry_reports_full() {
        let mut registry = RuntimeRegistry::new();
        let ids = [
            "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12",
            "r13", "r14", "r15",
        ];
        for id in ids {
            let entry = RuntimeEntry::new(
                id,
                "Runtime",
                &[FormatId::Elf64],
                &[Architecture::X86_64],
                Capability::DetectionOnly,
                Availability::Unavailable(UnavailableReason::NotInstalled),
            );
            assert!(registry.register(entry).is_ok());
        }
        let extra = RuntimeEntry::new(
            "extra",
            "Runtime",
            &[FormatId::Elf64],
            &[Architecture::X86_64],
            Capability::DetectionOnly,
            Availability::Unavailable(UnavailableReason::NotInstalled),
        );
        assert_eq!(registry.register(extra), Err(RegistryError::RegistryFull));
    }

    #[test]
    fn available_sandboxed_runtime_can_be_planned() {
        let mut registry = RuntimeRegistry::new();
        let mock = RuntimeEntry::new(
            "mock-wine",
            "Mock runtime for tests",
            &[FormatId::Pe32Plus],
            &[Architecture::X86_64],
            Capability::SandboxedExecution,
            Availability::Available,
        );
        registry.register(mock).unwrap();
        assert_eq!(
            registry.available_for(FormatId::Pe32Plus, Some(Architecture::X86_64)),
            Some(mock)
        );
        assert!(registry
            .available_for(FormatId::Pe32Plus, Some(Architecture::Aarch64))
            .is_none());
        let plan = registry.plan_execution(&pe_result()).unwrap();
        assert_eq!(plan.runtime_id, "mock-wine");
        assert_eq!(plan.format, FormatId::Pe32Plus);
        assert_eq!(plan.architecture, Architecture::X86_64);
        assert!(plan.sandbox_required);
        assert!(plan.permissions_required);
    }

    #[test]
    fn detection_only_runtime_cannot_be_planned() {
        let mut registry = RuntimeRegistry::new();
        let inspector = RuntimeEntry::new(
            "mock-inspector",
            "Mock inspector",
            &[FormatId::Pe32Plus],
            &[Architecture::X86_64],
            Capability::DetectionOnly,
            Availability::Available,
        );
        registry.register(inspector).unwrap();
        assert!(registry
            .available_for(FormatId::Pe32Plus, Some(Architecture::X86_64))
            .is_none());
        assert!(registry.plan_execution(&pe_result()).is_err());
    }

    #[test]
    fn unavailable_runtime_is_not_planned() {
        let mut registry = RuntimeRegistry::new();
        let unavailable = RuntimeEntry::new(
            "mock-missing",
            "Mock missing runtime",
            &[FormatId::Pe32Plus],
            &[Architecture::X86_64],
            Capability::SandboxedExecution,
            Availability::Unavailable(UnavailableReason::NotInstalled),
        );
        registry.register(unavailable).unwrap();
        assert!(registry
            .available_for(FormatId::Pe32Plus, Some(Architecture::X86_64))
            .is_none());
        assert_eq!(
            registry.plan_execution(&pe_result()),
            Err(ExecutionError::NoRuntimeAvailable {
                format: FormatId::Pe32Plus,
                architecture: Architecture::X86_64,
            })
        );
    }
}
