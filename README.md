# AUM OS

An independently engineered, Rust-first operating system for x86-64 UEFI machines,
targeting a **Dell Latitude 5501 (Intel Core i7-8665U / 9850H class, Intel UHD
620/630 + NVIDIA GeForce MX150)**.

AUM OS is not a Linux distribution, theme, or web shell. It ships its own UEFI
loader, kernel, rendering engine, desktop shell and applications, and it runs on
the firmware that shipped with the machine.

```
UEFI firmware (existing, untouched)
        │
        ▼
  BOOTX64.EFI            boot/uefi-loader — validates + loads the kernel,
        │                builds page tables, ExitBootServices, hands over BootInfo
        ▼
  aum-kernel.elf         kernel/ — owns CPU state, memory, interrupts, drivers
        │
        ▼
  AUM desktop            graphics/ compositor/ desktop/ applications/  (in progress)
```

![AUM OS boot mark rendered by the kernel on the UEFI GOP framebuffer](docs/media/boot-mark.png)

_Rendered by the kernel itself on the firmware framebuffer at 1280×800
(`docs/media/boot-mark.png`, captured from QEMU by the test harness)._

## Current status (milestone 4 + hardening audit — verified)

| Piece | State | Level |
|---|---|---|
| UEFI loader (PE32+, ELF loading, page tables incl. direct map, handoff) | working | 7 (QEMU+OVMF) |
| Boot ABI — both sides validate hostile input | working, 5 host tests | 8 |
| Kernel entry, serial console, handoff validation | working | 7 |
| GDT/TSS, IDT, exception entry with IST stacks, fault-safe logging | working | 7 |
| Framebuffer + anti-aliased boot mark | working | 6 |
| Physical frame allocator (bitmap) | working, self-tested | 7 |
| APIC timer + interrupts | working, self-tested | 6 |
| Cooperative kernel threads | working, self-tested | 5 |
| Kernel heap (`Box`/`Vec`/`String`) | working, self-tested | 6 |
| Virtual memory / kernel-owned CR3 | loader maps only | 2 |
| Preemption, syscalls, FS, drivers, networking, desktop | not started | 0–1 |

**Audit (2026-12-16).** A full pass over the tree found one critical latent bug —
a `CPUID` wrapper that silently destroyed `RBX` and made boot success depend on
compiler register allocation — plus four cases where the boot ABI promised more
than the code delivered, plus six unbounded untrusted-input paths. All fixed and
re-verified; `scripts/test.sh` went from 7 to 9 checks (33 host tests). Current
honest self-score **7.7/10** (was 6.6); the per-area scorecard, the evidence for
every finding and the concrete 7.7 → 9.8 gap are in
[`docs/AUDIT-REPORT.md`](docs/AUDIT-REPORT.md).

Verification is honest: everything above is checked by `scripts/test.sh`, which
boots the real UEFI image in QEMU with EDK2 firmware and asserts serial markers
plus a framebuffer screenshot. **No physical-hardware validation has happened
yet** — see `HARDWARE_COMPATIBILITY.md`.

## Quick start

```bash
scripts/setup-env.sh     # Rust toolchain + QEMU/EDK2 + glibc shim (once)
scripts/build.sh         # build/kernel ELF + BOOTX64.EFI + ESP tree
scripts/run-qemu.sh      # boot in QEMU, capture serial log (+ --screenshot)
scripts/test.sh          # full regression suite (build + unit + boot + gfx)
```

`scripts/setup-env.sh` exists because the reference environment has restricted
egress: it fetches a Rust toolchain and QEMU/EDK2 from PyPI and npm rather than
upstream distributions. On a normal Linux workstation, substitute `rustup` and
your distro's `qemu-system-x86` + `ovmf` packages; nothing else changes.

## Repository map

```
boot/bootinfo/     boot ABI shared by loader and kernel (no_std, repr(C))
boot/uefi-loader/  UEFI application (PE32+), ELF kernel loader, page tables
kernel/            the kernel: arch/, klog, framebuffer, splash
libraries/support/ freestanding C-runtime stand-ins (memcpy/memset/…)
tools/elf2pe/      deterministic ELF64 -> UEFI PE32+ converter (see ADR-0003)
tools/qemu-compat/ glibc-2.38 shim + version-requirement rewriter for the test host
scripts/           build, run, test, environment setup
docs/              architecture notes, decision records, audit report
hardware/inventory discovered hardware + target baselines
```

## Documentation

* `PROJECT_STATE.md` — objective, architecture, milestone, blockers, next tasks
* `CURRENT_STATUS.md` — what was verified, with evidence
* `NEXT_ACTIONS.md` — the exact next engineering steps
* `DECISIONS.md` — architecture decision records
* `KNOWN_ISSUES.md` — known defects and limitations
* `TEST_RESULTS.md` — per-run test evidence
* `HARDWARE_COMPATIBILITY.md` — target hardware support matrix
* `BUILD_INSTRUCTIONS.md` — reproducible builds and release artifacts
* `SECURITY_NOTES.md` — security model and open questions
* `CHANGELOG.md` — engineering log

## Licence

MIT (see `LICENSE`). No third-party OS code is copied; QEMU/EDK2
and the Rust toolchain are used as *development tools* only and are not part of
the AUM OS image.
