/* Linker script for the Auralis OS kernel (x86_64 Limine base revision 6).
 *
 * The executable is linked in the higher half at 0xffffffff80000000.
 * Limine request structures live in dedicated writable sections between the
 * protocol start/end markers so the bootloader can discover and patch them.
 */

ENTRY(_start)

PHDRS
{
    requests PT_LOAD FLAGS(6); /* read + write: bootloader patches requests */
    text     PT_LOAD FLAGS(5); /* read + execute */
    rodata   PT_LOAD FLAGS(4); /* read-only */
    data     PT_LOAD FLAGS(6); /* read + write */
}

SECTIONS
{
    . = 0xffffffff80000000;
    __kernel_start = .;

    .limine_requests_start :
    {
        . = ALIGN(8);
        KEEP(*(.limine_requests_start))
        . = ALIGN(8);
    } :requests

    .limine_base_revision :
    {
        . = ALIGN(8);
        KEEP(*(.limine_base_revision))
        . = ALIGN(8);
    } :requests

    .limine_requests :
    {
        . = ALIGN(8);
        KEEP(*(.limine_requests))
        . = ALIGN(8);
    } :requests

    .limine_requests_end :
    {
        . = ALIGN(8);
        KEEP(*(.limine_requests_end))
        . = ALIGN(8);
    } :requests

    . = ALIGN(4096);

    .text :
    {
        *(.text .text.*)
    } :text

    . = ALIGN(4096);

    .rodata :
    {
        *(.rodata .rodata.*)
    } :rodata

    . = ALIGN(4096);

    .data :
    {
        *(.data .data.*)
        *(.data.rel.ro .data.rel.ro.*)
        *(.got .got.*)
    } :data

    .bss :
    {
        *(.bss .bss.*)
        *(COMMON)
    } :data

    . = ALIGN(4096);
    __kernel_end = .;
    _end = .;

    /DISCARD/ :
    {
        *(.eh_frame*)
        *(.comment)
        *(.note*)
        *(.dynamic)
        *(.dynsym)
        *(.dynstr)
        *(.gnu.hash)
        *(.hash)
    }
}
