/* AUM OS UEFI loader
 *
 * Linked at a fixed, low 32-bit base; elf2pe turns the resulting ELF into a
 * PE32+ application with base relocations, so firmware may load it anywhere.
 * Position independence is required: see tools/elf2pe.
 */
ENTRY(efi_main)

SECTIONS
{
    . = 0x10001000; /* one page in: PE reserves RVA 0..0x1000 for headers */

    .text : ALIGN(16)
    {
        __loader_start = .;
        *(.text .text.*)
    }

    .rodata : ALIGN(4096)
    {
        *(.rodata .rodata.*)
        *(.eh_frame .eh_frame_hdr)
    }

    .data : ALIGN(4096)
    {
        *(.data .data.*)
        *(.got .got.*)
        *(.got.plt)
    }

    .bss : ALIGN(4096)
    {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
        __bss_end = .;
    }

    __loader_end = .;

    /DISCARD/ :
    {
        *(.comment)
        *(.note .note.*)
    }
}
