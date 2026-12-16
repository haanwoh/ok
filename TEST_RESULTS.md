# TEST_RESULTS — AUM OS

Append-only. Each entry states environment, scope and raw evidence location.
Emulator results and physical-hardware results are kept in separate sections and
are never merged.

---

## 2026-12-15 — Milestone 1: boot chain on QEMU/EDK2 (PASS)

**Environment.** Debian 12 (bookworm) KVM guest, 2 vCPU (Intel Xeon @2.60 GHz
virtualised), 4034452 kB RAM, no EFI firmware interface exposed to the host VM.
QEMU 11.0.2 (npm `qemu-portable-linux-x64`) with EDK2 `edk2-x86_64-code.fd`
(OVMF), `-machine q35 -m 1G -smp 2 -vga std`, fresh copy of
`edk2-i386-vars.fd` per run.

**Command.** `scripts/test.sh`

**Result.** 6/6 tests passed (log: `build/test-results.log`).

| Test | Result | What it proves |
|---|---|---|
| `build` | PASS | kernel ELF, loader ELF, `BOOTX64.EFI`, manifest produced with no warnings |
| `artifact/manifest` | PASS | staged ESP contains the loader and kernel |
| `artifact/kernel-elf` | PASS | kernel ELF entry is in the higher-half window (`0xffffffff80102810`) |
| `artifact/pe-headers` | PASS | valid PE signature, `EFI_APPLICATION` subsystem (10), entry inside the image |
| `boot/serial-markers` | PASS | loader + kernel milestones present; no `FATAL`/`panic` lines |
| `gfx/screenshot` | PASS | GOP framebuffer captured at 1280×800 (valid PNG) |
| `unit/mem-allocator` | PASS | 23 host-side tests for the frame allocator and heap |

**Serial evidence.** `build/serial.log` (full transcript quoted in
`CURRENT_STATUS.md`). Key line: `AUM-BOOT-OK`.

**Exception-path evidence.** The kernel executes `int3` deliberately; the log
shows `breakpoint self-test: vector 3 handled, rip=0xffffffff80100e75` followed
by `exception path verified end-to-end`. This exercises IDT lookup, IST1 stack
switch, GPR save/restore, Rust dispatch and `iretq`.

**Visual evidence.** `build/frame.png` — 1280×800 boot mark (aperture ring,
accent dot, halo, progress hairline). Archived in the repository as
`docs/media/boot-mark.png` so the evidence survives build cleanups.

**Regressions fixed during this run** (each was reproduced, then verified fixed
by re-running the suite):

1. IST re-load clobbered the hardware frame (bogus vector 268640280, `#GP` after
   `iretq`). Fix: do not reload `rsp` in `isr_common`.
2. Boot mark rendered ~16× too small (unit mix-up in the distance field).
3. Fragmented halo rings (alpha handling added to the rasteriser).

**Not covered.** Anything requiring real hardware, SMP/AP bring-up, interrupts
with `sti`, memory allocation, storage, input, networking, Secure Boot.

**Physical hardware section:** _empty — no physical machine has been used._

---

## 2026-12-15 — Milestone 2: physical allocator + kernel heap (PASS)

**Environment.** Same QEMU 11.0.2 + EDK2 harness as above.

**Command.** `scripts/test.sh`

**Result.** 7/7 (added `unit/mem-allocator`; boot markers extended).

| New evidence | Meaning |
|---|---|
| `[mem] pmm: 1048576 frames tracked (4096 MiB), 247122 free (965 MiB) from 12 usable regions` | firmware map → allocator: 965 MiB released, matching the 965 MiB the kernel reports as usable |
| `[mem] pmm self-test passed: 1024 frames alloc/free, no aliasing` | 1024 frames unique, outside kernel image/BootInfo/framebuffer, accounting restored, double-free rejected |
| `[mem] heap: 4096 KiB of identity-mapped frames at 0x1a7000` | contiguous 1024-frame run obtained from the allocator |
| `[mem] heap self-test passed: Box/Vec/String allocate and free cleanly` | `GlobalAlloc` path, Vec growth/realloc, String formatting, drop glue, no leak |
| `cargo test -p aum-mem --lib` → 23 passed | allocator and heap logic tested on the host (first-fit, alignment, coalescing, double-free, out-of-range) |

**Bugs found by the new tests (not by the boot log).** Three real defects were
caught during development and fixed:

1. Single-bitmap design let `free()` release *reserved* frames (a bitmap cannot
   distinguish reserved from allocated) → replaced with `used` + `owned` bitmaps.
2. `mark_free` freed partially covered frames → inward rounding for release,
   outward rounding for reservation.
3. operator precedence (`&` binds looser than `-`) broke payload alignment →
   explicit parentheses; caught by the alignment test at 64-byte alignment.

**Not covered.** Memory above 4 GiB (needs the direct map), paging changes,
interrupts, SMP.

---

## 2026-12-15 — Milestone 3: local APIC timer + interrupts enabled (PASS)

**Command.** `scripts/test.sh` → 7/7.

**Evidence (serial).**

```
[mem] heap self-test passed: Box/Vec/String allocate and free cleanly
[time] local APIC online: base 0xfee00000, version 0x50014, id 0, 62593800 ticks/s, 100 Hz
[time] enabling interrupts and waiting for 100 timer ticks
[time] observed 100 ticks in ~1 s (target 100)
[time] timer self-test: interrupts delivered and acknowledged
[boot] milestone 3 complete: physical allocator, heap and timer online, entering idle loop
AUM-BOOT-OK
```

| Claim | How it was verified |
|---|---|
| Local APIC is present and responds | version register reads `0x50014` (not all-ones), id 0 |
| APIC timer frequency measured | calibrated against PIT channel 2 (50 ms window) → 62,593,800 ticks/s |
| Periodic 100 Hz tick programmed | 100 ticks observed while blocked in `hlt` for ~1 s |
| Interrupt delivery + EOI + `iretq` with `sti` | first time the CPU runs with interrupts enabled; no fault, timer keeps ticking |
| Allocator is interrupt-safe | heap lock now disables interrupts around the critical section and restores `RFLAGS` |

**Exercised code paths.** 8259 masking, `IA32_APIC_BASE` MSR read/write, SVR/TPR
initialisation, LVT masking, PIT channel-2 timing, IDT gate installation for a
vector above 31, shared `isr_common` path for hardware interrupts, EOI.

**Not covered.** IOAPIC routing, SMP/AP bring-up, preemption (the tick is counted
but nothing is scheduled), x2APIC, TSC-deadline mode, interrupt latency bounds.

---

## 2026-12-15 — Milestone 4: cooperative kernel threads (PASS)

**Command.** `scripts/test.sh` → 7/7, with the new `[sched] self-test passed`
marker asserted.

**Evidence (serial).**

```
[sched] spawned: 4 tasks (3 ready, 0 finished), 0 switches
[sched] worker 0 reached iteration 100
[sched] worker 1 reached iteration 100
[sched] worker 2 reached iteration 100
[sched] finished: 4 tasks (0 ready, 3 finished), 606 switches
[sched] self-test passed: 3 workers ran 600 work units across 12 timer ticks
```

| Claim | How it was verified |
|---|---|
| Context switch preserves execution | 606 switches, every worker completed exactly 200 iterations (no lost/duplicated progress) |
| All three tasks made progress | each printed at its halfway point before the run finished; total 600 units |
| Fresh tasks start correctly | workers entered through the trampoline from a synthetic stack built by `prepare_stack` |
| Timer keeps firing during scheduling | 12 APIC ticks elapsed inside the test window; a zero-tick run is treated as a fatal error |
| Stacks are independent | each task owns 16 KiB from the frame allocator and is never resumed on another stack |

**Not covered.** Preemption (tasks yield voluntarily), task reaping (a finished
task's stack is not yet returned to the allocator), priority, CPU affinity, SMP.

---

## 2026-12-16 — Audit + hardening (PASS)

**Environment.** Same KVM guest and QEMU/EDK2 as above; `AUM_MEMORY` and
`AUM_GPU` varied to cover the RAM and framebuffer axes. Full narrative:
`docs/AUDIT-REPORT.md`.

**Suite.** `scripts/test.sh` → **9 passed, 0 failed** (was 7/7 before the audit;
`unit/boot-contract` was added).

| Test | Result | What it proves |
|---|---|---|
| `build` | PASS | kernel + loader build warning-free after the CPUID and handoff changes |
| `artifact/manifest` | PASS | staged ESP is complete |
| `artifact/kernel-elf` | PASS | entry still in the higher-half window |
| `artifact/pe-headers` | PASS | loader PE remains valid for firmware |
| `unit/mem-allocator` | PASS | 23 allocator/heap tests |
| `unit/boot-contract` | PASS | 5 new tests: hostile region counts, wrapping ends, impossible geometry, absurd ABI size |
| `boot/serial-markers` | PASS | full boot incl. `AUM-BOOT-OK`, no `FATAL`/`panic` |
| `gfx/screenshot` | PASS | 1280×800 capture still valid |

**Failure-mode matrix.**

| Scenario | Result | Evidence |
|---|---|---|
| 304 / 320 / 384 / 448 / 512 / 768 / 1024 MiB | PASS | `[boot] ready: … usable RAM … AUM-BOOT-OK` |
| 2048 MiB | PASS | `1989 MiB usable RAM in 104 regions` |
| 3072 MiB | PASS | `3013 MiB usable RAM in 101 regions` |
| 288 MiB | firmware exception dump before kernel entry | not a kernel defect; support boundary (`KNOWN_ISSUES` #11) |
| 256 MiB | firmware stalls inside `ConOut->OutputString` (RIP in OVMF, `R15`=ConOut) | same boundary |
| Headless (`AUM_GPU=none`) | PASS | `framebuffer absent`, boot continues to `AUM-BOOT-OK` |
| `int3` self-test | PASS | `breakpoint self-test: vector 3 handled, rip=…` |
| ACPI RSDP validation | PASS | `signature and checksum valid (rev 2, 36 bytes)` |
| Direct map validation | PASS | `direct map verified: phys 0x10032018 …` |
| CPUID A/B regression | PASS | hand-written asm → FAIL (`2549861954686742 ticks`); intrinsic → PASS (`100 ticks`) |
| Task stack reclaim | PASS | `[sched] stack reclaim verified: 3 stacks reaped, free frames 246094 -> 246094 (48 KiB returned)` |
| 60 s soak (`--hold 60`) | PASS | `[idle] ticks=6112 uptime=61s`; heartbeat every 5 s shows exactly 500 ticks (100 Hz holds), no faults |

**Not covered.** Preemption, SMP, physical hardware, stability beyond 60 s.

---

## How to reproduce a run

```bash
export PATH=$HOME/.local/rust/prefix/bin:$PATH
scripts/setup-env.sh        # once
scripts/test.sh             # build + structural + boot + screenshot
cat build/test-results.log  # machine-readable summary
```
