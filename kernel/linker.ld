/* AUM OS kernel linker script
 *
 * The kernel is linked in the top 2 GiB of the canonical address space
 * (0xFFFFFFFF80000000). The UEFI loader copies the image to its physical
 * load address and installs a mapping for the virtual range.
 *
 * Everything is page aligned so the loader can map whole pages.
 */
ENTRY(kernel_entry)

KERNEL_VIRT_BASE = 0xFFFFFFFF80000000;
KERNEL_PHYS_BASE = 0x100000;

SECTIONS
{
    . = KERNEL_VIRT_BASE + KERNEL_PHYS_BASE;

    __kernel_start = .;

    .text ALIGN(4K) : AT(ADDR(.text) - KERNEL_VIRT_BASE)
    {
        __text_start = .;
        *(.text.entry)
        *(.text .text.*)
        __text_end = .;
    }

    .rodata ALIGN(4K) : AT(ADDR(.rodata) - KERNEL_VIRT_BASE)
    {
        __rodata_start = .;
        *(.rodata .rodata.*)
        *(.eh_frame .eh_frame_hdr)
        __rodata_end = .;
    }

    .data ALIGN(4K) : AT(ADDR(.data) - KERNEL_VIRT_BASE)
    {
        __data_start = .;
        *(.data .data.*)
        *(.got .got.*)
        *(.got.plt)
        __data_end = .;
    }

    /* BSS is not part of the file image: the loader zeroes it. */
    .bss ALIGN(4K) : AT(ADDR(.bss) - KERNEL_VIRT_BASE)
    {
        __bss_start = .;
        *(COMMON)
        *(.bss .bss.*)
        . = ALIGN(16);
        __bss_end = .;
    }

    __kernel_end = .;
    __kernel_size = __kernel_end - __kernel_start;

    /DISCARD/ :
    {
        *(.comment)
        *(.note .note.*)
    }
}
