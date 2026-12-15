# AUM OS — architecture overview

```
┌──────────────────────────────────────────────────────────────────────────┐
│ Applications (Rust, capability-scoped)                      P13 — none yet│
├──────────────────────────────────────────────────────────────────────────┤
│ Desktop shell · window manager · widgets                    P12 — planned │
├──────────────────────────────────────────────────────────────────────────┤
│ Rendering engine: paths, text, damage tracking, compositor   P12 — planned │
├──────────────────────────────────────────────────────────────────────────┤
│ SDK: aum-ui, aum-app runtime, syscall wrappers               P13 — planned │
├──────────────────────────────────────────────────────────────────────────┤
│ Kernel                                                                    │
│   arch/  gdt tss idt cpu port serial stack                     ✅ working  │
│   mm/    pmm, vmm, slab/heap                                  P5 — next   │
│   irq/   PIC, APIC, timer, interrupt routing                  P6          │
│   sched/ threads, context switch, idle                        P7          │
│   drivers/ pci, nvme, usb-hid, i2c-hid                        P8/P9       │
│   fs/    AUMFS (copy-on-write, checksummed)                   P10         │
│   sys/   syscall table + capability checks                    P11         │
│   net/   Intel Wi-Fi/Ethernet                                  P14         │
├──────────────────────────────────────────────────────────────────────────┤
│ aum-bootinfo — the frozen handoff contract (version 1)                     │
├──────────────────────────────────────────────────────────────────────────┤
│ UEFI loader (BOOTX64.EFI)                                    ✅ working   │
├──────────────────────────────────────────────────────────────────────────┤
│ Dell UEFI firmware (unmodified, Secure Boot off for now)                   │
└──────────────────────────────────────────────────────────────────────────┘
```

## Principles

1. **One language, few `unsafe` islands.** Every `unsafe` block exists for a
   documented hardware reason (MMIO, register access, the firmware ABI, the
   interrupt stubs) and is reviewed as part of its module.
2. **The loader is a bootloader, not an OS.** It reads firmware interfaces,
   stages the kernel, builds minimal page tables and disappears.
3. **The kernel owns the machine after handoff.** Firmware services are never
   re-entered; every table the loader passes is copied into kernel memory.
4. **Boot-time graphics are honest.** The GOP framebuffer is used as-is; there is
   no pretending the MX150 exists.
5. **Everything is verified.** A milestone is done only when a scripted boot
   asserts it, and the evidence lands in `TEST_RESULTS.md`.

## Module ownership and unsafe policy

| Module | `unsafe` allowed for |
|---|---|
| `kernel/src/arch/*` | register/segment/port access, naked stubs, CPUID |
| `kernel/src/fb.rs` | writing the framebuffer slice given by `BootInfo` |
| `kernel/src/boot.rs` | validating and copying `BootInfo` from raw memory |
| `boot/uefi-loader/*` | firmware calls, raw pointers into the staged image |
| `libraries/support/*` | `rep movsb/stosb` primitives |
| everywhere else | none — safe Rust only |

## Memory layout (current)

| Range | Use |
|---|---|
| `0x0000_0000_0010_0000` | kernel physical load address |
| `0xffff_ffff_8010_0000` | kernel virtual base (link address) |
| `0xffff_ffff_8013_1000` | TSS |
| `0xffff_ffff_8013_3040` | IST1 stack (32 KiB) |
| `0xffff_ffff_8013_c040` | boot stack (128 KiB) |
| `0xffff_8000_0000_0000` | `HHDM_BASE`, reserved for the full physical map (P5b) |

## Boot flow

See `docs/architecture/boot-flow.md` for the step-by-step handoff and the list of
invariants each stage guarantees.
