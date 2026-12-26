#![no_std]
#![no_main]

/// Panic handler - since panic = "abort" is set, this is never called for
/// panics but must exist to satisfy the runtime.
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}
