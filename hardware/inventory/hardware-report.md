# Hardware inventory — report

_Generated: 2026-12-15. Scope: (A) the machine AUM OS is being developed on,
(B) the machine AUM OS targets (Dell Latitude 5501)._

## A. Development machine (measured)

This is a **virtual machine**, not a Dell laptop. It is therefore useful for
toolchain facts and useless for target-hardware facts.

| Field | Value | Source |
|---|---|---|
| Virtualisation | KVM guest (Debian 12 bookworm) | `/proc/cpuinfo` hypervisor flag, kernel 6.1.158 |
| CPU | Intel(R) Xeon(R) Processor @ 2.60 GHz, 2 vCPU | `/proc/cpuinfo` |
| RAM | 4,034,452 kB total (~3.85 GiB) | `/proc/meminfo` |
| Block devices | `vda` (virtio, root), loop0–7 | `/sys/block` |
| PCI | none exposed (`pci=off` on the kernel command line) | `/proc/cmdline`, `/sys/bus/pci/devices` empty |
| Firmware interface | ACPI only; **no EFI runtime/sysfs**, no DMI/SMBIOS access | `/sys/firmware` contains `acpi`, `memmap` only |
| Display | none (headless); QEMU `-vga std` provides the guest framebuffer | QEMU invocation |
| Network | none for OS tests (`-net none`); sandbox egress via virtio | `/proc/cmdline` |

Consequences, stated plainly:

* **Real-hardware validation is impossible here.** No DMI table means no
  machine identification; no EFI variables means no Secure Boot investigation;
  no PCI means no GPU/NVMe/Wi-Fi enumeration.
* Everything in `HARDWARE_COMPATIBILITY.md` marked 🟡 is a *design assumption*
  about the Dell, not an observation.

### Commands used (reproducible)

```bash
grep -m1 "model name" /proc/cpuinfo; grep -c ^processor /proc/cpuinfo
head -3 /proc/meminfo
ls /sys/bus/pci/devices        # empty
ls /sys/block                  # vda, loop0..7
ls /sys/firmware               # acpi, memmap
cat /proc/cmdline
```

Raw output is preserved in `hardware/inventory/raw/` (see the files listed
there), with nothing machine-identifying.

## B. Target machine (documented baseline, unverified)

Dell Latitude 5501, a 15.6" business laptop (2019). The following is the
**engineering baseline** the OS is designed against; it must be replaced by
measured data from the actual machine before any compatibility claim is made.

| Field | Baseline | Confidence |
|---|---|---|
| CPU | Intel 8th/9th-gen Core (e.g. i5-8265U/i7-8665U, 4C/8T, up to 4.8 GHz) | high (product family) |
| Chipset | Intel Cannon Lake/Whiskey Lake PCH (300 series) | high |
| iGPU | Intel UHD Graphics 620 (Whiskey Lake) | high |
| dGPU | NVIDIA GeForce MX150, 2 GB GDDR5 | medium (SKU dependent) |
| RAM | DDR4-2666 SO-DIMM, 1–2 slots, 8–32 GiB | medium |
| Storage | NVMe SSD, PCIe 3.0 x4, 128–512 GB | medium |
| Display | 1920×1080 IPS, eDP | medium |
| Firmware | Dell UEFI (Insyde core), TPM 2.0, Secure Boot capable | high |
| Wireless | Intel Wireless-AC 9560 or Wi-Fi 6 AX200 | medium (SKU) |
| Battery | 3-cell 42/68 Wh, Dell 90 W USB-C/barrel PSU | low |

### Why it is not verified

No physical access in this environment. `NEXT_ACTIONS.md` §6 defines the
procedure: boot from a USB stick prepared by the user, capture AUM's own
inventory output, redact serials/UUIDs, then update these files.

## Mandatory redactions

Never published: serial numbers (system, battery, SSD), UUIDs, MAC addresses,
service tags, product keys, Wi-Fi credentials, personal files. The JSON files in
this directory therefore contain **model-level facts only**.

## Sources

* Measured: `proc`/`sys` files listed above (this session).
* Target baseline: Dell Latitude 5501 product documentation and public spec
  sheets (vendor pages), plus the fact that 2019 Latitude 5000-series machines
  use the platform components listed. Where a component is SKU dependent it is
  marked medium/low confidence rather than asserted.
