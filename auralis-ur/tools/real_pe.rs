// Source used to build the real PE32+ fixtures in tests/fixtures.
// Compiled with:
//   rustc --target x86_64-pc-windows-gnu --emit=obj -C panic=abort -O \
//         -o pe64_real.obj real_pe.rs
// then linked with rust-lld:
//   rust-lld -flavor link /entry:mainCRTStartup /subsystem:console \
//            /nodefaultlib /out:pe32plus_x86_64_real.exe pe64_real.obj
//   rust-lld -flavor link /dll /noentry /nodefaultlib \
//            /out:pe32plus_x86_64_real.dll pe64_real.obj
#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[no_mangle]
pub extern "system" fn mainCRTStartup() -> ! {
    loop {}
}
