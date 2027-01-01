//! Isolated early x86_64 port I/O for COM1 serial diagnostics and QEMU's
//! `isa-debug-exit` termination device.
//!
//! This is the only module in the kernel that performs port I/O. It uses no
//! allocation, no heap, and no interrupts. All polling loops are bounded so a
//! missing or wedged UART cannot hang early boot diagnostics.

use core::arch::asm;

const COM1_BASE: u16 = 0x3F8;
const UART_THR: u16 = COM1_BASE;
const UART_IER: u16 = COM1_BASE + 1;
const UART_FCR: u16 = COM1_BASE + 2;
const UART_LCR: u16 = COM1_BASE + 3;
const UART_MCR: u16 = COM1_BASE + 4;
const UART_LSR: u16 = COM1_BASE + 5;
const LSR_THR_EMPTY: u8 = 0x20;

/// QEMU `isa-debug-exit` I/O port (device configured with iobase 0x501).
const DEBUG_EXIT_PORT: u16 = 0x501;
/// QEMU/bochs debug console port.
const DEBUGCON_PORT: u16 = 0xE9;

/// Maximum poll iterations per transmitted byte.
const TX_SPIN_LIMIT: u32 = 100_000;

/// `isa-debug-exit` value for a fully verified, successful boot.
/// QEMU turns value `n` into host exit status `(n << 1) | 1`.
pub const EXIT_SUCCESS: u8 = 0;
/// `isa-debug-exit` value for a non-capacity initialization or verification
/// failure.
pub const EXIT_FAILURE: u8 = 1;
/// `isa-debug-exit` value for explicit allocator capacity rejection.
pub const EXIT_CAPACITY_REJECTION: u8 = 2;
/// `isa-debug-exit` value for a kernel panic.
pub const EXIT_PANIC: u8 = 3;

#[inline]
unsafe fn outb(port: u16, value: u8) {
    // SAFETY: caller runs in ring 0 during early boot; the instruction has no
    // memory side effects and does not alter the stack.
    unsafe {
        asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nostack, preserves_flags),
        );
    }
}

#[inline]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: caller runs in ring 0 during early boot; reading an I/O port has
    // no memory side effects and does not alter the stack.
    unsafe {
        asm!(
            "in al, dx",
            in("dx") port,
            out("al") value,
            options(nostack, preserves_flags),
        );
    }
    value
}

/// Initialize COM1 for 115200 baud, 8N1, FIFO enabled, interrupts disabled.
pub fn init() {
    // SAFETY: `_start` runs single-threaded in ring 0 before interrupts are
    // enabled; these legacy COM1 register writes are side-effect free for
    // memory.
    unsafe {
        outb(UART_IER, 0x00);
        outb(UART_LCR, 0x80); // DLAB on
        outb(UART_THR, 0x01); // divisor 1 -> 115200 baud
        outb(UART_IER, 0x00);
        outb(UART_LCR, 0x03); // 8 bits, no parity, one stop bit, DLAB off
        outb(UART_FCR, 0xC7); // enable and clear FIFOs
        outb(UART_MCR, 0x0B); // DTR, RTS, OUT2
    }
}

fn write_com1_byte(byte: u8) {
    let mut ready = false;
    for _ in 0..TX_SPIN_LIMIT {
        // SAFETY: single-threaded early boot ring-0 port read.
        if unsafe { inb(UART_LSR) } & LSR_THR_EMPTY != 0 {
            ready = true;
            break;
        }
    }
    if ready {
        // SAFETY: single-threaded early boot ring-0 port write.
        unsafe {
            outb(UART_THR, byte);
        }
    }
}

/// Early diagnostic sink writing each byte to COM1 and QEMU's debug console.
pub struct SerialSink;

impl auralis_boot::DiagnosticSink for SerialSink {
    fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            write_com1_byte(byte);
            // SAFETY: single-threaded early boot ring-0 port write to the
            // optional debug console; ignores absence of the device.
            unsafe {
                outb(DEBUGCON_PORT, byte);
            }
        }
    }
}

/// Request termination through QEMU's `isa-debug-exit` device, then halt.
///
/// If the device is absent (for example on real hardware), the port write is
/// ignored and the CPU stays in a `cli; hlt` loop.
pub fn exit(code: u8) -> ! {
    // SAFETY: single-threaded early boot ring-0 port write. The device decodes
    // values written to 0x501; other hardware ignores the unused port.
    unsafe {
        outb(DEBUG_EXIT_PORT, code);
    }
    halt_forever()
}

/// Disable interrupts and halt forever.
pub fn halt_forever() -> ! {
    loop {
        // SAFETY: ring-0 idle loop after boot handoff or fatal failure; with
        // interrupts disabled, `hlt` parks the virtual CPU until an NMI/SMI.
        unsafe {
            asm!("cli; hlt", options(nostack));
        }
        core::hint::spin_loop();
    }
}
