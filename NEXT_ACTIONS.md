# NEXT_ACTIONS — AUM OS

Ordered, small, verifiable steps. Each entry states the finish criterion so
"done" cannot be faked.

## 1. P5a — physical memory manager — **done 2026-12-15**

Verified: `[mem] pmm: … 965 MiB free`, 1024-frame self-test, 13 host unit tests.

* Consume `BootInfo.memory_map` in the kernel; classify `Usable` vs everything
  else; never hand out firmware/kernel/IST/stack/framebuffer ranges.
* Bitmap allocator over 4 KiB frames, packed into a `FrameAllocator` struct.
* **Finish criterion:** kernel prints `pmm: N frames free, M reserved` derived
  from the real map, and a kernel self-test allocates/frees 1024 frames,
  verifying no overlap with reserved ranges and that double-free is caught.

## 2. P5b — direct map + kernel heap — **heap done, direct map pending**

Heap verified (`Box`/`Vec`/`String` in kernel, self-test, 10 host unit tests).
Still open: kernel-owned CR3 and the full physical direct map.


* Map all physical memory at `HHDM_BASE` in the kernel's own page tables (the
  loader currently provides a 8 GiB identity map plus a 16 MiB kernel window).
* Build a `linked_list_allocator`-style heap; register `#[global_allocator]`.
* **Finish criterion:** `Vec`/`Box`/`String` work in the kernel, a 10 MiB
  allocation succeeds, and a `no_std` unit test verifies coalescing.

## 3. P6 — APIC, timer, and interrupts enabled — **next**

* Mask the 8259 PIC, initialise the local APIC via the MADT/MADT2 entry
  (parse RSDP → XSDT/RSDT → MADT; the loader already passes the RSDP).
* Program the LVT timer at 100 Hz; install vectors 32+; `sti`.
* **Finish criterion:** serial log shows monotonically increasing ticks over
  5 s, wakeup latency bounded, and no triple fault with interrupts enabled.

## 4. P7 — scheduler

* Kernel threads with context switch in assembly, round-robin, idle thread.
* **Finish criterion:** two kernel threads alternate, each printing its id, and
  the tick counter keeps advancing (no starvation).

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
