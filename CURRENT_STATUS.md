# CURRENT_STATUS — AUM OS

_Verified: 2026-12-16 (milestone 4 + audit), QEMU 11.0.2 + EDK2 OVMF (x86-64),
headless harness. Audit write-up: [`docs/AUDIT-REPORT.md`](docs/AUDIT-REPORT.md)._

## Bottom line

The boot chain works end to end: firmware → AUM loader → AUM kernel → user-visible
boot mark, with a clean `AUM-BOOT-OK` and no exceptions on the happy path. The
kernel also proves its exception path works by deliberately executing `int3` and
returning from the handler.

`scripts/test.sh` result: **9 passed, 0 failed** (33 host unit tests).

The 2026-12-16 audit found and fixed one critical latent bug — a `CPUID` wrapper
that silently destroyed `RBX`, which made boot success depend on compiler register
allocation — plus four cases where the boot ABI promised something the
implementation did not deliver (see below). Current honest self-score: **7.7/10**,
up from 6.6; the per-area table and the gap to 9.8 are in the audit report.

Audit highlights (all re-verified in this tree):

```
[boot] direct map verified: phys 0x10032018 readable through offset 0xffff800000000000
[boot] ACPI RSDP at 0x3f77e014: signature and checksum valid (rev 2, 36 bytes)
[loader] boot page tables built: CR3=0x10859000 (identity 8 GiB + direct map at 0xffff800000000000 + kernel 16 MiB)
```

* `CPUID` no longer clobbers `RBX` (A/B proof: hand-written asm → `observed
  2549861954686742 ticks` and `FAIL`; intrinsic → `100 ticks` and `PASS`).
* The loader now builds the direct map it advertises.
* The handoff is validated (bounded region count, alignment, wrap, overlapping
  usable regions, framebuffer span, ACPI checksum) instead of trusted.
* The logger cannot deadlock on the failure it is reporting.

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

Serial log (`build/serial.log`, abbreviated, boot of 2026-12-16):

```
AUM OS bootloader 0.1.0 (UEFI, x86-64)
[loader] loaded 1288736 from \EFI\BOOT\kernel.elf
[loader] boot page tables built: CR3=0x10859000 (identity 8 GiB + direct map at 0xffff800000000000 + kernel 16 MiB)
AUM OS kernel 0.1.0 — aum-kernel (x86_64, long mode)
[cpu] GDT + TSS installed (flat ring-0 segments, TSS for IST/ring transitions)
[cpu]   breakpoint self-test: vector 3 handled, rip=0xffffffff80100fb2
[cpu] exception path verified end-to-end
[boot] handoff accepted: ABI v1 (120 bytes)
[boot] direct map verified: phys 0x10032018 readable through offset 0xffff800000000000
[boot] ACPI RSDP at 0x3f77e014: signature and checksum valid (rev 2, 36 bytes)
[boot] memory map: 100 regions, 965 MiB usable, largest block 690 MiB
[mem] pmm: 1048576 frames tracked (4096 MiB), 247119 free (965 MiB) from 12 usable regions
[mem] pmm self-test passed: 1024 frames alloc/free, no aliasing
[mem] heap: 4096 KiB of identity-mapped frames at 0x1aa000 (1024 frames)
[mem] heap self-test passed: Box/Vec/String allocate and free cleanly
[gfx] boot mark painted at 1280x800
[time] local APIC online: base 0xfee00000, version 0x50014, id 0, 62567500 ticks/s, 100 Hz
[time] observed 100 ticks in ~1 s (target 100)
[time] timer self-test: interrupts delivered and acknowledged
[boot] ready: 965 MiB usable RAM in 100 regions, RSDP present, framebuffer active
[sched] finished: 4 tasks (0 ready, 3 finished), 606 switches
[sched] self-test passed: 3 workers ran 600 work units across 12 timer ticks
[boot] milestone 4 complete: allocator, heap, timer and scheduler online
AUM-BOOT-OK
```

Framebuffer screenshot (`build/frame.png`, 1280×800): dark canvas, cyan aperture
ring with soft halo, amber accent dot, progress hairline — rendered with an
anti-aliased distance-field rasteriser inside the kernel.

## Subsystem maturity (honest)

| Subsystem | Level | Note |
|---|---|---|
| Build system | 7 | one command, warnings-clean, versioned manifest, 8-check regression suite |
| UEFI loader | 7 | QEMU/EDK2 validated; builds identity + direct map; serial-first trace; Secure Boot and real Dell GOP untested |
| Boot ABI (`aum-bootinfo`) | 8 | versioned, magic-checked, **both sides validate** (5 host tests for hostile input) |
| Kernel arch layer (GDT/TSS/IDT) | 7 | IST stacks, 32 exception stubs, `int3` round-trip, fault-safe dispatcher |
| Panic/exception reporting | 7 | fault mode (no lock), register dump + `file:line:column`; no stack unwinding |
| Framebuffer/graphics | 3 | boot mark only; no font, no compositor |
| Physical frame allocator | 7 | firmware-map driven, self-tested in boot, 23 host unit tests |
| Kernel heap | 6 | first-fit + coalescing, `#[global_allocator]`, Box/Vec/String proven in boot |
| Virtual memory / paging | 2 | loader builds identity + 8 GiB direct map + kernel window; kernel still does not own CR3 |
| Local APIC + timer | 6 | calibrated against the PIT, 100 Hz, self-tested |
| Interrupt delivery (`sti`) | 6 | shared stub/dispatcher path, EOI, RFLAGS save/restore |
| Scheduler (cooperative) | 6 | round-robin, per-task stacks, verified self-test, finished stacks reclaimed with the free-frame count proven to return; no preemption |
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
* Scheduling is cooperative: the tick counts time but does not preempt a task.
  Only the BSP's local APIC is initialised; the second vCPU is not started.
* Minimum supported RAM is 304 MiB. Below that the failure is in firmware (288 MiB:
  OVMF exception dump; 256 MiB: OVMF stalls inside `ConOut->OutputString`) — the
  memory sweep 304 MiB–3 GiB passes at every point (`docs/AUDIT-REPORT.md` §5).
* The PIT is used only as a calibration reference; its interrupt is masked and it
  is not a time source.
