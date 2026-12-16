# KNOWN_ISSUES — AUM OS

Severity: **S1** blocks milestones · **S2** significant limitation · **S3** cosmetic
or tooling.

## Open

| # | Sev | Issue | Impact | Plan |
|---|---|---|---|---|
| 1 | S1 | No physical Dell 5501 available; sandbox is a KVM guest without DMI/EFI variables | Real-hardware behaviour unverified: Dell GOP modes, Secure Boot, MX150 power, NVMe, keyboard | P0 remainder; requires the user at the machine (`NEXT_ACTIONS.md` §6) |
| 2 | S3 | Timer and local APIC are online (milestone 3), but there is no IOAPIC/MADT driver | Legacy PIC is masked, not routed through; external interrupts unused | MADT parsing with SMP |
| 3 | S2 | Loader page tables are a fixed 8 GiB identity map + matching 8 GiB direct map + 16 MiB kernel window | Physical memory above 8 GiB is unreachable; the kernel cannot create mappings of its own | P5b: kernel builds its own CR3 with a full direct map (audit C2 fixed the missing map itself) |
| 4 | S3 | Heap lock relies on a single static to hold saved `RFLAGS` | Sound only on one CPU with interrupts off across the section (true today) | Replace with per-CPU state when SMP lands |
| 5 | S2 | Boot image is a directory tree (`build/esp`), not a writable FAT image | Cannot yet produce USB media outside QEMU's `fat:` driver | `scripts/make-image.sh` (own FAT32 writer) |
| 6 | S2 | Secure Boot is not supported (image unsigned, no shim) | Requires disabling Secure Boot on the target, which is a user decision | Documented in `SECURITY_NOTES.md`; signing shim is future work |
| 7 | S3 | `-smp 2` but only the BSP runs; AP bring-up absent | Second core idle | SMP milestone |
| 7b | S2 | Scheduling is cooperative: the timer counts but does not preempt | A task that never yields stalls the system | Preemption (rewrite the saved frame), next milestone |
| 7c | S3 | ~~Finished task stacks are not yet returned to the allocator~~ — **fixed 2026-12-16**: `sched::reap()` releases them after the switch and the boot self-test proves the free-frame count returns to its pre-spawn value | — | Closed |
| 8 | S3 | Panic path prints to COM1 only; no on-screen panic | A panic on a machine without serial is invisible | Add framebuffer panic console at P8 |
| 9 | S3 | QEMU in this environment needs a glibc shim + rewritten ELF versions | Tooling-only friction | `scripts/setup-env.sh` handles it; disappears on a normal host |
| 10 | S3 | ~~`tools/elf2pe` has no unit tests~~ — **fixed 2026-12-16**: 5 host tests cover the RVA page shift, relocation classification and alignment (`unit/elf2pe`) | — | Closed |
| 11 | S2 | Minimum supported RAM is 304 MiB; below that EDK2/OVMF fails first (288 MiB: firmware exception dump; 256 MiB: firmware stalls inside `ConOut->OutputString`, RIP in OVMF) | The boot chain is unusable on very small VMs; the failure is *outside* our code and is therefore not fixable here | Documented support boundary; memory sweep 304 MiB – 3 GiB passes (`docs/AUDIT-REPORT.md` §5) |
| 12 | S3 | No CI: the regression suite is manual | A regression is caught at commit time only if a human remembers to run it | Add a CI runner with QEMU/KVM (backlog) |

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
| 20 | `CPUID` destroyed `RBX` when LLVM allocated it for the save temporary — boot depended on code layout, `TICKS` read as `0x00090F16_00090F16` and a later print took `#GP` | `core::arch::x86_64::__cpuid`/`__cpuid_count`; A/B proved on one tree (audit C1) |
| 21 | Loader advertised a direct map that the page tables never built; the first kernel access through it faulted | PML4 slot 256 shares the identity-map tables; kernel verifies the offset at boot (audit C2) |
| 22 | Kernel built a slice from the loader's region count unvalidated (`2^64` regions walked off mapped memory) | `MAX_REGIONS`, `checked_slice()`, kernel refuses absurd counts (audit C3) |
| 23 | Logger could deadlock on the very failure it was reporting | Interrupts masked across the lock + lock-free fault mode in panic/exception paths (audit C4) |
| 24 | Handoff contained a non-page-aligned `KernelImage` region (length `0xa8110`) | Loader rounds the reservation; kernel now rejects unaligned regions (audit C5) |
| 26 | The frame allocator handed out **physical frame 0** as a task stack, and the reaper used `stack_base != 0` as its "already reaped" sentinel — so that stack was silently never reclaimed | First frame is reserved at bring-up; `State::Finished` alone decides reaping (no address sentinel); boot self-test asserts `free frames before spawn == after reap` |
| 27 | `sched::spawn` allocated a 16 KiB stack and *then* looked for a free slot, leaking the stack when the table was full | Slot claimed first, stack allocated second |
| 28 | Frame allocator access was unlocked and documented as "there is no scheduler yet" (there was) | Interrupt-masked spin lock with saved-flag restore, matching the heap |
| 25 | RSDP was reported "present" without any validation; framebuffer span and region endpoints were unbounded | Signature/checksum validation, bounded spans, `checked_end`, overlap and alignment checks (audit H1–H8) |
