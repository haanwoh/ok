# NEXT_ACTIONS — AUM OS

Ordered, small, verifiable steps. Each entry states the finish criterion so
"done" cannot be faked.

## 0. Audit follow-ups (2026-12-16) — **all closed**

The audit (`docs/AUDIT-REPORT.md`) produced five critical/hardening fixes; each
one is committed with its own evidence. What remains from it is *milestone* work,
not repairs: preemption, SMP/MADT, a kernel-owned CR3, drivers, and real-hardware
validation — see the scorecard in §6 of the report for the effort attached to
each. Two items are deliberately not attempted here because the environment
cannot supply them:

* real Dell Latitude 5501 validation (no physical machine — `KNOWN_ISSUES` #1);
* CI (needs a runner with KVM; the suite is fully scripted and ready for one).

## 1. P5a — physical memory manager — **done 2026-12-15**

Verified: `[mem] pmm: … 965 MiB free`, 1024-frame self-test, 13 host unit tests.

* Consume `BootInfo.memory_map` in the kernel; classify `Usable` vs everything
  else; never hand out firmware/kernel/IST/stack/framebuffer ranges.
* Bitmap allocator over 4 KiB frames, packed into a `FrameAllocator` struct.
* **Finish criterion:** kernel prints `pmm: N frames free, M reserved` derived
  from the real map, and a kernel self-test allocates/frees 1024 frames,
  verifying no overlap with reserved ranges and that double-free is caught.

## 2. P5b — direct map + kernel heap — **heap done, loader direct map done, kernel-owned CR3 pending**

Heap verified (`Box`/`Vec`/`String` in kernel, self-test, 10 host unit tests).
Still open: kernel-owned CR3 and the full physical direct map.


* Map all physical memory at `HHDM_BASE` in the kernel's own page tables. The
  loader now provides an 8 GiB identity map, a matching 8 GiB direct map (audit
  C2) and a 16 MiB kernel window; the kernel still has to take ownership of CR3.
* Build a `linked_list_allocator`-style heap; register `#[global_allocator]`.
* **Finish criterion:** `Vec`/`Box`/`String` work in the kernel, a 10 MiB
  allocation succeeds, and a `no_std` unit test verifies coalescing.

## 3. P6 — APIC, timer, and interrupts enabled — **done 2026-12-15**

Verified: 8259 masked, xAPIC enabled at `0xFEE0_0000`, timer calibrated
(62,593,800 ticks/s), 100 Hz periodic tick, 100 ticks observed in ~1 s, heap lock
is interrupt-safe.

Follow-ups (not done): parse the MADT for the real APIC base/IOAPIC instead of
assuming `0xFEE0_0000`; enable the IOAPIC; x2APIC/TSC-deadline where available.

## 4. P7 — scheduler — **cooperative done 2026-12-15, preemption next**

Verified: 3 workers, 606 switches, 600 work units, 12 ticks elapsed during the
run, per-task 16 KiB stacks from the frame allocator.

Remaining for preemption: rewrite `rip`/`rsp`/`cs`/`ss` in the timer's saved frame
to resume the next task, reap finished stacks, and add a blocking primitive
(`sleep(ticks)`) so tasks need not spin.

## 5. Boot media builder

* `scripts/make-image.sh`: FAT32 ESP image (own FAT writer in Rust — `mtools` is
  unavailable) + ISO (El Torito) variant, both reproducible byte-for-byte.
* **Finish criterion:** `dd` the image to a USB stick and boot it in QEMU as a
  raw disk (not `-drive fat:`) with identical serial markers.

## 6. Dell validation (needs user action)

* Requires the user to be at the laptop with a USB stick. No BIOS, Secure Boot,
  boot-order or partition changes are performed by AUM OS itself.
* **Finish criterion:** `TEST_RESULTS.md` gains a "physical Dell Latitude 5501"
  section with a photographed screen and serial output from the machine.

## Backlog (later milestones)

* PCIe enumeration, NVMe driver + AUMFS, USB HID keyboard, Intel GOP → modeset
  (i915-style) or retain the firmware framebuffer, compositor + shell, syscall
  layer with capabilities, SDK, networking (Intel AX200 is realistic; the MX150
  is optional and not required for the desktop).

## Engineering hygiene tasks

* Split `kernel/src/lib.rs` milestones into separate modules as features grow.
* Add a `cargo xtask` for build orchestration (replacing the shell scripts) once
  a Cargo-native flow is possible for the freestanding link step.
* Property tests for `tools/elf2pe` (relocation correctness on random layouts).
