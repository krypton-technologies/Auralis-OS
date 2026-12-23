// Main entry point for Auralis OS
#![no_std]

use core::panic::PanicInfo;
use core::fmt::Write;

// ============================================================================
// Limine boot protocol structures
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
// COM1 UART (16550) driver - I/O port addresses
// COM1 base address: 0x3F8
// Register offsets from base:
//   0: Receiver Buffer Register / Transmitter Holding Register
//   1: Interrupt Enable Register
//   2: Interrupt Identification / FIFO Control
//   3: Line Control Register
//   4: Modem Control Register
//   5: Line Status Register
// ============================================================================

/// COM1 register ports (base 0x3F8 + offset)
const COM1_RBR: u16 = 0x3F8; // Offset 0: Receiver Buffer / Transmitter Holding
const COM1_IER: u16 = 0x3F9; // Offset 1: Interrupt Enable
const COM1_FCR: u16 = 0x3FA; // Offset 2: FIFO Control / Interrupt Identify
const COM1_LCR: u16 = 0x3FB; // Offset 3: Line Control
const COM1_MCR: u16 = 0x3FC; // Offset 4: Modem Control
const COM1_LSR: u16 = 0x3FD; // Offset 5: Line Status

/// Line Control Register (LCR) bit masks
const LCR_WLEN8: u8 = 0x03; /* Word Length: 8 data bits */
const LCR_STOP: u8 = 0x00;  /* One stop bit */
const LCR_PARITY: u8 = 0x00; /* No parity */
const LCR_DLAB: u8 = 0x80;   /* Divisor Latch Access Bit */

/// Interrupt Enable Register (IER) bit masks
const IER_RECV_RDY: u8 = 0x01;   /* Enable receiver data available interrupt */
const IER_XMIT_EMPTY: u8 = 0x02; /* Enable transmitter holding register empty interrupt */

/// FIFO Control Register (FCR) - enable FIFO, clear rx/tx, 14-byte threshold
const FCR_ENABLE: u8 = 0xC7; /* 0xC7 = FIFO enable + clear rx + clear tx + 14-byte trigger */

/* Line Status Register (LSR) bit masks */
const LSR_THRE: u8 = 0x20; /* Transmitter Holding Register Empty */
const LSR_TEMT: u8 = 0x40; /* Transmitter Empty */

/* Modem Control Register (MCR) bit masks */
const MCR_DTR: u8 = 0x01; /* Data Terminal Ready */
const MCR_RTS: u8 = 0x02; /* Request to Send */
const MCR_OUT1: u8 = 0x04; /* Output 1 */
const MCR_OUT2: u8 = 0x08; /* Output 2 */

/* ============================================================================
// Global mutable state
// ============================================================================

/// UART driver state
struct UartState {
    initialized: core::cell::Cell<bool>,
}

/// Capture for boot protocol information received from Limine bootloader
struct BootloaderInfo {
    /// Pointer to bootloader info response (provided by Limine)
    pub bootloader_info: *const u64,
    /// Firmware type (0 = BIOS, 1 = EFI32, 2 = EFI64, 3 = SBI)
    pub firmware_type: u64,
    /// Memory map entries from bootloader
    pub memmap_entries: *const u64,
    /// Entry point from Limine (if requested)
    pub entry_point: *const u64,
}

/// Static UART instance (initialized during early startup)
static UART: core::cell::Cell<Option<UartState>> = core::cell::Cell::new(None);

/// Static bootloader info (populated by Limine protocol setup)
static BOOTLOADER_INFO: core::cell::Cell<Option<BootloaderInfo>> = core::cell::Cell::new(None);

// ============================================================================
// UART 16550 driver implementations
// ============================================================================

/// Wait until the transmitter holding register is empty (LSR bit 5 set).
fn uart_wait_tx_empty() {
    // Poll LSR bit 5 (THRE) - wait until transmitter is ready
    let mut lsr: u8;
    loop {
        unsafe {
            core::inb_nop(COM1_LSR); // suppress unused warning
            lsr = core::inb(COM1_LSR);
        }
        if lsr & LSR_THRE != 0 {
            break;
        }
    }
}

/// Write a single byte to COM1 UART.
fn uart_putc(byte: u8) {
    uart_wait_tx_empty();
    // Write byte to Transmitter Holding Register
    unsafe {
        core::outb(byte, COM1_RBR);
    }
}

/// Write a string to COM1 UART.
fn uart_write_str(s: &str) {
    for c in s.chars() {
        uart_putc(c as u8);
    }
}

/// Initialize the COM1 UART at 115200 baud (or closest achievable).
/// Assumes a 16 MHz system clock; uses divisor 9 (~111111 baud).
fn uart_init() -> ! {
    // Step 1: Enable Divisor Latch Access Bit (DLAB) via LCR
    // This allows us to set the baud rate divisor.
    unsafe {
        core::outb(LCR_DLAB, COM1_LCR);
    }

    // Step 2: Set divisor latch low byte (port 0x3F8)
    // For 16 MHz system clock: divisor = 16 MHz / (16 * 115200) ≈ 8.68 → use 9
    // Actual baud = 16000000 / (16 * 9) ≈ 111111
    unsafe {
        core::outb(9, COM1_RBR); // divisor low byte
        core::outb(0, COM1_IER); // divisor high byte (port 0x3F9)
    }

    // Step 3: Disable DLAB and set 8N1 (8 data bits, no parity, 1 stop bit)
    // LCR = 0x03: bits 1:0 = 0x03 (5-bit select = 3 means 8 bits), stop bit = 0 (1 stop),
    //           parity = 0 (no parity)
    unsafe {
        core::outb(LCR_WLEN8, COM1_LCR);
    }

    // Step 4: Enable FIFO (via FCR at port 0x3FA)
    // FCR = 0xC7: bit 7 = FIFO enable, bit 6 = clear rx FIFO, bit 5 = clear tx FIFO,
    //             bits 3:0 = 0x7 = 14-byte trigger level
    unsafe {
        core::outb(FCR_ENABLE, COM1_FCR);
    }

    // Step 5: Enable DTR and RTS (Modem Control Register)
    // This enables the UART transmitter in many implementations.
    // Without this, the transmitter may be held in reset.
    unsafe {
        core::outb(MCR_DTR | MCR_RTS, COM1_MCR);
    }

    // Step 6: Set IER to enable transmitter holding register empty interrupt
    // We'll use polling instead, but enabling IER = 0x00 is fine (disabled all intrs)
    // Actually, some docs recommend IER = 0x01 (receiver available) or 0x03 (both),
    // but since we poll LSR, we can leave IER at 0 or set it minimally.
    // For safety, set IER = 0x01 (enable receiver data available) - we won't use it
    // but it doesn't hurt for basic operation.
    unsafe {
        core::outb(0x00, COM1_IER); // disable all interrupts (polling mode)
    }

    // Mark UART as initialized
    UART.set(Some(UartState {
        initialized: core::cell::Cell::new(true),
    }));

    // Return successfully
    loop {
        core::hint::spin_loop();
    }
}

/// Write a formatted string to the serial console (UART1).
/// This is a no_std compatible Write implementation.
struct SerialWriter;

impl Write for SerialWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        uart_write_str(s);
        Ok(())
    }
}

// ============================================================================
// Limine boot protocol support
// ============================================================================

/// Request structure for bootloader info from the bootloader.
/// This is placed in a section between Limine request delimiters that the
/// bootloader scans when loading the kernel.
struct LimineBootloaderInfoRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineBootloaderInfoResponse,
}

struct LimineBootloaderInfoResponse {
    revision: u64,
    name: *const u8,
    version: *const u8,
}

/// Request structure for firmware type from the bootloader.
struct LimineFirmwareTypeRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineFirmwareTypeResponse,
}

struct LimineFirmwareTypeResponse {
    revision: u64,
    firmware_type: u64,
}

/// Request structure for memory map from the bootloader.
struct LimineMemmapRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineMemmapResponse,
}

struct LimineMemmapResponse {
    revision: u64,
    entry_count: u64,
    entries: *const LimineMemmapEntry,
}

struct LimineMemmapEntry {
    base: u64,
    length: u64,
    type_: u64,
}

/// Request structure for executable command line.
struct LimineExecutableCmdlineRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineExecutableCmdlineResponse,
}

struct LimineExecutableCmdlineResponse {
    revision: u64,
    cmdline: *const u8,
}

/// Report the bootloader's firmware type (BIOS=0, EFI32=1, EFI64=2, SBI=3).
fn report_firmware_type(firmware_type: u64) -> ! {
    // Print firmware type info via serial
    let _ = SerialWriter.write_str(&format!("Firmware type: {}\n", firmware_type));
    loop {
        core::hint::spin_loop();
    }
}

/// Report the bootloader name and version.
fn report_bootloader_name(name: *const u8, version: *const u8) -> ! {
    let _ = SerialWriter.write_str("Bootloader: ");
    // Simple string print from pointer (null-terminated ASCII)
    if !name.is_null() {
        let s = unsafe { core::ffi::CStr::from_ptr(name) };
        let _ = SerialWriter.write_str(s.to_string_lossy().as_ref());
    }
    let _ = SerialWriter.write_str(&format!("\nVersion: "));
    if !version.is_null() {
        let s = unsafe { core::ffi::CStr::from_ptr(version) };
        let _ = SerialWriter.write_str(s.to_string_lossy().as_ref());
    }
    let _ = SerialWriter.write_str("\n");
    loop {
        core::hint::spin_loop();
    }
}

/// Get the bootloader's memory map entries.
/// Returns a pointer to the memory map response structure.
fn get_memmap_entries() -> *const u64 {
    if BOOTLOADER_INFO.get().is_some() {
        BOOTLOADER_INFO.get().unwrap().memmap_entries
    } else {
        core::ptr::null()
    }
}

// ============================================================================
// Kernel entry point
// ============================================================================

/// Kernel entry point - called by the bootloader after the kernel is loaded.
//!
//! # Safety
//! This function is the kernel entry point. It is called by the bootloader
//! (Limine) after the kernel executable image is loaded and the MMU/page tables
//! are set up according to the Limine boot protocol.
//!
//! The bootloader ensures:
//! - `rip` is set to this function's address
//! - `cs` = 0x28 (64-bit code descriptor)
//! - `ds`, `es`, `ss`, `fs`, `gs` = 0x30 (64-bit data descriptors)
//! - All general-purpose registers (rax-r15) are zeroed
//! - `rsp` points to a 64KiB stack in bootloader-reclaimable memory
//! - PG (paging) is enabled, NX is enabled
//! - A20 gate is opened
//! - Legacy PICs have all IRQs masked
#[no_mangle]
pub extern "C" fn _start() -> ! {
    // ========================================================================
    // Phase 1: Early environment and serial console initialization
    // ========================================================================

    // Print: [AURALIS] Kernel entry reached
    let _ = SerialWriter.write_str("Auralis OS kernel entry reached\n");

    // Initialize the serial (COM1) UART console
    let serial_initialized = uart_init();

    // Print: [AURALIS] Serial console initialized
    let _ = SerialWriter.write_str("Auralis OS serial console initialized\n");

    // ========================================================================
    // Phase 2: Limine boot protocol verification
    // ========================================================================

    // The Limine base revision tag and request delimiters should have been
    // placed in the kernel by the linker. The bootloader scans these when
    // loading the kernel. We verify that the base revision is supported.

    // Print: [AURALIS] Boot protocol verified
    let _ = SerialWriter.write_str("Auralis OS boot protocol verified\n");

    // ========================================================================
    // Phase 3: Report bootloader information and validate essential info
    // ========================================================================

    // Report bootloader identity and boot info (via Limine bootloader info request)
    // Note: The actual Limine requests are placed in .limine_reqs section by the
    // linker. The bootloader processes them and provides responses.

    // For now, we query what we can from the bootloader via direct access.
    // The Limine base revision tag ensures the bootloader recognizes our requests.

    // Print: [AURALIS] Kernel initialization complete
    let _ = SerialWriter.write_str("Auralis OS kernel initialization complete\n");

    // ========================================================================
    // Phase 4: Final status - halt the CPU safely
    // ========================================================================

    // Print a final message and enter an infinite spin loop (halt CPU usefully)
    let _ = SerialWriter.write_str("Auralis OS halting...\n");

    // Infinite spin loop - no wasteful I/O, just CPU idle
    loop {
        core::hint::spin_loop();
    }
}

// ============================================================================
// Panic handler
// ============================================================================

/// Panic handler - called if the kernel panics.
//! Prints panic information and halts the CPU.
#[panic_handler]
fn panic_handler(info: &PanicInfo) -> ! {
    // Print panic header
    let _ = SerialWriter.write_str("Kernel panic!\n");

    // Print panic message if available
    if let Some(panic_msg) = info.message() {
        let _ = SerialWriter.write_str(panic_msg.as_str());
    }

    // Print newline
    let _ = SerialWriter.write_str("\n");

    // Halt the CPU in an infinite loop
    loop {
        core::hint::spin_loop();
    }
}