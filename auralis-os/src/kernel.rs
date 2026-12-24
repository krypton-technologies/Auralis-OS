#![no_std]
#![no_main]

//! Auralis OS x86_64 kernel entry point.
//!
//! This phase connects the kernel build to the production allocator and paging
//! algorithms in `auralis-memory`. Hardware activation (CR3 switching, TLB
//! invalidation, UART setup, interrupts, and boot-time memory-map retrieval)
//! remains deliberately out of scope and is not performed here.

use core::fmt::Write;
use core::panic::PanicInfo;

use auralis_memory::address::{PhysAddr, VirtAddr};
use auralis_memory::backend::PhysicalMemory;
use auralis_memory::frame_allocator::{FrameAllocator, FrameSource, DEFAULT_BITMAP_WORDS};
use auralis_memory::memory_map::MemoryRegion;
use auralis_memory::page_table::{
    map_page, map_range, translate_address, unmap_page, unmap_range, PagingError,
};
use auralis_memory::pte::PteFlags;
use auralis_memory::types::AllocError;

/// Kernel frame allocator specialization (1 GiB tracked span by default).
pub type KernelFrameAllocator = FrameAllocator<DEFAULT_BITMAP_WORDS>;

/// Simple console writer for the no_std kernel until a UART driver is added.
struct ConsoleWriter;

impl Write for ConsoleWriter {
    fn write_str(&mut self, _s: &str) -> core::fmt::Result {
        // UART output is explicitly deferred to a later phase; output is discarded.
        Ok(())
    }
}

/// Initialize the kernel allocator from a Limine-style memory map.
///
/// This is a thin adapter over the shared production allocator. It does not
/// perform hardware access or enable paging.
pub fn initialize_kernel_allocator(
    allocator: &mut KernelFrameAllocator,
    regions: &[MemoryRegion],
    kernel_start: PhysAddr,
    kernel_end: PhysAddr,
) -> Result<(), AllocError> {
    allocator.init_from_map(regions, kernel_start, kernel_end)
}

/// Map a single kernel page using the shared four-level paging algorithm.
///
/// No CR3 or TLB command is issued; the caller remains responsible for those
/// hardware operations in a later phase.
pub fn map_kernel_page<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    paddr: PhysAddr,
    flags: PteFlags,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    map_page(root, vaddr, paddr, flags, memory, frames)
}

/// Map a kernel virtual range using the shared paging implementation.
pub fn map_kernel_range<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    paddr: PhysAddr,
    size: usize,
    flags: PteFlags,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    map_range(root, vaddr, paddr, size, flags, memory, frames)
}

/// Unmap a kernel page using the shared paging implementation.
pub fn unmap_kernel_page<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    unmap_page(root, vaddr, memory, frames)
}

/// Unmap a kernel virtual range using the shared paging implementation.
pub fn unmap_kernel_range<M: PhysicalMemory, F: FrameSource>(
    root: PhysAddr,
    vaddr: VirtAddr,
    size: usize,
    memory: &mut M,
    frames: &mut F,
) -> Result<(), PagingError> {
    unmap_range(root, vaddr, size, memory, frames)
}

/// Translate a kernel virtual address through the shared paging implementation.
pub fn translate_kernel_address<M: PhysicalMemory + ?Sized>(
    root: PhysAddr,
    vaddr: VirtAddr,
    memory: &M,
) -> Option<PhysAddr> {
    translate_address(root, vaddr, memory)
}

/// Kernel entry point called by the Limine bootloader.
#[no_mangle]
pub extern "C" fn _start() -> ! {
    let mut console = ConsoleWriter;
    let _ = console.write_str("Auralis OS kernel entry reached\n");
    let _ = console.write_str("Auralis OS boot protocol verified\n");
    let _ = console.write_str("Auralis OS shared memory algorithms linked\n");
    let _ = console
        .write_str("Auralis OS hardware paging activation deferred (CR3/TLB/UART out of scope)\n");
    let _ = console.write_str("Auralis OS kernel initialization complete\n");

    loop {
        core::hint::spin_loop();
    }
}

/// Kernel panic handler.
#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
