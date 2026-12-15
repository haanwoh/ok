# CURRENT_STATUS — AUM OS

_Verified: 2026-12-15, QEMU 11.0.2 + EDK2 OVMF (x86-64), headless harness._

## Bottom line

The boot chain works end to end: firmware → AUM loader → AUM kernel → user-visible
boot mark, with a clean `AUM-BOOT-OK` and no exceptions on the happy path. The
kernel also proves its exception path works by deliberately executing `int3` and
returning from the handler.

`scripts/test.sh` result: **6 passed, 0 failed**.

## Evidence (this run)

Serial log (`build/serial.log`, abbreviated):

```
AUM OS bootloader 0.1.0
[loader] firmware vendor: EDK II, revision 0x20000
[loader] memory map: 100 regions, 4896 bytes
[loader] framebuffer: 1280x800, stride 5120, BGR
[loader] loaded kernel from \EFI\BOOT\kernel.elf
[loader] kernel segments copied and BSS zeroed
[loader] kernel entry: 0xffffffff80102810
[loader] page tables: identity 0-8GiB + kernel window 0-16MiB
[loader] exiting boot services and entering the kernel
AUM OS kernel 0.1.0 — aum-kernel (x86_64, long mode)
[cpu] entered kernel with interrupts disabled; serial console up
[cpu] FPU/SSE state initialised (CR0.EM=0, CR0.MP=1, CR4.OSFXSR=1)
[cpu] GDT + TSS installed (flat ring-0 segments, TSS for IST/ring transitions)
[cpu] IDT installed for vectors 0-31; IST1 configured for exceptions
[cpu] vendor: AuthenticAMD
[cpu] features: apic=true x2apic=false tsc=true nx=false smep=false smap=false pcid=false fsgsbase=true
[cpu]   breakpoint self-test: vector 3 handled, rip=0xffffffff80100e75
[cpu] exception path verified end-to-end
[boot] ready: 965 MiB usable RAM in 100 regions, RSDP present, framebuffer active
[boot] milestone 1 complete: entering idle loop (no interrupts yet)
AUM-BOOT-OK
```

Framebuffer screenshot (`build/frame.png`, 1280×800): dark canvas, cyan aperture
ring with soft halo, amber accent dot, progress hairline — rendered with an
anti-aliased distance-field rasteriser inside the kernel.

## Subsystem maturity (honest)

| Subsystem | Level | Note |
|---|---|---|
| Build system | 7 | one command, warnings-clean, versioned manifest |
| UEFI loader | 6 | QEMU/EDK2 validated; Secure Boot and real Dell GOP untested |
| Boot ABI (`aum-bootinfo`) | 6 | versioned, magic-checked, validated both sides |
| Kernel arch layer (GDT/TSS/IDT) | 6 | IST stacks, 32 exception stubs, `int3` round-trip |
| Panic/exception reporting | 6 | register dump + halt; no stack unwinding |
| Framebuffer/graphics | 3 | boot mark only; no font, no compositor |
| Memory management | 1 | designed, not implemented |
| Timer/APIC/scheduler | 0 | not started |
| Drivers (PCI/NVMe/USB/input) | 0 | not started |
| Filesystem | 0 | ESP is read only by firmware and loader |
| Userspace/syscalls | 0 | not started |
| Networking | 0 | not started |
| Hardware (real Dell) | 0 | no physical access in this environment |

## Known deviations from "done"

* The boot image is a directory tree (`build/esp/`) used through QEMU's
  `-drive fat:rw:`; a real FAT image builder is not written yet.
* Booting relies on the firmware's removable-media fallback path
  (`\EFI\BOOT\BOOTX64.EFI`), which QEMU's `-drive fat:` provides. On the Dell
  this maps to the USB stick; no NVRAM boot entry is created (that requires
  explicit user approval — see `SECURITY_NOTES.md`).
* Interrupts are disabled outside the `int3` self-test; there is no timer yet.
