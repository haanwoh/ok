# SECURITY_NOTES — AUM OS

## Threat model (current, honest)

AUM OS is a single-address-space, ring-0-only system today. There is no
userspace, so there is no isolation boundary yet: "security" currently means not
bricking the machine and not lying about capabilities.

| Area | State | Notes |
|---|---|---|
| Privilege separation | none | kernel == whole system (P11 adds userspace with capabilities) |
| Paging protection | minimal | loader maps everything present+writable; no W^X, no NX use |
| Stack protection | IST stacks | exceptions survive a corrupt kernel stack |
| Memory safety | Rust + audited `unsafe` | `unsafe` confined to `arch/`, MMIO and the loader's firmware calls |
| Secure Boot | unsupported | image unsigned; requires the user to turn Secure Boot off (their decision) |
| Firmware modification | never | AUM OS does not write flash, NVRAM entries, or partitions |
| Secret handling | none yet | no credentials are stored; logs contain no identifiers |

## Guidance for the target laptop

* **First boot must be from a removable USB stick** with a user-selected boot
  device. AUM OS never installs itself, never edits the existing bootloader, and
  never repartitions a disk without explicit approval.
* Disabling Secure Boot (or leaving it enabled and failing to boot) is a user
  action with consequences for the machine's other OSes; it is documented, not
  automated.
* Nothing in the build or the image collects telemetry, and the test harness
  runs entirely offline (`-net none`).

## Data hygiene in this repository

* No serial numbers, UUIDs, MAC addresses, machine IDs, passwords or personal
  files are recorded in logs, documentation or test artifacts.
* `hardware/inventory/` records only model-level facts (`hardware-report.md`
  explains which fields were deliberately omitted).
* Serial logs capture the kernel's own output only; firmware output is not
  persisted into the repository.

## Open security questions (tracked, not solved)

1. W^X and NX enforcement once the kernel owns paging (P5b).
2. SMEP/SMAP on real CPUs — currently reported false in this VM; must be
   enabled when available.
3. Userspace isolation model: capability-based syscalls, no ambient authority.
4. Signed releases + a Secure Boot shim path so Secure Boot can stay enabled.
5. NVMe/USB DMA: IOMMU (VT-d) use is a long-term requirement for driver safety.
6. Firmware bug surface: Dell/Insyde UEFI behaviour must be treated as untrusted
   input (the loader already validates every table it reads).
