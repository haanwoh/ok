# KNOWN_ISSUES — AUM OS

Severity: **S1** blocks milestones · **S2** significant limitation · **S3** cosmetic
or tooling.

## Open

| # | Sev | Issue | Impact | Plan |
|---|---|---|---|---|
| 1 | S1 | No physical Dell 5501 available; sandbox is a KVM guest without DMI/EFI variables | Real-hardware behaviour unverified: Dell GOP modes, Secure Boot, MX150 power, NVMe, keyboard | P0 remainder; requires the user at the machine (`NEXT_ACTIONS.md` §6) |
| 2 | S2 | Interrupts are disabled after boot; no timer/APIC yet | Kernel cannot preempt or sleep; idle loop is a `hlt` spin | P6 (APIC + LVT timer) |
| 3 | S2 | Loader page tables are a fixed 8 GiB identity map + 16 MiB kernel window | No direct map above 8 GiB (machine may have more RAM); kernel cannot create mappings | P5b: kernel builds its own CR3 with a full direct map |
| 4 | S3 | Heap lock relies on a single static to hold saved `RFLAGS` | Sound only on one CPU with interrupts off across the section (true today) | Replace with per-CPU state when SMP lands |
| 5 | S2 | Boot image is a directory tree (`build/esp`), not a writable FAT image | Cannot yet produce USB media outside QEMU's `fat:` driver | `scripts/make-image.sh` (own FAT32 writer) |
| 6 | S2 | Secure Boot is not supported (image unsigned, no shim) | Requires disabling Secure Boot on the target, which is a user decision | Documented in `SECURITY_NOTES.md`; signing shim is future work |
| 7 | S3 | `-smp 2` but only the BSP runs; AP bring-up absent | Second core idle | SMP milestone |
| 7b | S2 | Scheduling is cooperative: the timer counts but does not preempt | A task that never yields stalls the system | Preemption (rewrite the saved frame), next milestone |
| 7c | S3 | Finished task stacks are not yet returned to the allocator | 16 KiB leaked per finished task (bounded by `MAX_TASKS = 8`) | Reap on idle switch |
| 8 | S3 | Panic path prints to COM1 only; no on-screen panic | A panic on a machine without serial is invisible | Add framebuffer panic console at P8 |
| 9 | S3 | QEMU in this environment needs a glibc shim + rewritten ELF versions | Tooling-only friction | `scripts/setup-env.sh` handles it; disappears on a normal host |
| 10 | S3 | `tools/elf2pe` has no unit tests yet | Regressions caught by structural audit only | Backlog: property tests |

## Closed (kept for the regression mindset)

| # | Issue | Fix |
|---|---|---|
| 11 | Loader `efi_main` declared `extern "C"` → garbage system table, silent hang | `extern "efiapi"` everywhere firmware is called (ADR/commit) |
| 12 | PE section RVAs shifted by 0x1000 → `#GP` at `efi_main+4` | Reserve a header page in the linker script; `pe_base`/`rva_of` in elf2pe |
| 13 | GDT descriptors had no limit → `#GP` after `lgdt` | Emit limit, limit-high nibble, access and flags correctly |
| 14 | `isr_common` reloaded `rsp` with the IST top, overwriting the hardware frame → bogus vector, `#GP` after `iretq` | Remove the reload; align instead (ADR-0005) |
| 15 | Splash mark 16× too small | Distance field units (1/256 px) mistaken for 1/16 px |
| 16 | `free()` could release firmware-reserved frames | Two-bitmap design (`used` + `owned`) |
| 17 | Partial frames at region edges became allocatable | Inward rounding when releasing, outward when reserving |
| 18 | Heap payload misaligned at 64 B | Operator precedence bug, now covered by an alignment test |
| 19 | Heap lock did not save/restore `RFLAGS` | Fixed in the same change that enabled interrupts (ADR-0011) |
