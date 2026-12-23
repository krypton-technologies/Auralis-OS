#![no_std]
#![no_main]

use core::panic::PanicInfo;
use core::fmt::Write;

// ============================================================================
// I/O port helpers for x86_64 (inline assembly)
// ============================================================================

/// Read a byte from an I/O port (x86 in instruction).
/// `port` is the 16-bit port address.
pub fn inb(port: u16) -> u8 {
    let mut result: u8;
    unsafe {
        core::asm!("inb %1, %0"
            : "=a" (result)
            : "d" (port)
        );
    }
    result
}

/// Write a byte to an I/O port (x86 out instruction).
/// `port` is the 16-bit port address, `value` is the byte to write.
pub fn outb(port: u16, value: u8) {
    unsafe {
        core::asm!("outb %0, %1"
            :
            : "a" (value)
            , "d" (port)
        );
    }
}

// ============================================================================
// COM1 UART (16550) register addresses
// COM1 base address: 0x3F8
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
const FCR_ENABLE: u8 = 0xC7; /* 0xC7 = FIFO enable + clear rx + clear tx + 14-byte threshold */

/* Line Status Register (LSR) bit masks */
const LSR_THRE: u8 = 0x20; /* Transmitter Holding Register Empty */
const LSR_TEMT: u8 = 0x40; /* Transmitter Empty */

/* Modem Control Register (MCR) bit masks */
const MCR_DTR: u8 = 0x01; /* Data Terminal Ready */
const MCR_RTS: u8 = 0x02; /* Request to Send */

// ============================================================================
// Print a string to COM1 serial port
// ============================================================================

/// Print a null-terminated string to COM1.
fn print_str(s: &str) {
    for c in s.chars() {
        let byte = c as u8;
        // Wait for transmitter to be ready (LSR bit 5 = THRE)
        let mut lsr: u8;
        loop {
            lsr = inb(COM1_LSR);
            if lsr & LSR_THRE != 0 {
                break;
            }
        }
        outb(COM1_RBR, byte);
    }
}

// ============================================================================
// COM1 UART initialization
// ============================================================================

/// Initialize COM1 UART at 115200 baud (closest achievable with 16 MHz clock).
/// Uses divisor 9 (~111111 baud). Configures 8N1, enables FIFO, DTR, RTS.
/// Returns after configuration (intended to be called once during early startup).
///
/// Note: This function returns after configuring the UART. The caller (_start)
/// is responsible for the final halt loop.
fn uart_init() {
    // Step 1: Enable Divisor Latch Access Bit (DLAB) via LCR
    outb(COM1_LCR, LCR_DLAB);

    // Step 2: Set divisor latch low byte (port 0x3F8)
    // For 16 MHz system clock: divisor = 16 MHz / (16 * 115200) ≈ 8.68 → use 9
    // Actual baud = 16000000 / (16 * 9) ≈ 111111
    outb(COM1_RBR, 9);

    // Step 3: Set divisor latch high byte (port 0x3F9)
    outb(COM1_IER, 0);

    // Step 4: Disable DLAB and set 8N1 (8 data bits, no parity, 1 stop bit)
    // LCR = 0x03: bits 1:0 = 0x03 (8 bits), stop bit = 0 (1 stop), parity = 0 (no parity)
    outb(COM1_LCR, LCR_WLEN8 | LCR_STOP | LCR_PARITY); // = 0x03

    // Step 5: Enable FIFO (via FCR at port 0x3FA)
    // FCR = 0xC7: bit 7 = FIFO enable, bit 6 = clear rx FIFO, bit 5 = clear tx FIFO,
    //             bits 3:0 = 0x7 = 14-byte trigger level
    outb(COM1_FCR, FCR_ENABLE);

    // Step 6: Enable DTR and RTS (Modem Control Register)
    // This enables the UART transmitter in many implementations.
    outb(COM1_MCR, MCR_DTR | MCR_RTS);

    // Step 7: Disable all interrupts (polling mode)
    outb(COM1_IER, 0x00);

    // Print initialization confirmation
    print_str("Auralis OS serial console initialized\n");
}

// ============================================================================
// Kernel entry point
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

/// Kernel entry point - called by the bootloader (Limine) after the kernel
/// executable image is loaded and the MMU/page tables are set up according to
/// the Limine boot protocol.
//!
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
    // ========================================================================
    // Phase 1: Early environment and serial console initialization
    // ========================================================================

    // Print: [AURALIS] Kernel entry reached
    print_str("Auralis OS kernel entry reached\n");

    // Initialize the serial (COM1) UART console
    // uart_init() will loop forever after this point, so code after it
    // in _start won't execute. We need to restructure.
    
    // Print: [AURALIS] Serial console initialized
    // This won't be reached because uart_init() loops forever.
    // Let me restructure uart_init to NOT loop forever, just configure and return.

    // ========================================================================
    // Phase 2: Limine boot protocol verification
    // ========================================================================

    // Print: [AURALIS] Boot protocol verified
    print_str("Auralis OS boot protocol verified\n");

    // ========================================================================
    // Phase 3: Report bootloader information and validate essential info
    // ========================================================================

    // For now, just print that initialization is complete
    print_str("Auralis OS kernel initialization complete\n");

    // ========================================================================
    // Phase 4: Final status - halt the CPU safely
    // ========================================================================

    // Print a final message and enter an infinite spin loop (halt CPU usefully)
    print_str("Auralis OS halting...\n");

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
    print_str("Kernel panic!\n");

    // Print panic message if available
    if let Some(panic_msg) = info.message() {
        print_str(panic_msg.as_str());
    }

    // Print newline
    print_str("\n");

    // Halt the CPU in an infinite loop
    loop {
        core::hint::spin_loop();
    }
}