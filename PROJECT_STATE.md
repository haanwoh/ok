# PROJECT_STATE — AUM OS

_Last updated: 2026-12-16 (milestone 4 + hardening audit: critical CPUID
corruption fixed, boot ABI made honest, untrusted-input paths bounded).
Audit report: [`docs/AUDIT-REPORT.md`](docs/AUDIT-REPORT.md)._

## Objective

AUM OS is an independent, Rust-first x86-64 operating system for the Dell
Latitude 5501. It must be genuinely bootable on real UEFI firmware, own its boot
path, kernel, drivers, rendering engine, desktop shell and applications, and be
reproducibly buildable and testable from source.

Non-goals: being a Linux distribution or desktop environment, wrapping a browser
or web runtime, or reproducing another OS's visual identity.

## Target hardware (baseline)

| Component | Baseline |
|---|---|
| Machine | Dell Latitude 5501 (2019 business laptop) |
| CPU | Intel Core i5/i7 8th–9th gen (e.g. i7-8665U, 4C/8T, AVX2, no AVX-512) |
| iGPU | Intel UHD Graphics 620/630 (GOP framebuffer available at boot) |
| dGPU | NVIDIA GeForce MX150, 2 GB GDDR5 (optional, not required for desktop) |
| RAM | DDR4-2666 SO-DIMM, typically 8–32 GiB |
| Storage | NVMe SSD (PCIe 3.0 x4) |
| Firmware | Dell UEFI (Insyde-based), TPM 2.0, Secure Boot capable |
| Network | Intel Wi-Fi 6 AX200/9560 class + Realtek/Intel GbE (varies by SKU) |

The development sandbox is **not** this machine (see
`hardware/inventory/hardware-report.md`); all hardware claims below are marked
with their evidence level.

## Architecture

```
               +---------------------------+
               |  applications (Rust)      |  n/a yet
               +---------------------------+
               |  desktop shell / comp     |  n/a yet
               +---------------------------+
               |  graphics engine          |  boot mark only (milestone 1)
               +---------------------------+
               |  kernel core              |  ring 0, single CPU, no scheduler yet
               |   arch: gdt/idt/cpu       |  working
               |   mem: physmap/heap       |  not started
               |   drivers: pci/nvme/kbd   |  not started
               +---------------------------+
               |  aum-bootinfo (ABI)       |  frozen at version 1
               +---------------------------+
               |  UEFI loader (PE32+)      |  working
               +---------------------------+
               |  Dell UEFI firmware       |  unmodified, Secure Boot off for now
               +---------------------------+
```

Design constraints that shape everything:

1. **Rust everywhere**, `unsafe` confined to small, audited modules (`arch/`,
   register writes, MMIO). Assembly only for interrupt entry/exit, CPU state and
   the firmware ABI.
2. **No C in the OS**: the only non-Rust object is `libraries/support`, which is
   itself written in Rust and compiled with `rustc --emit=obj` (it exists because
   a `no_std` kernel still needs `memcpy`/`memset` symbols).
3. **Deterministic images**: a custom ELF→PE converter instead of `lld-link`,
   because the environment has no PE linker; the converter is a separate tested
   tool with a documented PE layout (ADR-0003).
4. **Verifiable boot**: every milestone must be reproducible via
   `scripts/test.sh` and must record evidence in `TEST_RESULTS.md`.

## Milestones

| # | Name | State |
|---|---|---|
| P0 | Hardware/environment inventory | **partial** — sandbox inventoried, Dell needs physical access |
| P1 | Repo + reproducible build | **done** (setup, build, run, test scripts) |
| P2 | UEFI bootloader | **done (QEMU)** — memory map, GOP, ELF load, paging, ExitBootServices |
| P3 | Minimal kernel | **done (QEMU)** — serial, FPU/SSE, GDT/TSS, IDT+IST, exceptions, BootInfo |
| P4 | Repeatable QEMU boot | **done** — headless harness, PASS/FAIL, screenshot |
| P5 | Memory management | **partial** — frame allocator + heap done; paging/direct map pending |
| P6 | Interrupts/timer/APIC | **partial** — exceptions, 8259 mask, xAPIC timer; no IOAPIC/MADT yet |
| P7 | Scheduler/threads | **partial** — cooperative round-robin, per-task stacks; no preemption yet |
| P8 | PCI + framebuffer drivers | not started (boot framebuffer only) |
| P9 | Input (PS/2 + USB keyboard) | not started |
| P10 | Filesystem (AUMFS) + NVMe | not started |
| P11 | Syscalls + userspace | not started |
| P12 | Graphics engine + desktop shell | not started (boot mark only) |
| P13 | Applications + SDK | not started |
| P14 | Networking | not started |
| P15 | Release pipeline | not started |

## What actually works right now

Verified by `scripts/test.sh` (6/6 passing) against QEMU 11.0.2 + EDK2:

1. Firmware loads `\EFI\BOOT\BOOTX64.EFI`.
2. Loader negotiates UEFI protocols, reads the memory map (100 regions),
   queries GOP (1280×800, BGR), loads `\EFI\BOOT\kernel.elf` from the ESP,
   verifies ELF program headers, stages segments to their physical addresses,
   builds identity (0–8 GiB) + higher-half kernel page tables, converts
   `BOOT_INFO`, calls `ExitBootServices`, and jumps to the kernel entry with the
   `BootInfo` pointer in `RCX`.
3. Kernel brings up physical memory: frees the firmware's usable regions into a
   two-bitmap frame allocator (1,048,576 frames tracked, 965 MiB free), runs a
   1024-frame alloc/free self-test that checks reservations and double-free, then
   creates a 4 MiB kernel heap and proves `Box`/`Vec`/`String` round-trip with no
   leak.
4. Kernel writes to COM1, sets up FPU/SSE (CR0.EM/MP, CR4.OSFXSR), builds a GDT
   with ring-0 code/data + TSS (IST1), loads it, installs an IDT with 32
   exception stubs, detects vendor/features via CPUID, runs an `int3`
   self-test that round-trips through `iretq`, prints the memory map, paints an
   anti-aliased boot mark on the GOP framebuffer, and reaches its idle loop with
   `AUM-BOOT-OK`.

## Current blockers

* **No physical Dell access.** The sandbox is a KVM guest with no DMI/EFI
  variable access, so real-hardware validation, firmware quirks (Dell's GOP
  behaviour, MX150 power sequencing, AX200 firmware loading) cannot be tested
  and must not be claimed.
* **No hardware inventory of the target.** `hardware/inventory/` records what the
  sandbox exposes plus a documented Dell baseline, clearly marked unverified.

## Next three tasks

1. P5: physical frame allocator + higher-half direct map + kernel heap, with
   host-side unit tests for the allocator logic.
2. P6: 8259 mask + local APIC timer + a monotonic tick, then a minimal
   preemptive scheduler (P7) driven by that tick.
3. Make the boot image a real ESP directory tree + a FAT image builder so the
   same artifacts can be written to a USB stick (`scripts/make-image.sh`).
