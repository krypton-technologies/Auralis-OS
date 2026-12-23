/* Linker script for Auralis OS kernel with Limine boot protocol.
   Target: x86_64 bare-metal no_std Rust kernel.
   Linker: rust-lld (LLVM lld).
   
   Key requirements from Limine v12.12.0 protocol:
   - Base revision tag: 3 64-bit values (magic, magic, revision) on 8-byte boundary
   - Request delimiters: start marker (4 x 64-bit) and end marker (2 x 64-bit) on 8-byte boundaries
   - Executable loaded at or above 0xffffffff80000000 virtual (HHDM)
   - Requests must be between the delimiters in the loaded image
   - Segment mappings: supervisor, read, write, execute (-rwx) via HHDM
*/

ENTRY(_start)

/* Align to 1MiB for base address */
. = 1M;

/* -------------------------------------------------------
   Limine boot protocol structures
   ------------------------------------------------------- */

/* Base revision tag: 3 64-bit values on 8-byte aligned boundary.
   Format: { LIMINE_COMMON_MAGIC_LOW, LIMINE_COMMON_MAGIC_HIGH, requested_revision }.
   The bootloader will set the 3rd component to 0 if it supports the requested revision,
   or leave it unchanged if it doesn't. We request revision 6 (latest). */
.limine_base_revision :
{
    KEEP(.limine_base_revision)
    . = ALIGN(8);
}

/* Request start marker: 4 64-bit values identifying the start of the
   Limine requests section. The bootloader will only process requests found
   between this marker and the end marker. */
.limine_requests_start :
{
    KEEP(.limine_requests_start)
    . = ALIGN(8);
}

/* Request end marker: 2 64-bit values identifying the end of the
   Limine requests section. The bootloader will stop scanning after this. */
.limine_requests_end :
{
    KEEP(.limine_requests_end)
    . = ALIGN(8);
}

/* -------------------------------------------------------
   Kernel code and data
   ------------------------------------------------------- */

/* .text section - executable kernel code and read-only data */
.text :
{
    /* Align to 8 bytes for request delimiters */
    . = ALIGN(8);

    /* Start of kernel code - this is the entry point _start */
    __kernel_start = .;
    *(.text)
    . = ALIGN(8);
    __kernel_end = .;
}

/* .rodata section - read-only data */
.rodata : {
    *(.rodata)
}

/* .data section - initialized data */
.data : {
    *(.data)
}

/* .bss section - uninitialized data, aligned to 4KiB */
.bss : {
    *(.bss)
    . = ALIGN(4096);
}

/* -------------------------------------------------------
   Limine request structures (placed between delimiters)
   These will be scanned by the bootloader between the start/end markers.
   ------------------------------------------------------- */

/* Bootloader info request - asks the bootloader for its identity and
   boot information (loaded modules, memory map, etc.). */
.limine_bootloader_info_request :
{
    /* Request structure goes here; bootloader scans between delimiters */
    KEEP(__limine_bootloader_info_request)
    . = ALIGN(8);
}

/* Executable cmdline request - optional: passes command line to the kernel */
.limine_executable_cmdline_request :
{
    KEEP(__limine_executable_cmdline_request)
    . = ALIGN(8);
}

/* Firmware type request - asks about firmware type (BIOS/UEFI) */
.limine_firmware_type_request :
{
    KEEP(__limine_firmware_type_request)
    . = ALIGN(8);
}

/* Entry point request - optional: provides the entry point address */
.limine_entry_point_request :
{
    KEEP(__limine_entry_point_request)
    . = ALIGN(8);
}

/* Memory map request - asks for E820 memory map from the bootloader */
.limine_memmap_request :
{
    KEEP(__limine_memmap_request)
    . = ALIGN(8);
}

/* HHDM request - asks for higher-half direct map offset */
.limine_hhdm_request :
{
    KEEP(__limine_hhdm_request)
    . = ALIGN(8);
}

/* End of kernel image */
_end = .;
PROVIDE(end = .);