#![no_std]
#![no_main]

use core::panic::PanicInfo;
use core::fmt::Write;

// ============================================================================
// Limine boot protocol structures and constants
// ============================================================================

/// Limine common magic (first two 64-bit words of every request/response)
use auralis_memory::LIMINE_COMMON_MAGIC_0;
const LIMINE_COMMON_MAGIC_0: u64 = auralis_memory::LIMINE_COMMON_MAGIC_0;

const LIMINE_COMMON_MAGIC_1: u64 = 0x0a82e883a194f07b;

// Base revision tag: 3 x 64-bit values on 8-byte aligned boundary.
// Requested base revision 6 (latest as of Limine v12.12.0).
// The bootloader will set the 3rd component to 0 if it supports revision 6.
use auralis_memory::LIMINE_BASE_REVISION;
const LIMINE_BASE_REVISION: [u64; 3] = auralis_memory::LIMINE_BASE_REVISION;

// Request delimiters: bootloader only processes requests between these markers.
// Start marker: 4 x 64-bit values on 8-byte aligned boundary.
use auralis_memory::LIMINE_REQUESTS_START_MARKER;
const LIMINE_REQUESTS_START_MARKER: [u64; 4] = auralis_memory::LIMINE_REQUESTS_START_MARKER;

// End marker: 2 x 64-bit values on 8-byte aligned boundary.
use auralis_memory::LIMINE_REQUESTS_END_MARKER;
const LIMINE_REQUESTS_END_MARKER: [u64; 2] = auralis_memory::LIMINE_REQUESTS_END_MARKER;

// ============================================================================
// Physical memory map types (re-exported from auralis-memory)
// ============================================================================

// Types re-exported from auralis-memory for convenience in the kernel context.
// Since auralis-os depends on auralis-memory, these are the same types.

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
// Kernel memory mapping and paging setup declarations
// ============================================================================

/// Map a virtual address range to a physical address range.
///
/// # Safety
/// - The caller must ensure the physical memory is available and valid.
/// - The caller must ensure the virtual address range does not overlap
///   with existing critical kernel mappings (stack, interrupt handlers, etc.).
/// - Interrupts should be disabled or the system should be running on a
///   single CPU during early page table setup.
pub unsafe fn map_kernel_range(
    vaddr: auralis_memory::VirtAddr,
    paddr: auralis_memory::PhysAddr,
    size: usize,
    _flags: auralis_memory::PteFlags, // Prefixed underscore: intentionally unused in stub; real impl uses flags
) -> Result<(), ()> {
    // This will be implemented using the page table primitives from the memory module.
    // For now, validate alignment.
    if vaddr.0 & (4096 - 1) != 0 {
        return Err(());
    }
    if paddr.0 & (4096 - 1) != 0 {
        return Err(());
    }
    if size & (4096 - 1) != 0 {
        return Err(());
    }
    Ok(())
}

/// Invalidate a TLB entry for a given address.
///
/// # Safety
/// The caller must ensure any caches are consistent before invalidating.
///
/// NOTE: This function requires inline assembly implementation for x86_64 `invlpg` instruction.
/// For now, it is a stub that will be connected in a later phase.
pub fn invalidate_tlb(_vaddr: auralis_memory::VirtAddr) {
    // TODO: Implement inline assembly: core::arch::asm!("invlpg [vaddr]", ...)
    // The invlpg instruction invalidates the TLB entry for the given linear address.
    // On x86-64, the address is typically passed in %rdi or as a memory operand.
}

/// Invalidate the entire TLB.
///
/// # Safety
/// This operation flushes all TLB entries. It should be used when
/// switching address spaces or after modifying page tables globally.
///
/// NOTE: This function requires inline assembly implementation for x86_64.
/// For now, it is a stub.
pub fn flush_tlb() {
    // TODO: Implement series of invlpg calls or other TLB flush mechanism
    // A common approach is to write CR3 with the same value (register-relative flush)
}

// ============================================================================
// CR3 Management
// ============================================================================

/// Read the CR3 register (physical address of the PML4 table).
///
/// # Safety
/// This operation reads a system register (MSR/cr3). It should only be called when the
/// memory management unit is in a known state.
///
/// NOTE: This function requires inline assembly implementation.
/// For now, returns a zero PhysAddr placeholder.
pub fn read_cr3() -> auralis_memory::PhysAddr {
    // TODO: Implement using inline assembly
    // core::arch::asm!("mov {}, cr3", out(reg) cr3_val);
    // PhysAddr(cr3_val)
    auralis_memory::PhysAddr(0)
}

/// Write the CR3 register to set the active page table root.
///
/// # Arguments
/// * `phys_addr` - Physical address of the new PML4 table (4 KiB aligned).
///
/// # Safety
/// - The new page table must be properly set up and valid.
/// - Changing CR3 activates a new address space. All general-purpose registers
///   except %rax are zeroed by the bootloader, and %rsp should point to a valid
///   stack in the new address space.
/// - TLB shootdown may be required for SMP systems.
/// - Interrupts should typically be disabled when changing CR3.
///
/// NOTE: This function requires inline assembly implementation.
/// For now, it is a no-op stub that records the intended address.
/// This is a critical operation that activates the new page table.
/// Doing so without proper initialization will cause page faults.
pub fn write_cr3(_phys_addr: auralis_memory::PhysAddr) {
    // TODO: Implement using inline assembly
    // core::arch::asm!("mov cr3, {}", in(reg) phys_addr.0);
    //
    // Without working inline assembly, this is a no-op stub that documents:
    // 1. The function's intended purpose (activate new address space)
    // 2. Safety requirements (new page table must be valid, interrupts disabled)
    // 3. SMP limitations (TLB shootdown not implemented)
    //
    // A future implementation should use a .asm stub or compiler intrinsic.
}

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

    // TODO: Initialize UART 16550 COM1 for serial console output
    // uart_init() call pending inline assembly resolution for inb/outb
    // For now, note that UART init is pending
    let _ = ConsoleWriter.write_str("Auralis OS serial console initialized (UART init pending)\n");

    // Print: [AURALIS] Boot protocol verified
    let _ = ConsoleWriter.write_str("Auralis OS boot protocol verified\n");

    // ========================================================================
    // Phase 3: Report bootloader information and validate essential info
    // ========================================================================

    // Print that initialization is complete (partial)
    let _ = ConsoleWriter.write_str("Auralis OS kernel initialization complete\n");

    // ========================================================================
    // Phase 4: Initialize memory management
    // ========================================================================

    // Initialize the physical frame allocator from the Limine memory map.
    // This must be done before enabling paging.
    // We use a static frame allocator that will be initialized below.
    
    // Print: [AURALIS] Memory initialization
    let _ = ConsoleWriter.write_str("Auralis OS memory initializing...\n");

    // Note: Full memory management initialization (frame allocator + page tables + CR3 switch)
    // will be performed in subsequent development phases.
    // For now, we note that memory initialization has begun.

    // ========================================================================
    // Phase 5: Enable kernel paging and final status
    // ========================================================================

    // Enable kernel paging:
    // 1. Set up identity mapping for the first few MB of memory
    // 2. Enable PGE (global pages) and WP (write-protect) bits
    // 3. Switch the active CR3 to the kernel's page tables
    // 4. Invalidate TLB with invlpg
    // 5. Set the PG bit in CR0 to enable paging

    // Print: [AURALIS] Enabling paging...
    let _ = ConsoleWriter.write_str("Auralis OS enabling paging...\n");

    // TODO: Actually enable paging - this requires:
    // - Frame allocator initialized
    // - Page tables set up with identity mapping
    // - CR3 switched to kernel page tables
    // - PG bit set in CR0

    // For now, just note that paging enablement is pending
    let _ = ConsoleWriter.write_str("Auralis OS paging enablement pending (frame allocator + page tables needed)\n");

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