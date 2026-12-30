//! Core memory-management types shared by the kernel and host tests.

/// Page-table levels in the x86_64 four-level hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageLevel {
    /// Level 4: Page Map Level 4.
    PML4,
    /// Level 3: Page Directory Pointer Table.
    PDPT,
    /// Level 2: Page Directory.
    PD,
    /// Level 1: Page Table.
    PT,
}

/// Shift for the PML4 index (bits 47..39).
pub const PML4_SHIFT: usize = 39;
/// Shift for the PDPT index (bits 38..30).
pub const PDPT_SHIFT: usize = 30;
/// Shift for the PD index (bits 29..21).
pub const PD_SHIFT: usize = 21;
/// Shift for the PT index (bits 20..12).
pub const PT_SHIFT: usize = 12;

/// Mask for a 9-bit page-table index.
pub const PML4_IDX_MASK: usize = 0x1FF;
/// Mask for a 9-bit page-table index.
pub const PDPT_IDX_MASK: usize = 0x1FF;
/// Mask for a 9-bit page-table index.
pub const PD_IDX_MASK: usize = 0x1FF;
/// Mask for a 9-bit page-table index.
pub const PT_IDX_MASK: usize = 0x1FF;

impl PageLevel {
    /// Return the shift amount for this level.
    pub const fn shift(self) -> usize {
        match self {
            Self::PML4 => PML4_SHIFT,
            Self::PDPT => PDPT_SHIFT,
            Self::PD => PD_SHIFT,
            Self::PT => PT_SHIFT,
        }
    }

    /// Return the 9-bit index mask for this level.
    pub const fn mask(self) -> usize {
        match self {
            Self::PML4 => PML4_IDX_MASK,
            Self::PDPT => PDPT_IDX_MASK,
            Self::PD => PD_IDX_MASK,
            Self::PT => PT_IDX_MASK,
        }
    }

    /// Extract this level's index from a virtual address.
    pub const fn index(self, virt: usize) -> usize {
        (virt >> self.shift()) & self.mask()
    }
}

/// Build a PML4 table index from a virtual address.
pub const fn pml4_index(virt: usize) -> usize {
    PageLevel::PML4.index(virt)
}

/// Build a PDPT table index from a virtual address.
pub const fn pdpt_index(virt: usize) -> usize {
    PageLevel::PDPT.index(virt)
}

/// Build a PD table index from a virtual address.
pub const fn pd_index(virt: usize) -> usize {
    PageLevel::PD.index(virt)
}

/// Build a PT table index from a virtual address.
pub const fn pt_index(virt: usize) -> usize {
    PageLevel::PT.index(virt)
}

/// Errors returned by frame allocation and memory-map initialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocError {
    /// Frame index or memory range lies outside allocator bounds.
    OutOfBounds,
    /// An attempt was made to free a frame that is already free.
    DoubleFree,
    /// An attempt was made to free a permanently reserved frame.
    ReservedFrame,
    /// An address is not valid for this operation.
    InvalidAddress,
    /// An address, length, or table is not aligned correctly.
    InvalidAlignment,
    /// The requested allocator capacity is invalid.
    InvalidCapacity,
    /// The memory map requires more frames than the allocator can track.
    CapacityExceeded,
    /// The supplied memory map is malformed or inconsistent.
    InvalidMemoryMap,
    /// No free frame remains.
    OutOfMemory,
}

impl core::fmt::Display for AllocError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let text = match self {
            Self::OutOfBounds => "frame or range out of bounds",
            Self::DoubleFree => "double free of frame",
            Self::ReservedFrame => "frame is permanently reserved",
            Self::InvalidAddress => "invalid address",
            Self::InvalidAlignment => "invalid alignment",
            Self::InvalidCapacity => "invalid allocator capacity",
            Self::CapacityExceeded => "memory map exceeds allocator capacity",
            Self::InvalidMemoryMap => "invalid memory map",
            Self::OutOfMemory => "out of memory",
        };
        f.write_str(text)
    }
}

/// Authoritative Limine `LIMINE_MEMMAP_USABLE` value.
pub const LIMINE_MEMMAP_USABLE: u64 = 0;
/// Authoritative Limine `LIMINE_MEMMAP_RESERVED` value.
pub const LIMINE_MEMMAP_RESERVED: u64 = 1;
/// Authoritative Limine `LIMINE_MEMMAP_ACPI_RECLAIMABLE` value.
pub const LIMINE_MEMMAP_ACPI_RECLAIMABLE: u64 = 2;
/// Authoritative Limine `LIMINE_MEMMAP_ACPI_NVS` value.
pub const LIMINE_MEMMAP_ACPI_NVS: u64 = 3;
/// Authoritative Limine `LIMINE_MEMMAP_BAD_MEMORY` value.
pub const LIMINE_MEMMAP_BAD_MEMORY: u64 = 4;
/// Authoritative Limine `LIMINE_MEMMAP_BOOTLOADER_RECLAIMABLE` value.
pub const LIMINE_MEMMAP_BOOTLOADER_RECLAIMABLE: u64 = 5;
/// Authoritative Limine `LIMINE_MEMMAP_EXECUTABLE_AND_MODULES` value.
pub const LIMINE_MEMMAP_EXECUTABLE_AND_MODULES: u64 = 6;
/// Authoritative Limine `LIMINE_MEMMAP_FRAMEBUFFER` value.
pub const LIMINE_MEMMAP_FRAMEBUFFER: u64 = 7;
/// Authoritative Limine `LIMINE_MEMMAP_RESERVED_MAPPED` value.
pub const LIMINE_MEMMAP_RESERVED_MAPPED: u64 = 8;

/// Physical memory region types from the Limine memory map.
///
/// Discriminants follow `limine.h` from Limine v12.12.0
/// (`build/tools/limine-v12.12.0/limine-12.12.0/limine-protocol/include/limine.h`).
/// The protocol stores the type as a `uint64_t`; any value outside the
/// documented constants is preserved as [`MemoryType::Unknown`] instead of
/// being truncated or mapped to a known type.
///
/// Only [`MemoryType::Usable`] is immediately allocatable. Reclaimable
/// categories (`AcpiReclaimable`, `BootloaderReclaimable`) remain permanently
/// reserved until a deliberate reclamation mechanism exists; `ReservedMapped`
/// describes reserved memory that the bootloader has already mapped, not free
/// RAM. `Available` is an alias for `Usable`; `DeviceMemory` describes
/// memory that is reserved for device use and is not available for general
/// allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryType {
    /// `LIMINE_MEMMAP_USABLE` (0): physical memory available for allocation.
    /// Alias: `Available`.
    Usable,
    /// `LIMINE_MEMMAP_RESERVED` (1): reserved memory that must not be used.
    Reserved,
    /// `LIMINE_MEMMAP_ACPI_RECLAIMABLE` (2): ACPI reclaimable memory.
    /// Kept reserved until deliberate reclamation exists.
    AcpiReclaimable,
    /// `LIMINE_MEMMAP_ACPI_NVS` (3): ACPI non-volatile storage memory.
    AcpiNvs,
    /// `LIMINE_MEMMAP_BAD_MEMORY` (4): unusable/bad physical memory.
    BadMemory,
    /// `LIMINE_MEMMAP_BOOTLOADER_RECLAIMABLE` (5): bootloader-reclaimable
    /// memory. Kept reserved until deliberate reclamation exists.
    BootloaderReclaimable,
    /// `LIMINE_MEMMAP_EXECUTABLE_AND_MODULES` (6): executable and loaded
    /// module memory, including the kernel image.
    ExecutableAndModules,
    /// `LIMINE_MEMMAP_FRAMEBUFFER` (7): framebuffer memory.
    Framebuffer,
    /// `LIMINE_MEMMAP_RESERVED_MAPPED` (8): reserved memory already mapped by
    /// the bootloader; not available RAM.
    ReservedMapped,
    /// Alias for `Usable`; physical memory available for allocation.
    Available,
    /// Memory reserved for device use, not available for general allocation.
    DeviceMemory,
    /// An unknown/future raw Limine type value, preserved verbatim.
    Unknown(u64),
}

impl MemoryType {
    /// Decode a raw Limine memory-map type (`limine_memmap_entry.type`).
    ///
    /// Unknown values are preserved in [`MemoryType::Unknown`] and are never
    /// treated as allocatable memory.
    pub const fn from_raw(raw: u64) -> Self {
        match raw {
            LIMINE_MEMMAP_USABLE => Self::Usable,
            LIMINE_MEMMAP_RESERVED => Self::Reserved,
            LIMINE_MEMMAP_ACPI_RECLAIMABLE => Self::AcpiReclaimable,
            LIMINE_MEMMAP_ACPI_NVS => Self::AcpiNvs,
            LIMINE_MEMMAP_BAD_MEMORY => Self::BadMemory,
            LIMINE_MEMMAP_BOOTLOADER_RECLAIMABLE => Self::BootloaderReclaimable,
            LIMINE_MEMMAP_EXECUTABLE_AND_MODULES => Self::ExecutableAndModules,
            LIMINE_MEMMAP_FRAMEBUFFER => Self::Framebuffer,
            LIMINE_MEMMAP_RESERVED_MAPPED => Self::ReservedMapped,
            other => Self::Unknown(other),
        }
    }

    /// Alias for [`MemoryType::from_raw`] emphasizing the Limine ABI source.
    pub const fn from_limine_raw(raw: u64) -> Self {
        Self::from_raw(raw)
    }

    /// Encode this type back to its raw Limine value.
    ///
    /// Known variants map to their documented discriminant; `Unknown(raw)`
    /// returns the preserved raw value. `Available` maps to the same discriminant
    /// as `Usable` (0), since it is an alias for allocatable memory.
    /// `DeviceMemory` has no standard Limine discriminant; it returns the
    /// preserved raw value (treated as `Unknown` when coming from the protocol).
    pub const fn to_raw(self) -> u64 {
        match self {
            Self::Usable => LIMINE_MEMMAP_USABLE,
            Self::Reserved => LIMINE_MEMMAP_RESERVED,
            Self::AcpiReclaimable => LIMINE_MEMMAP_ACPI_RECLAIMABLE,
            Self::AcpiNvs => LIMINE_MEMMAP_ACPI_NVS,
            Self::BadMemory => LIMINE_MEMMAP_BAD_MEMORY,
            Self::BootloaderReclaimable => LIMINE_MEMMAP_BOOTLOADER_RECLAIMABLE,
            Self::ExecutableAndModules => LIMINE_MEMMAP_EXECUTABLE_AND_MODULES,
            Self::Framebuffer => LIMINE_MEMMAP_FRAMEBUFFER,
            Self::ReservedMapped => LIMINE_MEMMAP_RESERVED_MAPPED,
            Self::Available => LIMINE_MEMMAP_USABLE, // alias for Usable
            Self::DeviceMemory => Self::Unknown(0).to_raw(), // no standard discriminant
            Self::Unknown(raw) => raw,
        }
    }

    /// Attempt to encode this type back to its raw Limine value, returning `None`
    /// for types that have no valid Limine discriminant.
    ///
    /// This is useful for distinguishing `DeviceMemory` from `Usable`, since
    /// `DeviceMemory.to_raw()` returns 0 (the same as `Usable`), but `try_to_raw()`
    /// makes the distinction explicit.
    ///
    /// Returns `None` only for `DeviceMemory`, which has no standard Limine
    /// discriminant. All other variants return `Some(raw)`.
    pub const fn try_to_raw(self) -> Option<u64> {
        match self {
            Self::DeviceMemory => None,
            _ => Some(self.to_raw()),
        }
    }

    /// Return true only for genuinely available/allocatable RAM.
    ///
    /// Both `Usable` and its `Available` alias return `true`. Reserved, ACPI,
    /// bootloader-reclaimable, bad, executable/module, framebuffer,
    /// reserved-mapped, device-memory, and unknown types all return `false`.
    /// Reclaimable types are deliberately kept unavailable until an explicit
    /// reclamation mechanism exists.
    pub const fn is_available(self) -> bool {
        matches!(self, Self::Usable | Self::Available)
    }

    /// Return true for reclaimable categories that are still not immediately
    /// available without deliberate reclamation.
    pub const fn is_reclaimable(self) -> bool {
        matches!(self, Self::AcpiReclaimable | Self::BootloaderReclaimable)
    }

    /// Return true for an unrecognized raw Limine type.
    pub const fn is_unknown(self) -> bool {
        matches!(self, Self::Unknown(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_type_matches_authoritative_limine_discriminants() {
        let expected = [
            (0, MemoryType::Usable),
            (1, MemoryType::Reserved),
            (2, MemoryType::AcpiReclaimable),
            (3, MemoryType::AcpiNvs),
            (4, MemoryType::BadMemory),
            (5, MemoryType::BootloaderReclaimable),
            (6, MemoryType::ExecutableAndModules),
            (7, MemoryType::Framebuffer),
            (8, MemoryType::ReservedMapped),
        ];
        for (raw, ty) in expected {
            assert_eq!(MemoryType::from_raw(raw), ty);
            assert_eq!(MemoryType::from_limine_raw(raw), ty);
            assert_eq!(ty.to_raw(), raw);
        }
        for raw in 1..=8u64 {
            assert!(!MemoryType::from_raw(raw).is_available());
        }
        assert!(MemoryType::from_raw(0).is_available());
        assert!(MemoryType::AcpiReclaimable.is_reclaimable());
        assert!(MemoryType::BootloaderReclaimable.is_reclaimable());
        assert!(!MemoryType::AcpiReclaimable.is_available());
        assert!(!MemoryType::BootloaderReclaimable.is_available());
    }

    #[test]
    fn memory_type_preserves_unknown_values_and_never_marks_them_available() {
        for raw in [9u64, 10, 42, 0xFFFF_FFFF, u32::MAX as u64, u64::MAX] {
            let ty = MemoryType::from_raw(raw);
            assert_eq!(ty, MemoryType::Unknown(raw));
            assert!(ty.is_unknown());
            assert!(!ty.is_available());
            assert!(!ty.is_reclaimable());
            assert_eq!(ty.to_raw(), raw);
        }
    }

    #[test]
    fn memory_type_available_alias_is_allocatable_but_device_memory_is_not() {
        assert!(MemoryType::Available.is_available());
        assert_eq!(MemoryType::Available.to_raw(), 0);
        assert_eq!(MemoryType::Available.try_to_raw(), Some(0));
        assert!(!MemoryType::Available.is_unknown());
        assert!(!MemoryType::Available.is_reclaimable());

        // DeviceMemory is a known, explicitly non-allocatable category even
        // though it has no standard Limine raw discriminant.
        let device = MemoryType::DeviceMemory;
        assert!(
            !device.is_available(),
            "DeviceMemory must never be allocatable"
        );
        assert!(!device.is_reclaimable());
        assert!(
            !device.is_unknown(),
            "DeviceMemory is known, not Unknown(raw)"
        );
        assert!(!MemoryType::Reserved.is_available());
        assert!(!MemoryType::AcpiNvs.is_available());
        assert!(!MemoryType::BadMemory.is_available());
        assert!(!MemoryType::ExecutableAndModules.is_available());
        assert!(!MemoryType::Framebuffer.is_available());
        assert!(!MemoryType::ReservedMapped.is_available());
        assert!(!MemoryType::Unknown(42).is_available());
    }

    #[test]
    fn memory_type_discriminant_conversion_distinguishes_device_memory() {
        let all_known = [
            (MemoryType::Usable, Some(0)),
            (MemoryType::Reserved, Some(1)),
            (MemoryType::AcpiReclaimable, Some(2)),
            (MemoryType::AcpiNvs, Some(3)),
            (MemoryType::BadMemory, Some(4)),
            (MemoryType::BootloaderReclaimable, Some(5)),
            (MemoryType::ExecutableAndModules, Some(6)),
            (MemoryType::Framebuffer, Some(7)),
            (MemoryType::ReservedMapped, Some(8)),
            (MemoryType::Available, Some(0)),
            (MemoryType::Unknown(42), Some(42)),
        ];
        for (ty, expected) in all_known {
            assert_eq!(ty.try_to_raw(), expected);
            assert_eq!(ty.to_raw(), expected.unwrap());
        }
        let device = MemoryType::DeviceMemory;
        assert_eq!(device.try_to_raw(), None);
        // Legacy raw conversion cannot represent DeviceMemory; callers that
        // need type safety must use try_to_raw().
        assert_eq!(device.to_raw(), 0);
        assert_ne!(MemoryType::from_raw(0), MemoryType::DeviceMemory);

        // Only known non-available categories are reclaimable.
        for ty in [
            MemoryType::AcpiReclaimable,
            MemoryType::BootloaderReclaimable,
        ] {
            assert!(ty.is_reclaimable());
            assert!(!ty.is_available());
        }
        for ty in [
            MemoryType::Usable,
            MemoryType::Available,
            MemoryType::Reserved,
            MemoryType::AcpiNvs,
            MemoryType::BadMemory,
            MemoryType::ExecutableAndModules,
            MemoryType::Framebuffer,
            MemoryType::ReservedMapped,
            MemoryType::DeviceMemory,
            MemoryType::Unknown(7),
        ] {
            assert!(!ty.is_reclaimable(), "{ty:?} unexpectedly reclaimable");
        }
    }
}
