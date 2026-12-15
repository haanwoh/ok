# CURRENT_STATUS — AUM OS

_Verified: 2026-12-15 (milestone 4), QEMU 11.0.2 + EDK2 OVMF (x86-64), headless harness._

## Bottom line

The boot chain works end to end: firmware → AUM loader → AUM kernel → user-visible
boot mark, with a clean `AUM-BOOT-OK` and no exceptions on the happy path. The
kernel also proves its exception path works by deliberately executing `int3` and
returning from the handler.

`scripts/test.sh` result: **7 passed, 0 failed**.

Milestone 4 adds cooperative kernel threads:

```
[sched] finished: 4 tasks (0 ready, 3 finished), 606 switches
[sched] self-test passed: 3 workers ran 600 work units across 12 timer ticks
```

Milestone 3 added the local APIC timer and ran the CPU with interrupts enabled:

```
[time] local APIC online: base 0xfee00000, version 0x50014, id 0, 62593800 ticks/s, 100 Hz
[time] observed 100 ticks in ~1 s (target 100)
[time] timer self-test: interrupts delivered and acknowledged
```

Milestone 2 added physical memory management and a kernel heap, both self-tested
during boot:

```
[mem] pmm: 1048576 frames tracked (4096 MiB), 247122 free (965 MiB) from 12 usable regions
[mem] pmm self-test passed: 1024 frames alloc/free, no aliasing
[mem] heap: 4096 KiB of identity-mapped frames at 0x1a7000 (1024 frames)
[mem] heap self-test passed: Box/Vec/String allocate and free cleanly
```

The frame allocator is driven by the firmware memory map only: every frame starts
reserved, exactly the `Usable` regions are released, and the kernel image,
`BootInfo` and framebuffer are re-reserved explicitly. `aum_mem` (allocator +
heap) is host-tested with 23 unit tests (`cargo test -p aum-mem --lib`).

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
| Physical frame allocator | 6 | firmware-map driven, self-tested in boot, 13 host unit tests |
| Kernel heap | 6 | first-fit + coalescing, `#[global_allocator]`, Box/Vec/String proven in boot |
| Virtual memory / paging | 1 | loader tables only; kernel does not own CR3 yet |
| Local APIC + timer | 6 | calibrated against the PIT, 100 Hz, self-tested |
| Interrupt delivery (`sti`) | 6 | shared stub/dispatcher path, EOI, RFLAGS save/restore |
| Scheduler (cooperative) | 5 | round-robin, per-task stacks, verified self-test; no preemption |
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
* Interrupts are enabled, but there is no scheduler: the idle loop is `hlt`
  waiting for ticks. Only the BSP's local APIC is initialised; the second vCPU is
  not started.
* The PIT is used only as a calibration reference; its interrupt is masked and it
  is not a time source.
