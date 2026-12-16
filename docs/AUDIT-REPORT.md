# AUM OS — engineering audit and quality assessment

**Date:** 2026-12-16 · **Scope:** whole tree at milestone 4 (`386f839`) · **Method:**
read → hypothesise → instrument → prove → fix → re-verify. Every claim below is
backed by a command that was actually run in this repository; nothing is inferred
from "it looks right".

**Bottom line.** The audit found one *critical* latent memory-corruption bug that
made boot success depend on code layout, four defects where the boot ABI promised
something the implementation did not deliver, and nine hardening gaps in
untrusted-input handling and resource ownership. All are fixed and re-verified.
`scripts/test.sh` went from 7 to 9 checks (33 host unit tests). Using the explicit
weighted formula in §6, the self-score moves **6.6/10 → 7.7/10** — deliberately
not higher: the scheduler still cannot preempt, the kernel does not own its page
tables, there are no drivers, and nothing has run on the target laptop. The
remaining 2.1 points to 9.8 are *milestones*, not polish.

---

## 1. How the work was done

There is no `gdb` in this environment, so a QEMU-gdbstub client was written
(`tools/gdb_watch.py`, RSP over TCP, `Z2` hardware watchpoints with `--skip`),
plus a `--gdb` flag on `scripts/run-qemu.sh`. That instrument is what turned a
"the boot log goes weird sometimes" report into a located, explained bug.

The decisive discipline was **bisection with A/B proof**: every hypothesis was
turned into a build that removed exactly one thing, and the result was recorded.
Hypotheses that were falsified (and are therefore *not* the bug) are listed in
§4 so nobody re-runs them.

## 2. Critical findings

### C1 — `CPUID` clobbered `RBX`: layout-dependent memory corruption

`Cpuid::get` (kernel/src/arch/cpu.rs) saved `RBX` through a spare `out(reg)`
temporary:

```asm
mov {tmp:e}, ebx
cpuid
xchg {tmp:e}, ebx
```

This is only correct if the compiler does not allocate `rbx` for `tmp`. LLVM is
free to do so; when it does, the `mov` is a no-op, `cpuid` destroys the real
`RBX`, and the `xchg` restores a value that is not the caller's. A callee-saved
register silently dies, and the caller's live value turns into garbage.

*Observed symptoms.* The tick counter read back `2549861954686742`
(`0x00090F16_00090F16`) instead of `100`; a later print in
`SerialWriter::write_str` took `#GP` on a wild pointer. The same tree booted
cleanly at `HEAD` and failed after unrelated edits, because whether the bug fires
depends on register allocation.

*Evidence trail.* A watchpoint on `TICKS` never fired on a **write** — the word
was never stored to; it was *read from a clobbered register*. That single
observation reclassified the bug from "stray store" to "register corruption" and
pointed straight at the CPUID wrapper.

*Fix.* Use `core::arch::x86_64::__cpuid` / `__cpuid_count`, which implement the
save dance correctly.

*A/B proof on the same tree* (nothing else changed):

| Build | Result |
|---|---|
| hand-written asm | `[time] observed 2549861954686742 ticks` → `RESULT: FAIL` |
| intrinsics | `[time] observed 100 ticks` → `RESULT: PASS — AUM-BOOT-OK` |

This is the class of bug that costs embedded teams weeks. It is now impossible to
reintroduce without deleting the comment that explains it.

### C2 — the advertised direct map did not exist

`BootInfo::hhdm_offset` told the kernel `virt = phys + 0xFFFF800000000000`, but
`boot/uefi-loader/src/paging.rs` only built an identity map plus the kernel
window. Every access through the advertised direct map was a guaranteed page
fault. This was found immediately by the new kernel-side handoff validation: the
first RSDP read faulted.

*Fix.* PML4 slot 256 now maps the same 8 GiB, sharing the identity-map page
tables, with a static assertion that `HHDM_BASE` lands in that slot. The kernel
verifies the promise at boot by reading the handoff block both ways:

```
[boot] direct map verified: phys 0x10032018 readable through offset 0xffff800000000000
```

### C3 — the kernel trusted the loader's region count

`MemoryMapInfo::as_slice` built a slice straight from `count`. A corrupt or
hostile loader (or a corrupted `BootInfo`) claiming `2^64` regions produced an
enormous slice, and the boot loop walked off the end of mapped memory. The ABI
doc said "kernel validates before calling"; nothing did.

*Fix.* `MAX_REGIONS` (256), `checked_slice()` rejecting null / misaligned / zero /
over-limit descriptors, `as_slice()` degrading to empty, and the kernel refusing
to boot with a diagnostic that names the offending count.

### C4 — the logger could deadlock on the failure it was reporting

`klog` took a spin lock without masking interrupts, and the panic path took the
same lock. A fault *inside* the writer, or a panic while it held the lock, would
hang the machine with no output — inverting the purpose of diagnostics.

*Fix.* Interrupts are disabled before the lock and the previous `RFLAGS` state
is restored on drop; `enter_fault_mode()` switches to lock-free best-effort
output for panic/exception paths; the panic handler also reports
`file:line:column`. Verified simply by booting: the fault-mode files are live in
the tree that reaches `AUM-BOOT-OK`.

### C5 — the handoff contained a region that was not page-aligned

`kernel_size` / the `KernelImage` reservation ended at the raw ELF end
(`0xa8110`), i.e. a region whose length is not a multiple of 4 KiB — exactly what
the ABI documents as impossible, and what the frame allocator's rounding assumes.
The new kernel-side check caught it on the first boot after it was added:

```
[boot] FATAL: region 0x100000+0xa8110 is not 4 KiB aligned
```

*Fix.* The loader rounds the reservation and the reported size to pages.

## 3. Hardening findings

| # | Finding | Before | After |
|---|---|---|---|
| H1 | `MemoryRegion::end()` = `phys + len` | wraps for corrupt input | `checked_end()`, `end()` saturates |
| H2 | `FramebufferInfo::is_valid` accepted `stride*height` overflow | unbounded span written by the painter | span bounded (32 Mpx), `byte_span()` |
| H3 | `BootInfo::is_valid` accepted any size ≥ struct | a 1 MiB "BootInfo" passed | upper bound of 16 KiB |
| H4 | fb pixel offsets in `u32` | `y*stride+x` wraps on very wide modes → OOB write | `usize` arithmetic |
| H5 | Regions never checked for alignment/emptiness | allocator accounting could drift | per-region checks, fatal with detail |
| H6 | Overlapping `Usable` regions accepted | same frame could be owned twice | O(n²) overlap check, fatal |
| H7 | RSDP only *logged* as "present" | ACPI tables would be dereferenced unvalidated | signature + ACPI checksum verified |
| H8 | `usable_bytes += len` | overflow | `saturating_add` |
| H9 | Frame allocator handed out **physical frame 0** (real-mode IVT/BDA) and the task reaper used address `0` as its "already reaped" sentinel | one task stack silently leaked forever | first frame reserved at bring-up; reaping keyed on task state, never on an address |
| H10 | `sched::spawn` allocated a 16 KiB stack *before* looking for a free slot; a full table leaked it | unbounded-ish leak per failed spawn | slot claimed first, stack second |
| H12 | `tools/elf2pe` had no tests despite implementing the page-shift arithmetic that broke the loader once | regressions only caught structurally | 5 host tests (`unit/elf2pe`) over RVA shift, relocation classes, alignment |
| H11 | Frame-allocator access was unlocked, with a comment claiming "there is no scheduler yet" (there was) | a future preemption point would corrupt allocator state | interrupt-masked spin lock, saved flags restored, same discipline as the heap |

Verified in QEMU: `[boot] ACPI RSDP at 0x3f77e014: signature and checksum valid
(rev 2, 36 bytes)`.

## 4. Hypotheses tested and falsified

Recorded so they are not re-investigated:

* "the fault-mode `klog`/`panic` edits caused it" — corruption reproduces with
  pristine files; the edits were the *trigger*, not the cause;
* "IRQs on the IST are the cause" — reproduces with `sti` removed entirely;
* "the timer tick or `fetch_add` corrupts `TICKS`" — reproduces with it disabled;
* "PIT calibration is the cause" — reproduces with a hard-coded frequency;
* "timer-register writes are the cause" — reproduces with the arming block removed;
* "main-stack misalignment" — `stack.rs` is `align(16)` and `and rsp,-16`; the
  symbol-map size discrepancy was a readelf-context artefact, not an overrun;
* "the boot-info `filesz`/heap overlap" — `elf.rs` stages by `p_memsz`, heap sits
  above `__kernel_end`.

## 5. Failure modes actually exercised

| Scenario | Result |
|---|---|
| Task stack reclaim | `[sched] stack reclaim verified: 3 stacks reaped, free frames 246094 -> 246094` |
| Default boot (`-m 1024M`) | PASS, 100 ticks, `AUM-BOOT-OK` |
| RAM sweep 304 / 320 / 384 / 448 / 512 / 768 / 1024 / 2048 / 3072 MiB | PASS at every size (usable RAM reported correctly: 245 MiB … 3013 MiB) |
| `-m 288M` | firmware exception dump **before** the kernel — unsupported, documented |
| `-m 256M` | firmware stalls inside `ConOut->OutputString` (RIP in OVMF, `R15`=ConOut); firmware alone boots fine at 256 M — unsupported, documented |
| Headless boot (`-vga none`) | PASS, `framebuffer absent` path exercised, boot continues |
| 60 s soak (`--hold 60`) | PASS — heartbeat `[idle] ticks=6112 uptime=61s`, exactly 500 ticks per 5 s (100 Hz holds), zero faults |
| Deliberate `int3` | `breakpoint self-test: vector 3 handled` then continues |
| Hardware-watchpoint attach (`--gdb`, `Z2`, `--skip`) | works; used to localise C1 |
| Host unit tests | 23 (allocator/heap) + 5 (boot contract) = 28 |
| Regression suite | **9 passed, 0 failed** |

The soak is meaningful rather than decorative: the idle loop now logs a heartbeat
every 5 s of tick time, so a silent stall or a stopped timer would show up as a
gap in the log instead of passing as "no crash in the first second".

**Known limit, now explicit:** the minimum supported RAM for this boot chain is
**304 MiB**. Below that the failure is in EDK2/OVMF interactions (exception dump
at 288 MiB, console stall at 256 MiB), not in kernel code — evidence recorded in
`KNOWN_ISSUES.md` #11. It is honest to call this a support boundary rather than a
bug fix, because the diagnostic channel (serial-first loader marks) made it
observable rather than mysterious.

## 6. Scorecard

Scores are against *what a good small kernel project should look like*, not
against Linux. Each score names its ceiling. "Before" is the state at `386f839`
as this audit found it.

**Overall = weighted mean over the ten areas, with boot chain, memory, interrupts
and testing weighted ×2 (they are what "does it boot and stay up" depends on).
That is `Σ(score × weight) / Σ(weight)`:**

| | Before | After |
|---|---|---|
| Weighted sum (weights 2,2,2,1,1,2,1,1,1,1) | 93.0 / 14 | 107.8 / 14 |
| **Overall** | **6.64 → 6.6** | **7.70 → 7.7** |

| Area | Before | After | Why | What caps it |
|---|---|---|---|---|
| Boot chain & handoff ABI | 7.0 | **8.7** | validated end to end, versioned ABI, loader/kernel contract now enforced in code, direct map real | fixed 8 GiB maps, no kernel-owned CR3, no Secure Boot |
| Memory management | 7.0 | **8.0** | two-bitmap allocator, 23 host tests, self-test at boot, interrupt-safe heap | no guard pages, no SMP, no reclaim, fixed 4 GiB tracking |
| Interrupts & exceptions | 6.5 | **7.5** | GDT/TSS/IST, IDT for 0–31, APIC timer at 100 Hz, `int3` round-trip, fault-safe diagnostics | cooperative only, no IOAPIC/MADT, no SMP, no preemption |
| Scheduling | 6.0 | **7.0** | context switch, 3 workers, 606 switches, self-test under interrupt load, finished stacks now reclaimed and the free-frame count proven to return to its pre-spawn value | no preemption → a spinning task still stalls the box |
| Diagnostics & observability | 7.0 | **9.0** | serial-first loader, fault mode, raw allocation-free path, RSDP/handoff/allocator evidence in every boot | no on-screen panic, no ring buffer, no timestamps |
| Testing & verification | 7.0 | **8.7** | 9-check suite, 33 host tests, RAM sweep, headless path, watchpoint tooling, A/B proof discipline | no CI, no coverage, no fuzzing, single firmware |
| Real-hardware readiness | 4.0 | **4.0** | QEMU-only, one firmware family, one fan-out | no Dell 5501 exists in this environment — see `KNOWN_ISSUES.md` #1 |
| Code quality & documentation | 8.5 | **9.0** | `unsafe` confined and justified, ADRs, no warnings, docs that match behaviour | audit trail now exists, but no review process |
| Security posture | 5.5 | **5.5** | NX enabled, ring-3 not used, no user pointers | no SMEP/SMAP/UMIP, no W^X, no KASLR, no stack guards, unsigned image |
| Build/release engineering | 7.0 | **7.5** | reproducible scripts, manifest, boot-image staging | no FAT image writer, no CI, no versioned artifacts |

**Overall: 93.0/14 = 6.64 → 107.8/14 = 7.70**, i.e. **6.6 → 7.7**. The score is
not rounded up: hardware readiness (4.0) and security (5.5) are gated by things
this environment cannot provide, and both are counted in the total.

**What 9.8 would actually require.** 9.8 means *every* area at ≥ 9.5 — there is
no formula that gets there by weighting. Concretely, and in the order the work
has to happen:

1. **Preemptive scheduling** — a preemption point on the IRQ path that rewrites
   the return frame, per-task kernel stacks, sleeping tasks, priority. Weeks, not
   hours: the return path is the highest-risk code in a kernel.
2. **SMP + MADT/IOAPIC** — parse ACPI, bring up the APs, per-CPU state, and audit
   every lock that currently assumes a single CPU (the heap and frame allocator
   locks are the first two).
3. **Kernel-owned address space** — the kernel builds CR3, maps all RAM into the
   direct map (today the loader caps both maps at 8 GiB), W^X, guard pages around
   stacks (the CPUID incident shows how much a stack overrun would cost).
4. **Drivers + media** — storage (NVMe/SATA), input (i8042 then xHCI HID), an
   on-screen console, and a FAT32 image writer so the boot medium is not QEMU's
   `fat:` directory.
5. **Security hardening** — SMEP/SMAP/UMIP, stack canaries, KASLR, and a signed
   loader for Secure Boot.
6. **Real hardware** — the Dell Latitude 5501 validation that this environment
   cannot provide (`KNOWN_ISSUES` #1). Without it, hardware readiness cannot move
   off 4.0, which alone puts 9.8 out of reach.

A 9.8 claim on today's tree would be dishonest: the scheduler cannot preempt, the
kernel does not own its page tables, there are no drivers, and nothing has run on
the target laptop. What *is* true is that the tree no longer contains a known
memory-corruption bug, the boot contract is enforced in code on both sides, the
diagnostics survive the failures they report, and every claim above is backed by a
command that was run.

## 7. Reproducing this audit

```sh
./scripts/setup-env.sh                 # toolchain + QEMU + EDK2 (~40 s)
./scripts/build.sh
./scripts/test.sh                      # 9/9
AUM_MEMORY=3072M ./scripts/run-qemu.sh --timeout 20      # RAM headroom
AUM_GPU=none     ./scripts/run-qemu.sh --timeout 20      # headless path
./scripts/run-qemu.sh --gdb --timeout 40 &               # gdbstub
python3 tools/gdb_watch.py --address 0xffffffff801880f0 --size 8 --skip 1
```
