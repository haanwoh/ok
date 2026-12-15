# Boot flow and handoff invariants

## Stages

### 0. Firmware

* Loads `\EFI\BOOT\BOOTX64.EFI` from the ESP (removable-media path).
* Enters the image with `RCX = EFI_HANDLE`, `RDX = EFI_SYSTEM_TABLE` and a stack
  aligned to the Win64 ABI (`extern "efiapi"` in Rust — this was a real bug when
  declared `extern "C"`; arguments were garbage and the loader hung silently).

### 1. Loader startup (`boot/uefi-loader/src/lib.rs`)

* Writes a COM1 trace byte (`early::mark`) before any firmware output, so a hang
  can be localised even if `ConOut` is broken.
* Initialises the console, reads firmware vendor, sets up the file system
  protocol against the boot volume, and locates the kernel at
  `\EFI\BOOT\kernel.elf` (fallback `\kernel.elf`).

### 2. Kernel staging (`elf.rs`)

* Parses the ELF64 header, validates `PT_LOAD` program headers (filesz ≤ memsz,
  addresses inside the higher-half window).
* Copies each segment to its **physical** address (`virt - KERNEL_VIRT_BASE`),
  zeroing `.bss` (memsz − filesz).

### 3. Page tables (`paging.rs`)

* 4-level tables built from static page-aligned buffers.
* Identity map of 0–8 GiB using 2 MiB pages (firmware, memory map, framebuffer,
  GDT/IDT and all physical access the kernel needs early).
* Kernel window: 0–16 MiB of physical memory at `PML4[511] → PDPT[510]`, matching
  the link address `0xffff_ffff_8010_0000`.
* CR3 is loaded after `ExitBootServices` (firmware must keep its own tables until
  then).

### 4. Handoff structure (`boot/bootinfo`)

```rust
BootInfo {
    magic: u64,          // 0x4F4F_4253_4F4D_5541  "AUMOSBO"
    version: u64,        // 1
    size: u64,           // size_of::<BootInfo>()
    framebuffer: FramebufferInfo,  // base, width, height, stride, bpp, format
    memory_map: MemoryMapInfo,     // pointer + count + entry size
    rsdp: u64,           // ACPI RSDP physical address (0 if absent)
    flags: u64,
}
```

Copied into a static loader buffer because `ExitBootServices` invalidates the
firmware's pool allocations.

### 5. ExitBootServices and jump (`enter.rs`)

* `ExitBootServices` is called with the image handle; on failure the map is
  re-read and the call retried (some firmware requires this).
* `CR3` is loaded, then control transfers to the kernel entry in `RCX` with the
  `BootInfo` pointer in `RDX` (Win64 argument registers), keeping the SysV
  convention the kernel is compiled with: the kernel reads `RDX`.

### 6. Kernel entry (`kernel/src/lib.rs`)

* Validates `BootInfo` (magic, version, size, map bounds).
* Sets up COM1, the FPU/SSE state, GDT/TSS (IST1), IDT (vectors 0–31), prints
  CPU vendor/features, runs the `int3` self-test, reports memory, paints the boot
  mark, and enters the idle loop.

## Invariants the kernel may rely on

1. All `PT_LOAD` segments are present at their physical addresses and `.bss` is
   zeroed.
2. `BootInfo` (and the memory-map array it points at) is in memory that is *not*
   reclaimable by later allocators — the loader marks it reserved.
3. Identity mapping covers the framebuffer and all memory-map entries below
   8 GiB. Anything above 8 GiB requires the kernel's own direct map (P5b).
4. Interrupts are disabled and no firmware services are available.
5. The stack is valid and 16-byte aligned at entry.

## Failure modes seen and their lessons

| Failure | Root cause | Lesson |
|---|---|---|
| Silent hang in firmware | `extern "C"` on `efi_main` | always `extern "efiapi"` |
| `#GP` at `efi_main+4` | PE section RVAs shifted 0x1000 | reserve a page for headers; audit with an independent tool |
| `#GP` after `lgdt` | GDT descriptors without limits | encode limit + flags exactly |
| Bogus exception vector, `#GP` after `iretq` | `isr_common` reloaded `rsp` to the IST top, overwriting the hardware frame | never reuse the stack the CPU just switched to |
