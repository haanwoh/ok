# HARDWARE_COMPATIBILITY — AUM OS

Legend: **✅ verified** (tested, evidence recorded) · **🟡 expected** (designed
for, untested) · **⬜ planned** · **❌ unsupported**.

> **Read this first.** No AUM OS code has ever run on physical hardware. Every
> ✅ below refers to QEMU + EDK2 (or a virtual device), never to a Dell Latitude
> 5501. The target column documents what the design assumes; it is an
> engineering baseline, not a measured result.

## Boot path

| Component | QEMU/EDK2 | Dell 5501 (expected) | Notes |
|---|---|---|---|
| UEFI firmware | ✅ EDK2 OVMF | 🟡 Dell Insyde UEFI, Secure Boot **off** for now | Secure Boot would reject an unsigned image (KNOWN_ISSUES #6) |
| ESP layout | ✅ `\EFI\BOOT\BOOTX64.EFI` | 🟡 same path on a FAT32 ESP | Removable-path fallback works without NVRAM entries |
| GOP framebuffer | ✅ 1280×800, BGR, stride 5120 | 🟡 UHD 620/630, mode chosen by firmware | Kernel reads pixel format, does not assume 32-bpp RGB |
| Memory map | ✅ 100 regions / 4896 B, bounded + alignment/overlap checked | 🟡 Dell maps include reserved MMIO holes | Kernel rejects absurd counts, wrapping/unaligned regions and overlapping `Usable` ranges |
| RSDP/ACPI | ✅ signature + checksum validated (rev 2, 36 B) | 🟡 expected | Kernel verifies the ACPI checksum before trusting the table address |
| Direct map | ✅ 8 GiB at `0xFFFF_8000_0000_0000`, verified at boot | 🟡 expected | Loader builds it; kernel proves `phys + offset` resolves |
| Minimum RAM | ✅ 304 MiB – 3 GiB swept | 🟡 Dell has ≥ 8 GiB | Below 304 MiB EDK2/OVMF fails first (KNOWN_ISSUES #11) |
| ExitBootServices | ✅ works | 🟡 Dell firmware may require retrying with a fresh map | Loader already re-reads the map if the call fails |

## CPU

| Feature | QEMU | Dell 5501 | Notes |
|---|---|---|---|
| Long mode / SSE2 | ✅ | ✅ (8th/9th-gen Core) | Kernel enables FPU/SSE (CR0.EM=0, MP=1, CR4.OSFXSR) |
| `int3` exception round-trip | ✅ | 🟡 | IST1 + iretq path |
| APIC / TSC | ✅ detected (`apic=true`, `tsc=true`) | 🟡 | Not initialised yet |
| NX / SMEP / SMAP / PCID | ❌ reported false in this VM | 🟡 present on real CPU | Kernel reports what CPUID says; enabling comes with paging work |
| AVX2 | 🟡 not used | 🟡 present | Requires XSAVE setup; optional for the desktop |

## Graphics

| Component | State | Notes |
|---|---|---|
| GOP linear framebuffer | ✅ (QEMU stdvga) | Software rasteriser, anti-aliased distance fields |
| Intel UHD 620/630 modeset | ⬜ | Future: firmware framebuffer first, native modeset later |
| NVIDIA MX150 | ⬜ | Explicitly **not** required; desktop must be usable without it (ADR-0006) |
| Hardware acceleration | ❌ | None; all rendering is CPU-side |

## Storage / input / network

| Device | State | Plan |
|---|---|---|
| NVMe SSD (Dell) | ⬜ | PCIe enumeration → NVMe admin/IO queues → AUMFS |
| PS/2 + USB HID keyboard (Dell laptop keyboard) | ⬜ | PS/2 first (i8042), then xHCI HID |
| Trackpad (I2C HID) | ⬜ | Requires ACPI I2C + HID-over-I2C; far future |
| Intel AX200/9560 Wi-Fi | ⬜ | Firmware loading required; honest expectation: late milestone |
| Ethernet | ⬜ | SKU dependent |

## Power / thermal

⬜ Not addressed. No battery, thermal or fan control. A real laptop boot from USB
must not assume power management exists.

## What "supported" will mean

A hardware row may only be upgraded from 🟡/⬜ to ✅ when `TEST_RESULTS.md` contains
a physical-hardware entry with the machine identified (`dmidecode`-style output
captured by AUM itself, serials redacted), the exact build hash, and the observed
log/screenshot.
