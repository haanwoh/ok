# DECISIONS — AUM OS architecture decision records

Format: ADR-NNNN — title, status, context, decision, consequences.

---

## ADR-0001 — Rust for the entire system, assembly only at ABI boundaries

**Status:** accepted (2026-12)

**Context.** The directive requires Rust-first and forbids C kernel/application
components unless technically impossible. Rust has no stable inline-assembly
alternative for interrupt entry/exit, `naked` stubs, GDT/TSS loading, or the
UEFI calling convention.

**Decision.** All logic is Rust. Assembly appears only in `#[unsafe(naked)]`
stubs (exception entry, context switch), single-instruction register wrappers
(`lgdt`, `lidt`, `ltr`, `cpuid`, port I/O), and nothing else. The only non-Rust
object file in the image is `libraries/support`, which is *Rust source* compiled
with `rustc --emit=obj` because a `no_std` build still needs `memcpy`/`memset`
symbols before the core library provides them.

**Consequences.** Two build paths (Cargo for crates, raw `rustc` + `rust-lld` for
final links). Accepted; a future `cargo xtask` will hide it.

---

## ADR-0002 — Custom boot ABI (`aum-bootinfo`) rather than Linux boot protocol

**Status:** accepted

**Context.** Multiboot/GDT/Linux boot protocols carry assumptions (32-bit entry,
setup headers, no UEFI memory-map fidelity) that constrain a UEFI-native OS.

**Decision.** A versioned `#[repr(C)]` `BootInfo` with magic
`0x4F4F_4253_4F4D_5541`, version 1, a self-describing `size`, framebuffer
descriptor, memory map (`MemoryRegion` array), RSDP address, and ACPI-friendly
flags. The kernel validates magic, version and size before trusting anything.

**Consequences.** Loader and kernel must be updated together when the ABI
changes; version bumps are recorded in `CHANGELOG.md`.

---

## ADR-0003 — Replace `lld-link` with an in-project ELF→PE32+ converter

**Status:** accepted

**Context.** UEFI requires a PE32+ (EFI application) image; the available
toolchain has no PE linker (`lld-link` absent, `rust-lld` can emit ELF only),
and no `objcopy` PE support for x86-64-uefi targets.

**Decision.** `tools/elf2pe` converts the loader's ELF to PE32+:
`.text/.rdata/.data/.reloc/.bss`, section-aligned RVAs, one page reserved for PE
headers in the linker script (`. = 0x10001000`), and `IMAGE_REL_BASED_DIR64`
blocks for the 170 base relocations. It is validated two ways: a hello-world UEFI
app that prints through `ConOut`, and structural audits of every produced image
(section bounds, relocation targets, entry point inside `.text`).

**Consequences.** PE layout is our responsibility (a first bug — shifted RVAs by
0x1000 — was caught by an independent audit and fixed). The converter is
deterministic and testable in CI. No PE exception directory is emitted yet;
UEFI does not require one for firmware error handling.

---

## ADR-0004 — Everything is higher-half; loader identity-maps low memory

**Status:** accepted

**Context.** The kernel must know where it is regardless of where firmware put
its image.

**Decision.** Link the kernel at `0xffffffff80100000` (physical `0x100000`). The
loader copies segments to their physical addresses, zeroes `.bss`, and builds
page tables with an 0–8 GiB identity map plus a 16 MiB kernel window at
`PML4[511]`. `HHDM_BASE` is reserved for the full direct map once the kernel owns
paging.

**Consequences.** Physical addresses below 8 GiB are directly usable; above that
the kernel needs the direct map (P5b). The kernel's own CR3 takeover is a P5b
task so the kernel can add mappings without the loader's help.

---

## ADR-0005 — Dedicated IST stacks for all exceptions

**Status:** accepted

**Context.** A fault on a corrupted stack must still be reportable; a stack
overflow must not triple-fault silently.

**Decision.** TSS.IST1 points at a 32 KiB stack; every IDT entry has `ist = 1`.
`isr_common` does **not** reload `rsp`: the CPU already switched stacks, and
re-loading the IST top would overwrite the hardware frame. It only aligns the
stack before the SysV call and restores `rsp` from a saved frame pointer after.

**Consequences.** This exact re-load was a real bug (frame corruption producing
a bogus vector and a `#GP` after `iretq`); the invariant is now documented in
`kernel/src/arch/idt.rs` and covered by the `int3` self-test plus the boot
regression's "no FATAL" assertion.

---

## ADR-0006 — Boot-time graphics: GOP framebuffer now, engine later

**Status:** accepted

**Context.** The MX150 is optional and NVIDIA bring-up on real laptops is a long
project; the desktop must be usable without it.

**Decision.** Draw into the firmware's GOP framebuffer (1280×800 on the QEMU
baseline, BGR) using a small software rasteriser (anti-aliased discs/rings via
distance fields). A real rendering engine (damage tracking, vector paths,
compositor) comes at P12; the Intel iGPU is the primary target for acceleration,
the MX150 an optional future backend.

**Consequences.** No hardware acceleration yet; resolution depends on the
firmware's chosen mode. Rendering code is pure Rust with no MMIO.

---

## ADR-0007 — Verification harness asserts serial markers, not "it exited 0"

**Status:** accepted

**Context.** Early bugs (wrong UEFI calling convention, PE RVA shift) produced
silent failures that a naive "did QEMU start?" check would call success.

**Decision.** `scripts/run-qemu.sh` drives QEMU headless with fresh firmware
variables, captures COM1 to a file, and only reports PASS when the kernel's own
`AUM-BOOT-OK` marker appears. `scripts/test.sh` additionally asserts eleven
progress markers, forbids any `FATAL`/`panic` line, checks ELF/PE structure, and
validates the screenshot dimensions.

**Consequences.** Failures are informative (the log is printed on every run).
Boot takes ~2 s, so the whole suite runs in ~5 s and is cheap enough to run
before every commit.

---

## ADR-0008 — Environment bootstrap fetches tools from PyPI/npm, not upstream

**Status:** accepted, with a documented exit path

**Context.** The reference environment blocks `static.rust-lang.org`,
`sh.rustup.rs` and the Debian mirror. QEMU must be obtained somehow to verify
anything.

**Decision.** `scripts/setup-env.sh` installs Rust from `arena-rust-toolchain`
PyPI wheels and QEMU/EDK2 from the `qemu-portable-linux-x64` npm package, then
rewrites glibc version requirements and preloads a tiny compatibility shim
(`tools/qemu-compat/`) so a glibc-2.38 binary runs on glibc 2.36. On a normal
workstation the same script's steps are replaced by `rustup` + distro packages;
nothing in the OS image depends on this bootstrap.

**Consequences.** The bootstrap is a *development environment* concern only. It
is documented, idempotent, and isolated outside the repository (`~/.local`).

---

## ADR-0009 — Two bitmaps for the frame allocator

**Status:** accepted

**Context.** A single "used" bitmap cannot tell a frame reserved by firmware from
one the kernel handed out, so `free()` on a reserved address silently makes
firmware memory allocatable. The first implementation had exactly this hole; the
host tests caught it.

**Decision.** Two bits per frame: `used` (unavailable) and `owned` (handed out by
`alloc`, therefore legally freeable). `free()` requires `owned`; `mark_free` skips
frames that are owned. Release rounds *inward* (only fully covered frames become
available) while reservation rounds *outward* (never clip a reservation).

**Consequences.** 256 KiB of static bitmaps for the first 4 GiB (acceptable; the
heap replaces them once the direct map exists). Remaining hardware complexity:
none — the logic is pure and host-tested.

---

## ADR-0010 — Heap over identity-mapped frames, with a spin lock

**Status:** accepted, with a known interrupt-safety follow-up

**Context.** The kernel needs `Box`/`Vec`/`String` long before it owns paging.
The loader's identity map makes every physical address a valid kernel pointer.

**Decision.** `kheap` takes a 4 MiB contiguous run from the frame allocator,
initialises `aum_mem::heap::Heap` over it and exposes it as
`#[global_allocator]` behind a minimal atomic spin lock. Every allocation goes
through the tested implementation; the kernel-side code is only glue.

**Consequences.** Works today because interrupts are disabled. The instant the
timer milestone enables them, the lock must save/restore `RFLAGS` (tracked in
`KNOWN_ISSUES.md` #4) — otherwise a timer interrupt inside an allocation could
deadlock. When the direct map lands, the heap becomes growable by mapping further
frame runs instead of relying on contiguity.

---

## ADR-0011 — Interrupt policy: save/disable/restore, and locks disable interrupts

**Status:** accepted

**Context.** The timer milestone turns `sti` on for the first time. Anything that
was "safe because interrupts are off" becomes a latent deadlock: a tick arriving
while the heap lock is held, followed by an allocation inside the handler, would
spin forever.

**Decision.** All interrupt-flag manipulation goes through
`arch::interrupt::{enable, disable, disable_save, restore, without_interrupts}`.
Locks that may be taken by both normal and interrupt context disable interrupts
before acquiring and restore the saved flag after releasing. The heap lock
follows this rule; the saved flag lives in a static because `GlobalAlloc` cannot
carry it, which is sound on one CPU with interrupts off across the section.

**Consequences.** Correct on the BSP today. When SMP or nested interrupt handlers
appear, the static must become per-CPU state (`KNOWN_ISSUES.md` #4). The rule is
easy to audit: no raw `sti`/`cli` outside `arch::interrupt`.

---

## ADR-0012 — Timer calibration against the PIT, not a guessed frequency

**Status:** accepted

**Context.** The APIC timer's input frequency differs per machine and firmware
does not report it. Assuming a value produces a clock that is plausibly wrong —
the kind of "works in QEMU" bug this project must avoid.

**Decision.** Measure it: program the PIT channel 2 as a 50 ms one-shot (its
1.193182 MHz input is architectural), count APIC timer ticks across that window,
scale to a per-second value, and program the periodic timer from that. The
measured frequency is logged every boot.

**Consequences.** Boot cost is 50 ms. The measurement is verified end-to-end by
observing 100 ticks over ~1 s. On hardware with a PIT-deficient (legacy-free)
firmware, calibration must move to the HPET or TSC — recorded in
`KNOWN_ISSUES.md` and `NEXT_ACTIONS.md`.

---

## ADR-0013 — Cooperative scheduling first, preemption second

**Status:** accepted

**Context.** Preemptive scheduling on x86-64 requires either a separate interrupt
stack for the scheduler or in-place rewriting of the interrupted task's frame.
Both change the interrupt return path that milestone 3 just stabilised. Doing
them in the same step as "does a context switch work at all?" would make any
failure ambiguous.

**Decision.** Land cooperative threads first: a single `switch` that saves the
six callee-saved registers and swaps stacks, a trampoline so new tasks start
through the same `ret`, and `yield_now()` as the only switch point. The timer
keeps running and is verified to keep firing during the test (12 ticks).

**Consequences.** Task code must not block forever without yielding — acceptable
for kernel self-tests and the boot path, not for a desktop. The next milestone
adds a preemption point in the timer handler (rewrite the frame's `rip`/`rsp`
from the scheduler's saved contexts) and reaps finished task stacks. Because the
switch path is already proven, a preemption bug can be attributed to the frame
rewrite alone.

---

## ADR-0014 — Use compiler intrinsics for privileged instructions that alias a reserved register

**Status:** accepted (post-incident, 2026-12-16)

**Context.** `CPUID` writes `RBX`, which is callee-saved. The classic hand-written
sequence saves it through a spare register:

```asm
mov {tmp:e}, ebx
cpuid
xchg {tmp:e}, ebx
```

This is correct only if the compiler does not allocate `RBX` for `tmp`. LLVM may
do exactly that, and then `mov` is a no-op, `cpuid` destroys the caller's `RBX`,
and the `xchg` restores something else. The failure is silent, layout-dependent,
and in a kernel it presents as unrelated memory corruption: the audit saw a tick
counter read back as `0x00090F16_00090F16` and a later print take `#GP` on a wild
pointer. It survived bisection over interrupts, PIT calibration and timer
programming because the bug is in codegen, not in any of those subsystems.

**Decision.** Privileged instructions whose result set includes a reserved or
callee-saved register are reached through the compiler intrinsic when one exists
(`core::arch::x86_64::__cpuid`, `__cpuid_count`). Hand-written wrappers are
restricted to instructions whose operands we can name exactly (`rdmsr`/`wrmsr`,
port I/O, `lgdt`/`lidt`, `sti`/`cli`).

**Consequences.** The wrapper is one line longer to explain but cannot depend on
register allocation. `tools/gdb_watch.py` (a `Z2` hardware-watchpoint client for
the QEMU gdbstub) is part of the debugging kit: the decisive observation here was
that the watchpoint **never fired on a write**, which reclassified the bug from
"stray store" to "clobbered register".

---

## ADR-0015 — The kernel validates the whole handoff; the loader proves the map

**Status:** accepted (2026-12-16)

**Context.** The boot ABI said "kernel validates before calling", but the kernel
consumed the loader's region count, region endpoints and framebuffer span
unchecked, and the loader advertised a direct map it never built. Trust in both
directions was documentation rather than code.

**Decision.** Two rules, enforced in code, with a test each:

1. Every field crossing the loader→kernel boundary is bounded before use: region
   count (`MAX_REGIONS`), pointer alignment, non-empty and page-aligned regions,
   non-wrapping endpoints, non-overlapping `Usable` ranges, a bounded framebuffer
   span, and a `BootInfo` size range. Violations are fatal with a diagnostic that
   names the value — never a silent clamp.
2. Advertised mappings are verified, not assumed: the loader builds the direct
   map it reports, and the kernel proves at boot that `phys + hhdm_offset`
   resolves by reading the handoff block through both views.

**Consequences.** A loader/kernel or firmware/loader mismatch fails loudly at
boot with the offending value in the log, instead of surfacing as an unrelated
fault later. Host-side tests (`unit/boot-contract`, 5 cases) cover the hostile
inputs that cannot be produced by the real loader. The cost is one extra page
table entry and ~1 KiB of code in the boot path.
