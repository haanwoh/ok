# CHANGELOG — AUM OS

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
