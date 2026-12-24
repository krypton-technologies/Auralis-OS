//! x86_64 page-table entry flags and entry encoding.

use crate::address::{PhysAddr, MAX_PHYS_ADDR, PAGE_MASK, PAGE_SHIFT};

/// Present bit in a page-table entry.
pub const PTE_PRESENT: usize = 1 << 0;
/// Read/write bit in a page-table entry.
pub const PTE_WRITABLE: usize = 1 << 1;
/// User/supervisor bit in a page-table entry.
pub const PTE_USER: usize = 1 << 2;
/// Write-through bit in a page-table entry.
pub const PTE_WRITE_THROUGH: usize = 1 << 3;
/// Cache-disable bit in a page-table entry.
pub const PTE_CACHE_DISABLE: usize = 1 << 4;
/// Accessed bit in a page-table entry.
pub const PTE_ACCESSED: usize = 1 << 5;
/// Dirty bit in a page-table entry.
pub const PTE_DIRTY: usize = 1 << 6;
/// Page-size bit (2 MiB / 1 GiB huge pages at non-leaf levels).
pub const PTE_PAGE_SIZE: usize = 1 << 7;
/// Global bit in a page-table entry.
pub const PTE_GLOBAL: usize = 1 << 8;
/// No-execute bit in a page-table entry.
pub const PTE_NO_EXECUTE: usize = 1 << 63;

/// Mask of physical-address bits (bits 12..51) in a page-table entry.
pub const PTE_ADDR_MASK: usize = ((1usize << 52) - 1) & !PAGE_MASK;

/// Software-friendly view of the flag bits in an x86_64 page-table entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PteFlags {
    /// Present bit.
    pub present: bool,
    /// Read/write bit (called "writable" throughout this crate).
    pub writable: bool,
    /// User/supervisor bit.
    pub user: bool,
    /// Write-through bit.
    pub wt: bool,
    /// Cache-disable bit.
    pub cd: bool,
    /// Accessed bit.
    pub accessed: bool,
    /// Dirty bit.
    pub dirty: bool,
    /// Page-size bit (huge page at a non-leaf level).
    pub ps: bool,
    /// Global bit.
    pub global_flag: bool,
    /// No-execute bit.
    pub nx: bool,
}

impl PteFlags {
    /// Create flags with every bit clear.
    pub const fn empty() -> Self {
        Self {
            present: false,
            writable: false,
            user: false,
            wt: false,
            cd: false,
            accessed: false,
            dirty: false,
            ps: false,
            global_flag: false,
            nx: false,
        }
    }

    /// Create flags with the present bit set and all other bits clear.
    pub const fn present_only() -> Self {
        let mut flags = Self::empty();
        flags.present = true;
        flags
    }

    /// Create supervisor read-only flags (present, NX).
    pub const fn kernel_ro() -> Self {
        let mut flags = Self::empty();
        flags.present = true;
        flags.nx = true;
        flags
    }

    /// Create supervisor read/write flags (present, writable, NX).
    ///
    /// Marking writable pages non-executable keeps the mapping W^X-safe.
    pub const fn kernel_rw() -> Self {
        let mut flags = Self::empty();
        flags.present = true;
        flags.writable = true;
        flags.nx = true;
        flags
    }

    /// Create user read/write flags (present, writable, user, NX).
    pub const fn user_rw() -> Self {
        let mut flags = Self::empty();
        flags.present = true;
        flags.writable = true;
        flags.user = true;
        flags.nx = true;
        flags
    }

    /// Decode the architectural flag bits from a raw value.
    pub const fn from_bits(bits: usize) -> Self {
        Self {
            present: bits & PTE_PRESENT != 0,
            writable: bits & PTE_WRITABLE != 0,
            user: bits & PTE_USER != 0,
            wt: bits & PTE_WRITE_THROUGH != 0,
            cd: bits & PTE_CACHE_DISABLE != 0,
            accessed: bits & PTE_ACCESSED != 0,
            dirty: bits & PTE_DIRTY != 0,
            ps: bits & PTE_PAGE_SIZE != 0,
            global_flag: bits & PTE_GLOBAL != 0,
            nx: bits & PTE_NO_EXECUTE != 0,
        }
    }

    /// Encode these flags into the architecturally defined bit positions.
    pub const fn bits(self) -> usize {
        let mut bits = 0usize;
        if self.present {
            bits |= PTE_PRESENT;
        }
        if self.writable {
            bits |= PTE_WRITABLE;
        }
        if self.user {
            bits |= PTE_USER;
        }
        if self.wt {
            bits |= PTE_WRITE_THROUGH;
        }
        if self.cd {
            bits |= PTE_CACHE_DISABLE;
        }
        if self.accessed {
            bits |= PTE_ACCESSED;
        }
        if self.dirty {
            bits |= PTE_DIRTY;
        }
        if self.ps {
            bits |= PTE_PAGE_SIZE;
        }
        if self.global_flag {
            bits |= PTE_GLOBAL;
        }
        if self.nx {
            bits |= PTE_NO_EXECUTE;
        }
        bits
    }

    /// Return true when the flags do not request a writable+executable page.
    ///
    /// A page is executable when `nx` is clear. W^X policy rejects flags that
    /// are both writable and executable.
    pub const fn is_wx_safe(self) -> bool {
        !(self.writable && !self.nx)
    }

    /// Set the present bit.
    pub const fn set_present(&mut self, present: bool) {
        self.present = present;
    }

    /// Return whether the present bit is set.
    pub const fn is_present(self) -> bool {
        self.present
    }

    /// Set the read/write bit.
    pub const fn set_writable(&mut self, writable: bool) {
        self.writable = writable;
    }

    /// Return whether the read/write bit is set.
    pub const fn is_writable(self) -> bool {
        self.writable
    }

    /// Set the user/supervisor bit.
    pub const fn set_user(&mut self, user: bool) {
        self.user = user;
    }

    /// Return whether the user bit is set.
    pub const fn is_user(self) -> bool {
        self.user
    }

    /// Set the no-execute bit.
    pub const fn set_nx(&mut self, nx: bool) {
        self.nx = nx;
    }

    /// Return whether the no-execute bit is set.
    pub const fn is_nx(self) -> bool {
        self.nx
    }
}

/// A single x86_64 page-table entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pte {
    /// Raw 64-bit entry value represented as `usize` on x86_64.
    pub raw: usize,
    /// Decoded flags corresponding to `raw`.
    pub flags: PteFlags,
}

impl Pte {
    /// Construct a PTE from a raw value and explicitly supplied flags.
    pub const fn new(raw: usize, flags: PteFlags) -> Self {
        Self { raw, flags }
    }

    /// Construct a PTE from a raw value, decoding its flags.
    pub const fn from_raw(raw: usize) -> Self {
        Self {
            raw,
            flags: PteFlags::from_bits(raw),
        }
    }

    /// Construct a PTE pointing at a physical page frame number.
    pub const fn from_pfn(pfn: usize, flags: PteFlags) -> Self {
        let raw = ((pfn << PAGE_SHIFT) & PTE_ADDR_MASK) | flags.bits();
        Self { raw, flags }
    }

    /// Construct a PTE for an aligned physical address, or return `None`.
    pub const fn from_phys(addr: PhysAddr, flags: PteFlags) -> Option<Self> {
        if (addr.0 & PAGE_MASK) != 0 || addr.0 >= MAX_PHYS_ADDR {
            return None;
        }
        Some(Self::from_pfn(addr.0 >> PAGE_SHIFT, flags))
    }

    /// Return the raw architectural PTE value.
    pub const fn raw(self) -> usize {
        self.raw
    }

    /// Extract the physical page frame number from this entry.
    pub const fn pfn(self) -> usize {
        (self.raw & PTE_ADDR_MASK) >> PAGE_SHIFT
    }

    /// Return the physical base address stored in this entry.
    pub const fn phys_addr(self) -> PhysAddr {
        PhysAddr(self.raw & PTE_ADDR_MASK)
    }

    /// Replace the physical page frame number while preserving flag bits.
    pub fn set_pfn(&mut self, pfn: usize) {
        self.raw = (self.raw & !PTE_ADDR_MASK) | ((pfn << PAGE_SHIFT) & PTE_ADDR_MASK);
        self.flags = PteFlags::from_bits(self.raw);
    }

    /// Replace the physical address while preserving flag bits.
    pub fn set_phys_addr(&mut self, addr: PhysAddr) {
        self.set_pfn(addr.0 >> PAGE_SHIFT);
    }

    fn set_flag_bit(&mut self, mask: usize, value: bool) {
        if value {
            self.raw |= mask;
        } else {
            self.raw &= !mask;
        }
        self.flags = PteFlags::from_bits(self.raw);
    }

    /// Return whether this entry is present.
    pub const fn is_present(self) -> bool {
        self.raw & PTE_PRESENT != 0
    }

    /// Set the present bit.
    pub fn set_present(&mut self, present: bool) {
        self.set_flag_bit(PTE_PRESENT, present);
    }

    /// Return whether this entry is writable.
    pub const fn is_writable(self) -> bool {
        self.raw & PTE_WRITABLE != 0
    }

    /// Set the writable bit.
    pub fn set_writable(&mut self, writable: bool) {
        self.set_flag_bit(PTE_WRITABLE, writable);
    }

    /// Return whether this entry is user-accessible.
    pub const fn is_user(self) -> bool {
        self.raw & PTE_USER != 0
    }

    /// Set the user bit.
    pub fn set_user(&mut self, user: bool) {
        self.set_flag_bit(PTE_USER, user);
    }

    /// Return whether this entry has the no-execute bit set.
    pub const fn is_nx(self) -> bool {
        self.raw & PTE_NO_EXECUTE != 0
    }

    /// Set the no-execute bit.
    pub fn set_nx(&mut self, nx: bool) {
        self.set_flag_bit(PTE_NO_EXECUTE, nx);
    }

    /// Return whether this entry is executable (NX clear).
    pub const fn is_executable(self) -> bool {
        !self.is_nx()
    }

    /// Return whether the page-size (huge page) bit is set.
    pub const fn is_huge(self) -> bool {
        self.raw & PTE_PAGE_SIZE != 0
    }

    /// Set the page-size (huge page) bit.
    pub fn set_huge(&mut self, huge: bool) {
        self.set_flag_bit(PTE_PAGE_SIZE, huge);
    }

    /// Return the flag bits of this entry.
    pub const fn flags_bits(self) -> usize {
        self.flags.bits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_round_trip_architectural_bits() {
        let flags = PteFlags {
            present: true,
            writable: true,
            user: true,
            wt: true,
            cd: true,
            accessed: true,
            dirty: true,
            ps: true,
            global_flag: true,
            nx: true,
        };
        let bits = flags.bits();
        assert_eq!(bits, 0x1FF | PTE_NO_EXECUTE);
        assert_eq!(PteFlags::from_bits(bits), flags);
    }

    #[test]
    fn pte_encodes_and_decodes_physical_address() {
        let flags = PteFlags::kernel_rw();
        let pte = Pte::from_phys(PhysAddr(0x1234_5000), flags).expect("aligned address");
        assert_eq!(pte.phys_addr(), PhysAddr(0x1234_5000));
        assert_eq!(pte.pfn(), 0x12345);
        assert!(pte.is_present());
        assert!(pte.is_writable());
        assert!(pte.is_nx());
        assert!(!pte.is_huge());
    }

    #[test]
    fn pte_rejects_unaligned_or_out_of_range_physical_address() {
        let flags = PteFlags::kernel_ro();
        assert!(Pte::from_phys(PhysAddr(0x1001), flags).is_none());
        assert!(Pte::from_phys(PhysAddr(MAX_PHYS_ADDR), flags).is_none());
    }

    #[test]
    fn pte_set_flags_synchronizes_decoded_flags() {
        let mut pte = Pte::from_raw(0);
        pte.set_present(true);
        pte.set_writable(true);
        pte.set_user(true);
        pte.set_nx(true);
        assert_eq!(pte.flags, PteFlags::from_bits(pte.raw));
        assert!(pte.flags.present);
        assert!(pte.flags.nx);
    }

    #[test]
    fn wx_policy_rejects_writable_executable_flags() {
        let mut flags = PteFlags::empty();
        flags.present = true;
        flags.writable = true;
        assert!(!flags.is_wx_safe());
        flags.nx = true;
        assert!(flags.is_wx_safe());
    }
}
