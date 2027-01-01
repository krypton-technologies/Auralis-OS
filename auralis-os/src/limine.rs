//! Isolated Limine v12.12.0 boot-protocol boundary for the kernel.
//!
//! All raw bootloader-pointer dereferences live in this module. Every pointer,
//! count, and entry is validated with the safe helpers in
//! `auralis_memory::limine` before it is dereferenced. The request structures
//! and markers are placed in the dedicated linker sections required by the
//! Limine base revision 6 protocol.

use auralis_memory::limine::{
    validate_base_revision_tag, validate_entry_array, validate_entry_pointer,
    validate_response_pointer, BootstrapError, LimineExecutableAddressRequest,
    LimineExecutableAddressResponse, LimineMemmapEntry, LimineMemmapRequest, LimineMemmapResponse,
    LimineStackSizeRequest, DEFAULT_MAX_MEMMAP_ENTRIES, LIMINE_EXECUTABLE_ADDRESS_REQUEST_ID,
    LIMINE_MEMMAP_REQUEST_ID, LIMINE_STACK_SIZE_REQUEST_ID,
};
use auralis_memory::{
    LIMINE_BASE_REVISION, LIMINE_REQUESTS_END_MARKER, LIMINE_REQUESTS_START_MARKER,
};

/// Fixed capacity of the kernel early memory-map copy.
pub const MAX_KERNEL_MEMMAP_ENTRIES: usize = DEFAULT_MAX_MEMMAP_ENTRIES;

/// Limine base revision tag. The bootloader overwrites its second/third
/// words according to the protocol; it is kept mutable for that reason.
#[used]
#[link_section = ".limine_base_revision"]
static mut BASE_REVISION_TAG: [u64; 3] = LIMINE_BASE_REVISION;

/// Limine request-delimiter start marker (8-byte aligned).
#[used]
#[link_section = ".limine_requests_start"]
static LIMINE_REQUESTS_START: [u64; 4] = LIMINE_REQUESTS_START_MARKER;

/// Limine memory map request (`revision = 0`).
#[used]
#[link_section = ".limine_requests"]
static mut MEMMAP_REQUEST: LimineMemmapRequest = LimineMemmapRequest {
    id: LIMINE_MEMMAP_REQUEST_ID,
    revision: 0,
    response: core::ptr::null_mut(),
};

/// Limine executable address request (`revision = 0`).
#[used]
#[link_section = ".limine_requests"]
static mut EXECUTABLE_ADDRESS_REQUEST: LimineExecutableAddressRequest =
    LimineExecutableAddressRequest {
        id: LIMINE_EXECUTABLE_ADDRESS_REQUEST_ID,
        revision: 0,
        response: core::ptr::null_mut(),
    };

/// Requested early-boot stack size: 256 KiB.
///
/// Limine's default stack is 64 KiB. The debug kernel's stack frame for the
/// fixed-capacity memory-map conversion exceeds that default, so the kernel
/// requests a larger stack from the bootloader rather than allowing an early
/// stack overflow into bootloader-owned memory.
pub const EARLY_KERNEL_STACK_SIZE: u64 = 256 * 1024;

/// Limine stack size request (`revision = 0`).
#[used]
#[link_section = ".limine_requests"]
static mut STACK_SIZE_REQUEST: LimineStackSizeRequest = LimineStackSizeRequest {
    id: LIMINE_STACK_SIZE_REQUEST_ID,
    revision: 0,
    response: core::ptr::null_mut(),
    stack_size: EARLY_KERNEL_STACK_SIZE,
};

/// Limine request-delimiter end marker (8-byte aligned).
#[used]
#[link_section = ".limine_requests_end"]
static LIMINE_REQUESTS_END: [u64; 2] = LIMINE_REQUESTS_END_MARKER;

/// Read and validate the minimal Limine boot information needed for early
/// physical memory initialization.
///
/// Copies at most `out_entries.len()` raw map entries into `out_entries` and
/// returns `(entry_count, executable_address_response)`. No entry is
/// dereferenced before its count, array pointer, and individual pointer have
/// been validated. Entry ordering or non-overlap is intentionally not assumed
/// here; the safe production converter validates those properties.
///
/// # Safety
///
/// Must be called only after the Limine bootloader has handed control to the
/// kernel in its loaded image, and `out_entries` must be valid writable
/// memory for the duration of the call.
pub unsafe fn read_boot_information(
    out_entries: &mut [LimineMemmapEntry],
) -> Result<(usize, LimineExecutableAddressResponse), BootstrapError> {
    let base_revision_tag = unsafe { core::ptr::read(core::ptr::addr_of!(BASE_REVISION_TAG)) };
    validate_base_revision_tag(base_revision_tag)?;

    let memmap_response_addr = {
        let response = unsafe { core::ptr::read(core::ptr::addr_of!(MEMMAP_REQUEST.response)) };
        response as usize as u64
    };
    validate_response_pointer(
        memmap_response_addr,
        core::mem::size_of::<LimineMemmapResponse>(),
    )?;

    // SAFETY: the response pointer was validated non-null, canonical, 8-byte
    // aligned, and non-overflowing immediately above; the bootloader owns the
    // mapped response memory for the kernel's lifetime.
    let response =
        unsafe { core::ptr::read(memmap_response_addr as usize as *const LimineMemmapResponse) };

    let entries_addr = response.entries as usize as u64;
    let entry_count = validate_entry_array(entries_addr, response.entry_count, out_entries.len())?;

    for (index, slot) in out_entries.iter_mut().take(entry_count).enumerate() {
        // SAFETY: validate_entry_array checked the non-null/aligned entries
        // array and that entry_count * pointer-size fits in its range; index
        // is bounded by entry_count.
        let entry_addr = unsafe {
            let entry_ptr = (entries_addr as usize as *const *mut LimineMemmapEntry).add(index);
            core::ptr::read(entry_ptr) as usize as u64
        };
        validate_entry_pointer(entry_addr)?;
        // SAFETY: validate_entry_pointer checked non-null, canonical, 8-byte
        // aligned, and non-overflowing entry structure bounds before this read.
        *slot = unsafe { core::ptr::read(entry_addr as usize as *const LimineMemmapEntry) };
    }

    let executable_response_addr = {
        let response =
            unsafe { core::ptr::read(core::ptr::addr_of!(EXECUTABLE_ADDRESS_REQUEST.response)) };
        response as usize as u64
    };
    validate_response_pointer(
        executable_response_addr,
        core::mem::size_of::<LimineExecutableAddressResponse>(),
    )?;
    // SAFETY: the executable-address response pointer was validated above with
    // the same checks used for the memory map response.
    let executable_address = unsafe {
        core::ptr::read(executable_response_addr as usize as *const LimineExecutableAddressResponse)
    };

    Ok((entry_count, executable_address))
}
