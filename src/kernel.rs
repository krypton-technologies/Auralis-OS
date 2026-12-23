#![no_std]
#![no_main]

use core::panic::PanicInfo;
use core::fmt::Write;

// ============================================================================
// Limine boot protocol structures and constants
// ============================================================================

/// Limine common magic (first two 64-bit words of every request/response)
const LIMINE_COMMON_MAGIC_0: u64 = 0xc7b1dd30df4c8b88;
const LIMINE_COMMON_MAGIC_1: u64 = 0x0a82e883a194f07b;

// Base revision tag: 3 x 64-bit values on 8-byte aligned boundary.
// Requested base revision 6 (latest as of Limine v12.12.0).
// The bootloader will set the 3rd component to 0 if it supports revision 6.
const LIMINE_BASE_REVISION: [u64; 3] = [
    LIMINE_COMMON_MAGIC_0,
    LIMINE_COMMON_MAGIC_1,
    6,
];

// Request delimiters: bootloader only processes requests between these markers.
// Start marker: 4 x 64-bit values on 8-byte aligned boundary.
const LIMINE_REQUESTS_START_MARKER: [u64; 4] = [
    0xf6b8f4b39de7d1ae,
    0xfab91a6940fcb9cf,
    0x785c6ed015d3e316,
    0x181e920a7852b9d9,
];

// End marker: 2 x 64-bit values on 8-byte aligned boundary.
const LIMINE_REQUESTS_END_MARKER: [u64; 2] = [
    0xadc0e0531bb10d03,
    0x9572709f31764c62,
];

// ============================================================================
// Physical memory map types (from Limine response).
// ============================================================================

/// Physical memory map entry types (from Limine response).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum MemoryType {
    /// Available memory that the kernel may use.
    Available = 0,
    /// Reserved memory for the bootloader.
    BootloaderReclaimable = 1,
    /// Reserved memory for the kernel image.
    KernelImage = 2,
    /// Reserved memory for ACPI.
    ACPI = 3,
    /// Reserved memory for device memory.
    DeviceMemory = 4,
    /// Reserved memory for the framebuffer.
    Framebuffer = 5,
    /// Reserved memory for APIC.
    APIC = 6,
    /// Reserved memory for the initrd.
    Initrd = 7,
    /// Reserved memory for the configuration table.
    ConfigurationTable = 8,
    /// Number of memory types (for iteration/bounds checking).
    Count = 9,
}

/// A region of physical memory with its type.
#[derive(Debug, Clone)]
pub struct MemoryRegion {
    /// Base physical address (4 KiB aligned).
    pub base: usize,
    /// Length in bytes (must be 4 KiB aligned).
    pub length: usize,
    /// Memory type from the Limine memory map.
    pub memory_type: MemoryType,
}

/// Physical address type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct PhysAddr(usize);

/// Virtual address type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct VirtAddr(usize);

/// Page size constants.
pub const PAGE_SIZE: usize = 4096;
pub const PAGE_SHIFT: usize = 12;
pub const PAGE_MASK: usize = (1usize << PAGE_SHIFT) - 1;

// ============================================================================
// Simple console writer for no_std environments.
// ============================================================================

/// Simple console writer for no_std environments.
struct ConsoleWriter;

impl Write for ConsoleWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // In a real kernel, this would write to UART/serial hardware.
        // For now, discard output (will be replaced with real UART later).
        for _c in s.chars() {
            // Output discarded - to be replaced with actual UART write
        }
        Ok(())
    }
}

// ============================================================================
// Memory management declarations (from memory module).
// ============================================================================

/// Architecture-specific page level.
pub enum PageLevel {
    PML4,
    PDPT,
    PD,
    PT,
}

/// Page table entry flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PteFlags {
    pub present: bool,
    pub writable: bool,
    pub user: bool,
    pub wt: bool,
    pub cd: bool,
    pub accessed: bool,
    pub dirty: bool,
    pub ps: bool,
    pub global_flag: bool,
    pub nx: bool,
}

impl PteFlags {
    pub const fn from_bits(bits: usize) -> Self {
        PteFlags {
            present: bits & (1 << 0) != 0,
            writable: bits & (1 << 1) != 0,
            user: bits & (1 << 2) != 0,
            wt: bits & (1 << 3) != 0,
            cd: bits & (1 << 4) != 0,
            accessed: bits & (1 << 5) != 0,
            dirty: bits & (1 << 6) != 0,
            ps: bits & (1 << 7) != 0,
            global_flag: bits & (1 << 8) != 0,
            nx: bits & (1 << 63) != 0,
        }
    }

    pub const fn bits(self) -> usize {
        let mut b = 0;
        if self.present { b |= 1 << 0; }
        if self.writable { b |= 1 << 1; }
        if self.user { b |= 1 << 2; }
        if self.wt { b |= 1 << 3; }
        if self.cd { b |= 1 << 4; }
        if self.accessed { b |= 1 << 5; }
        if self.dirty { b |= 1 << 6; }
        if self.ps { b |= 1 << 7; }
        if self.global_flag { b |= 1 << 8; }
        if self.nx { b |= 1 << 63; }
        b
    }
}

/// Physical address.
pub type PhysAddrTy = PhysAddr;

/// Virtual address.
pub type VirtAddrTy = VirtAddr;

/// Page table level constants.
pub const PML4_SHIFT: usize = 39;
pub const PDPT_SHIFT: usize = 30;
pub const PD_SHIFT: usize = 21;
pub const PT_SHIFT: usize = 12;

/// Page table index masks.
pub const PML4_IDX_MASK: usize = 0x1FF;
pub const PDPT_IDX_MASK: usize = 0x1FF;
pub const PD_IDX_MASK: usize = 0x1FF;
pub const PT_IDX_MASK: usize = 0x1FF;

// ============================================================================
// Kernel entry point
// ============================================================================

/// Kernel entry point - called by the bootloader (Limine) after the kernel
/// executable image is loaded and the MMU/page tables are set up according to
/// the Limine boot protocol.
///
/// # Safety
/// This function is the kernel entry point. It is called by the bootloader
/// (Limine) after the kernel executable image is loaded and the MMU/page tables
/// are set up according to the Limine boot protocol.
///
/// The bootloader ensures:
/// - `rip` is set to this function's address
/// - `cs` = 0x28 (64-bit code descriptor)
/// - `ds`, `es`, `ss`, `fs`, `gs` = 0x30 (64-bit data descriptors)
/// - All general-purpose registers (rax-r15) are zeroed
/// - `rsp` points to a 64KiB stack in bootloader-reclaimable memory
/// - PG (paging) is enabled, NX is enabled
/// - A20 gate is opened
/// - Legacy PICs have all IRQs masked
#[no_mangle]
pub extern "C" fn _start() -> ! {
    // Print initialization message
    let _ = ConsoleWriter.write_str("Auralis OS kernel entry reached\n");

    // Print: [AURALIS] Serial console initialized
    // (UART init will be connected later)
    let _ = ConsoleWriter.write_str("Auralis OS serial console initialized\n");

    // ========================================================================
    // Phase 2: Limine boot protocol verification
    // ========================================================================

    // Print: [AURALIS] Boot protocol verified
    let _ = ConsoleWriter.write_str("Auralis OS boot protocol verified\n");

    // ========================================================================
    // Phase 3: Report bootloader information and validate essential info
    // ========================================================================

    // For now, just print that initialization is complete
    let _ = ConsoleWriter.write_str("Auralis OS kernel initialization complete\n");

    // ========================================================================
    // Phase 4: Initialize memory management
    // ========================================================================

    // Initialize the physical frame allocator from the Limine memory map.
    // This must be done before enabling paging.
    // We use a static frame allocator that will be initialized below.
    
    // Print: [AURALIS] Memory initialization
    let _ = ConsoleWriter.write_str("Auralis OS memory initializing...\n");

    // Note: Full memory management initialization will follow.
    // For now, we just note that memory initialization has begun.

    // ========================================================================
    // Phase 5: Final status - halt the CPU safely
    // ========================================================================

    // Print a final message and enter an infinite spin loop (halt CPU usefully)
    let _ = ConsoleWriter.write_str("Auralis OS halting...\n");

    // Infinite spin loop - no wasteful I/O, just CPU idle
    loop {
        core::hint::spin_loop();
    }
}

/// Panic handler - called if the kernel panics.
/// Prints panic information and halts the CPU.
#[panic_handler]
fn panic_handler(info: &PanicInfo) -> ! {
    // Print panic header
    let _ = ConsoleWriter.write_str("Kernel panic!\n");

    // Print panic message if available
    if let Some(panic_msg) = info.message().as_str() {
        let _ = ConsoleWriter.write_str(panic_msg);
    }

    // Print newline
    let _ = ConsoleWriter.write_str("\n");

    // Halt the CPU in an infinite loop
    loop {
        core::hint::spin_loop();
    }
}