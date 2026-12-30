#![no_std]
#![no_main]

mod limine;

use auralis_memory::frame_allocator::{FrameAllocator, DEFAULT_BITMAP_WORDS};
use auralis_memory::limine::{
    compute_kernel_physical_range, initialize_allocator, BootMemoryMap, BootstrapError,
    BootstrapReport, LimineMemmapEntry,
};
use core::mem::MaybeUninit;

/// Kernel frame-allocator bitmap capacity (default production 1 GiB span).
const KERNEL_BITMAP_WORDS: usize = DEFAULT_BITMAP_WORDS;
/// Fixed capacity for the copied, validated Limine memory map.
const KERNEL_MAX_MEMMAP_ENTRIES: usize = limine::MAX_KERNEL_MEMMAP_ENTRIES;

extern "C" {
    static __kernel_start: u8;
    static __kernel_end: u8;
}

const EMPTY_ALLOCATOR: FrameAllocator<KERNEL_BITMAP_WORDS> = match FrameAllocator::new(0) {
    Ok(allocator) => allocator,
    Err(_) => panic!("zero-frame allocator initialization cannot fail"),
};

const EMPTY_MEMMAP_ENTRY: LimineMemmapEntry = LimineMemmapEntry {
    base: 0,
    length: 0,
    entry_type: 0,
};

/// Production frame allocator, statically stored to avoid placing the inline
/// dual bitmap on the early boot stack.
static mut KERNEL_ALLOCATOR: FrameAllocator<KERNEL_BITMAP_WORDS> = EMPTY_ALLOCATOR;

/// Raw bootloader entry copy staging buffer, kept off the early boot stack.
static mut RAW_MEMMAP_ENTRIES: [LimineMemmapEntry; KERNEL_MAX_MEMMAP_ENTRIES] =
    [EMPTY_MEMMAP_ENTRY; KERNEL_MAX_MEMMAP_ENTRIES];

/// Validated production memory map, preserved for diagnostics after successful
/// initialization.
static mut KERNEL_MEMMAP: MaybeUninit<BootMemoryMap<KERNEL_MAX_MEMMAP_ENTRIES>> =
    MaybeUninit::uninit();

/// Tracks whether `KERNEL_MEMMAP` has been initialized.
static mut KERNEL_MEMMAP_READY: bool = false;

/// Structured result of the early boot memory bootstrap.
#[derive(Debug, Clone, Copy)]
pub struct KernelBootState {
    /// Populated only when memory-map conversion and allocator init succeed.
    pub report: Option<BootstrapReport>,
    /// Populated when initialization fails; the allocator remains uncorrupted.
    pub error: Option<BootstrapError>,
}

impl KernelBootState {
    const fn uninitialized() -> Self {
        Self {
            report: None,
            error: None,
        }
    }
}

static mut KERNEL_BOOT_STATE: KernelBootState = KernelBootState::uninitialized();

fn kernel_image_virtual_range() -> (u64, u64) {
    // SAFETY: the linker script defines these symbols at the kernel image
    // boundaries; we only take their addresses and do not dereference them.
    let start = core::ptr::addr_of!(__kernel_start) as usize as u64;
    let end = core::ptr::addr_of!(__kernel_end) as usize as u64;
    (start, end)
}

/// Validate Limine boot information and initialize the production frame
/// allocator from the physical memory map.
///
/// The unsafe bootloader-pointer boundary is confined to `limine`; this
/// function and `auralis_memory::limine` perform the conversion, kernel-image
/// reservation, allocator initialization, accounting report, and error
/// propagation using production code.
pub fn initialize_kernel_memory() -> Result<BootstrapReport, BootstrapError> {
    // SAFETY: `_start` runs single-threaded before interrupts or any other
    // access to the staging buffer.
    let raw_entries = unsafe { &mut *core::ptr::addr_of_mut!(RAW_MEMMAP_ENTRIES) };

    // SAFETY: called once during `_start` after the Limine bootloader has
    // loaded the image and filled the request responses. The boundary checks
    // the base revision, response pointers, entry array, and every entry
    // pointer before dereferencing them, and rejects maps larger than
    // `raw_entries` without truncation.
    let (entry_count, executable_address) = unsafe { limine::read_boot_information(raw_entries) }?;

    let memory_map =
        BootMemoryMap::<KERNEL_MAX_MEMMAP_ENTRIES>::from_raw_entries(&raw_entries[..entry_count])?;
    let (kernel_start_vaddr, kernel_end_vaddr) = kernel_image_virtual_range();
    let (kernel_start, kernel_end) =
        compute_kernel_physical_range(kernel_start_vaddr, kernel_end_vaddr, &executable_address)?;

    // SAFETY: `_start` runs single-threaded before interrupts or any other
    // access to the static allocator; this is the unique mutable borrow used
    // for initialization.
    let allocator = unsafe { &mut *core::ptr::addr_of_mut!(KERNEL_ALLOCATOR) };
    let report = initialize_allocator(allocator, &memory_map, kernel_start, kernel_end)?;

    // Preserve the validated raw and converted maps only after successful
    // initialization; failed initialization leaves diagnostics unset.
    // SAFETY: single-threaded early boot and this is the only write to the
    // static map storage before any reader can observe `KERNEL_MEMMAP_READY`.
    let map_slot = unsafe { &mut *core::ptr::addr_of_mut!(KERNEL_MEMMAP) };
    let _ = map_slot.write(memory_map);
    unsafe {
        *core::ptr::addr_of_mut!(KERNEL_MEMMAP_READY) = true;
    }

    Ok(report)
}

/// Return the validated boot memory map preserved for diagnostics after a
/// successful initialization.
pub fn kernel_memory_map() -> Option<&'static BootMemoryMap<KERNEL_MAX_MEMMAP_ENTRIES>> {
    // SAFETY: single-threaded early boot; `KERNEL_MEMMAP_READY` is set only
    // after `KERNEL_MEMMAP` has been initialized and never reset.
    let ready = unsafe { core::ptr::read(core::ptr::addr_of!(KERNEL_MEMMAP_READY)) };
    if !ready {
        return None;
    }
    // SAFETY: `KERNEL_MEMMAP_READY` is true, so `KERNEL_MEMMAP` was initialized
    // by `initialize_kernel_memory` and remains valid for the kernel lifetime.
    Some(unsafe { (*core::ptr::addr_of!(KERNEL_MEMMAP)).assume_init_ref() })
}

/// Return the recorded successful bootstrap report, if initialization
/// succeeded.
pub fn kernel_boot_report() -> Option<BootstrapReport> {
    // SAFETY: `BootstrapReport` is `Copy`; reading a single initialized or
    // default `None` value from the kernel state is valid during early boot.
    unsafe { core::ptr::read(core::ptr::addr_of!(KERNEL_BOOT_STATE.report)) }
}

/// Return the recorded bootstrap initialization error, if initialization
/// failed.
pub fn kernel_boot_error() -> Option<BootstrapError> {
    // SAFETY: `BootstrapError` is `Copy`; reading a single initialized or
    // default `None` value from the kernel state is valid during early boot.
    unsafe { core::ptr::read(core::ptr::addr_of!(KERNEL_BOOT_STATE.error)) }
}

/// Kernel entry point called by the Limine bootloader.
#[no_mangle]
pub extern "C" fn _start() -> ! {
    let result = initialize_kernel_memory();

    // SAFETY: single-threaded early boot; this is the only writer to the
    // static boot state before halting.
    unsafe {
        let state = &mut *core::ptr::addr_of_mut!(KERNEL_BOOT_STATE);
        match result {
            Ok(report) => {
                state.report = Some(report);
                state.error = None;
            }
            Err(error) => {
                state.report = None;
                state.error = Some(error);
            }
        }
    }

    loop {
        core::hint::spin_loop();
    }
}

/// Panic handler - since `panic = "abort"` is set, this is never called for
/// unwinding but must exist to satisfy the runtime.
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
