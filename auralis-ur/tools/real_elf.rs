// Source used to build the real ELF64 fixtures in tests/fixtures.
// Compiled with:
//   rustc --target x86_64-unknown-none --emit=obj -C panic=abort -O \
//         -o elf64_x86_64_real.o real_elf.rs
// then linked with rust-lld:
//   rust-lld -flavor gnu -m elf_x86_64 -o elf64_x86_64_real_executable \
//            elf64_x86_64_real.o -e _start
//   rust-lld -flavor gnu -m elf_x86_64 -shared \
//            -o elf64_x86_64_real_shared.so elf64_x86_64_real.o
#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe { core::ptr::write_volatile(0x1000 as *mut u8, 0) };
    loop {}
}
