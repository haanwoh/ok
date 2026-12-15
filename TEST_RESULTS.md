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
accent dot, halo, progress hairline).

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

## How to reproduce a run

```bash
export PATH=$HOME/.local/rust/prefix/bin:$PATH
scripts/setup-env.sh        # once
scripts/test.sh             # build + structural + boot + screenshot
cat build/test-results.log  # machine-readable summary
```
