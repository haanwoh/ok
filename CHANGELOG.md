# CHANGELOG — AUM OS

## [0.1.0] — 2026-12-16 — "audit"

> Version labels here are release tags; the workspace crate version is `0.1.0`
> and every banner now derives from `Cargo.toml` instead of hard-coding it.

Hardening release: one critical latent bug fixed, the boot ABI made honest, and
the untrusted-input paths bounded. Full write-up: `docs/AUDIT-REPORT.md`.

### Fixed

* **Critical:** `arch::cpu` CPUID destroyed `RBX` whenever LLVM allocated it for
  the save temporary. A callee-saved register died silently, the tick counter read
  back as `0x00090F16_00090F16` and a later print took `#GP`. Boot success
  depended on code layout. Now uses `core::arch::x86_64::__cpuid`/`__cpuid_count`;
  A/B proven on one tree (fail → pass).
* **Loader:** the direct map it advertised in `BootInfo::hhdm_offset` did not
  exist in the page tables, so every kernel access through it faulted. PML4 slot
  256 now maps the same 8 GiB by sharing the identity-map tables.
* **Loader:** the kernel reservation ended on a non-page boundary (`0xa8110`),
  violating the handoff contract; the reservation and reported size are rounded.
* **Kernel:** `MemoryMapInfo::as_slice` built an unbounded slice from the loader's
  region count; `MAX_REGIONS` + `checked_slice()` now bound it.
* **Kernel:** the logger could deadlock on the failure it was reporting
  (interrupt-safe lock; lock-free fault mode; panic location printed).
* **Kernel:** handoff validation now checks region alignment, emptiness, address
  wrap, usable-region overlap (double ownership), and validates the ACPI RSDP
  signature + checksum instead of only logging that it exists.
* **Kernel:** framebuffer offsets are `usize` (`u32` wrapped for very wide modes),
  and descriptors with an overflowing span are rejected.
* **Kernel:** the frame allocator handed out physical frame 0 (the real-mode
  IVT/BDA) and the task reaper used address 0 as its "already reaped" sentinel,
  so one task stack per boot was silently leaked; `spawn` also allocated a stack
  before claiming a slot. First frame reserved, reaping keyed on task state, slot
  claimed first. Finished task stacks are now reclaimed, and the boot self-test
  proves `free frames before spawn == after reap`.
* **Kernel:** frame-allocator access is now interrupt-masked and locked (its
  comment still claimed there was no scheduler).
* **`aum-bootinfo`:** `MemoryRegion::end()` wrapped; `FramebufferInfo::is_valid`
  accepted overflowing geometry; `BootInfo::is_valid` accepted absurd sizes.

### Added

* `tools/gdb_watch.py` — QEMU-gdbstub client with `Z2` hardware watchpoints and
  `--skip`; `scripts/run-qemu.sh --gdb` to attach. This is what localised the
  CPUID bug (the watchpoint never fired on a *write*).
* `scripts/run-qemu.sh`: `AUM_GPU=none` boots headless so the no-framebuffer path
  is exercised, `AUM_MEMORY` is documented as a test axis, and `--hold N` runs a
  soak test (guest stays up N seconds past `AUM-BOOT-OK`, fails on any late fault).
* Idle heartbeat: every 5 s of tick time the kernel logs `[idle] ticks=N uptime=Ns`,
  so a stopped timer or a stall is visible instead of silent.
* Five host-side boot-contract tests (`unit/boot-contract`), bringing the suite to
  9 checks / 33 unit tests.
* `[sched] stack reclaim verified` is asserted by the boot test, so the fix above
  cannot regress silently.
* Five host tests for `tools/elf2pe` (`unit/elf2pe`): the RVA page shift,
  relocation classification and alignment arithmetic — the page shift is the bug
  class that once pointed the loader's entry point into the PE headers.

### Verified

Memory sweep 304 MiB – 3 GiB (PASS at every size), headless boot, `int3` fault
path, watchpoint attach, 60 s soak with a 100 Hz heartbeat, `scripts/test.sh` 9/9.
Below 304 MiB the firmware fails first (288 MiB exception dump, 256 MiB console
stall) — documented as an explicit support boundary (`KNOWN_ISSUES` #11).

## [0.0.4] — 2026-12-15 — "threads"

Cooperative kernel threads on top of the APIC tick.

### Added

* `kernel/src/arch/context.rs`: one assembly routine for context switching
  (callee-saved registers + stack pointer), plus a trampoline so a brand-new task
  enters through the same `ret` path as a resumed one.
* `kernel/src/sched`: task table, round-robin `yield_now`, `exit`, statistics and
  per-task stacks allocated from the frame allocator.
* Kernel self-test: three workers interleave, complete 600 work units in 606
  switches while 12 timer ticks elapse; a zero-tick or incomplete run is fatal.

### Notes

Scheduling is cooperative in this milestone: the tick counts time but does not
preempt. Preemption requires rewriting the saved interrupt frame on return and is
the next milestone.

## [0.0.3] — 2026-12-15 — "time"

The kernel now runs with interrupts enabled and keeps time.

### Added

* `kernel/src/arch/apic.rs`: xAPIC bring-up (SVR/TPR/LVT masking), APIC timer
  calibration against PIT channel 2, periodic 100 Hz tick, EOI, tick counter and
  a bounded `sleep_ticks` wait.
* `kernel/src/arch/pit.rs`: PIT channel-2 timing helper (≤50 ms chunks) used as
  the calibration reference.
* `kernel/src/arch/interrupt.rs`: auditable `sti`/`cli` policy with
  save/disable/restore semantics.
* IDT gate installation for vectors above 31; the timer shares the existing
  interrupt frame and dispatcher.
* Heap lock now disables interrupts while held and restores `RFLAGS`, closing the
  caveat recorded for milestone 2.

### Verified

`[time] observed 100 ticks in ~1 s`, no faults with interrupts enabled, 7/7
regression tests.

## [0.0.2] — 2026-12-15 — "memory"

Physical memory management and a working kernel heap.

### Added

* `libraries/mem` (`aum-mem`): bitmap frame allocator with `used` + `owned`
  bitmaps, first-fit allocation, contiguous runs, double-free detection, and a
  first-fit heap with address-ordered coalescing. 23 host unit tests.
* `kernel/src/mem`: boot-time translation of the firmware map into allocator
  calls (default-reserve, then release exactly `Usable` regions), explicit
  reservations for kernel image / `BootInfo` / framebuffer, a 1024-frame
  self-test, and `kheap` as the `#[global_allocator]`.
* `Box`, `Vec` and `String` now work inside the kernel; the boot log proves it.
* `_Unwind_Resume` / `_Unwind_Backtrace` stubs in `libraries/support` (the
  prebuilt `alloc` archive references them even with `panic = "abort"`).
* `scripts/test.sh` gains `unit/mem-allocator` and asserts the new serial
  markers; marker matching switched to fixed-string grep (`[mem]` was being read
  as a character class).

### Changed

* Boot milestone line now reports the allocator and heap as online.
* Documentation updated: maturity table, decisions, known issues, next actions.

## [0.0.1] — 2026-12-15 — "first light"

Boot chain verified end to end in QEMU + EDK2. First milestone where the kernel
is a real kernel and the screen shows AUM's own graphics.

### Added

* `boot/uefi-loader`: UEFI application that reads the firmware memory map and
  GOP information, loads the kernel ELF from the ESP, copies segments to their
  physical addresses, zeroes `.bss`, builds identity + higher-half page tables,
  fills `BootInfo`, calls `ExitBootServices` and jumps to the kernel entry with
  the Win64 calling convention.
* `boot/bootinfo`: versioned `#[repr(C)]` boot ABI (magic-checked, size-checked).
* `kernel`: freestanding x86-64 kernel at `0xffffffff80100000` with COM1 serial
  console, `kprintln!` logging, FPU/SSE initialisation, GDT + TSS with IST1,
  IDT for vectors 0–31 with 32 `#[unsafe(naked)]` stubs, exception dispatcher
  with register dumps, `int3` self-test, memory-map report, panic handler.
* `kernel/src/fb.rs`: software rasteriser on the GOP framebuffer — anti-aliased
  discs and annuli from a distance field, alpha blending, integer square root.
* `kernel/src/splash.rs`: the AUM boot mark (aperture ring, accent dot, halo,
  progress hairline) with a small design-token module.
* `libraries/support`: `memcpy`/`memset`/`memmove`/`strlen`/`memcmp` and
  `rust_eh_personality`, written in Rust, compiled with `rustc --emit=obj`.
* `tools/elf2pe`: deterministic ELF64 → PE32+ converter (sections, NOBITS
  `.bss`, `IMAGE_REL_BASED_DIR64` relocations, header page reservation).
* `scripts/{setup-env,build,run-qemu,test}.sh`: reproducible environment,
  build, headless boot harness and a six-test regression suite.
* `tools/{qemu_monitor,ppm2png,qemu_type}.py`, `tools/qemu-compat/*`: host-side
  tooling (HMP client, PNG encoder, keystroke injection, glibc shim).
* Documentation set: `PROJECT_STATE`, `CURRENT_STATUS`, `NEXT_ACTIONS`,
  `DECISIONS` (8 ADRs), `KNOWN_ISSUES`, `TEST_RESULTS`, `BUILD_INSTRUCTIONS`,
  `HARDWARE_COMPATIBILITY`, `SECURITY_NOTES`, `hardware/inventory/*`.

### Fixed

* UEFI entry points must use `extern "efiapi"`; `extern "C"` corrupted the system
  table pointer and made the loader hang silently inside firmware.
* PE image base now leaves one page for headers; section RVAs had been shifted by
  0x1000, causing a `#GP` at `efi_main+4`.
* GDT descriptors now carry a real limit and flags (a `#GP` on segment reload was
  the symptom of limit 0).
* `isr_common` no longer reloads `rsp` with the IST top, which had been
  overwriting the hardware interrupt frame (bogus vector 268640280).
* Boot-mark rasteriser unit mix-up (mark drawn 16× too small) and halo banding.

### Verified

`scripts/test.sh`: 6/6 (build, manifest, kernel ELF entry, PE headers, boot
serial markers, screenshot). Evidence in `TEST_RESULTS.md`.
