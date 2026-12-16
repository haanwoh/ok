//! Boot handoff validation.
//!
//! The kernel trusts nothing it did not verify: the BootInfo structure is
//! magic-checked, size-checked, and the memory map is sanity-checked before any
//! subsystem consumes it.

use crate::{fb, kprintln};
use aum_bootinfo::{
    BootInfo, FramebufferInfo, MemoryRegion, MemoryMapInfo, RegionKind, HHDM_BASE, MAX_REGIONS,
};

/// Outcome of the handoff validation.
///
/// The memory-map slice is borrowed from `BootInfo` for the lifetime of the
/// system: the loader places both in reserved memory that no allocator will ever
/// hand out (see `kernel/src/mem/mod.rs`).
pub struct Handoff {
    pub framebuffer: FramebufferInfo,
    pub usable_bytes: u64,
    pub largest_usable: u64,
    pub region_count: u64,
    pub rsdp: u64,
    /// Validated memory map, ready for the frame allocator.
    pub regions: &'static [MemoryRegion],
    /// Physical range of the kernel image (must never be allocated).
    pub kernel_phys: u64,
    pub kernel_size: u64,
    /// Location and size of the `BootInfo` block itself.
    pub bootinfo_addr: u64,
    pub bootinfo_size: u64,
}

fn fatal(message: &str) -> ! {
    kprintln!("[boot] FATAL: {message}");
    crate::klog::flush();
    crate::arch::cpu::park();
}

/// Validate the loader handoff and report it. Returns the parsed description or
/// halts the machine with a diagnostic.
///
/// # Safety
/// `raw` must be the pointer the loader passed in `RDI` and must remain valid.
pub unsafe fn validate(raw: *const BootInfo) -> Handoff {
    if raw.is_null() {
        fatal("null BootInfo pointer");
    }
    // SAFETY: loader guarantees a mapped, initialised BootInfo at this address.
    let info = unsafe { &*raw };
    if info.magic != aum_bootinfo::BOOTINFO_MAGIC {
        kprintln!("[boot] FATAL: bad BootInfo magic {:#x}", info.magic);
        crate::klog::flush();
        crate::arch::cpu::park();
    }
    if !info.is_valid() {
        fatal("unsupported boot ABI version/size");
    }

    kprintln!("[boot] handoff accepted: ABI v{} ({} bytes)", info.version, info.size);
    kprintln!(
        "[boot] kernel image: phys {:#x}, {} KiB, virt base {:#x}",
        info.kernel_phys_base,
        info.kernel_size / 1024,
        aum_bootinfo::KERNEL_VIRT_BASE
    );
    // The offset is a promise: `virt = phys + hhdm_offset` must work for every
    // physical address the loader reported. Check it against the handoff block
    // itself, which is mapped both ways during early boot.
    if info.hhdm_offset != HHDM_BASE {
        kprintln!(
            "[boot] WARNING: unexpected direct-map offset {:#x} (expected {:#x})",
            info.hhdm_offset,
            HHDM_BASE
        );
    }
    match verify_direct_map(raw, info.hhdm_offset) {
        true => kprintln!(
            "[boot] direct map verified: phys 0x{:x} readable through offset {:#x}",
            raw as u64,
            info.hhdm_offset
        ),
        false => kprintln!("[boot] WARNING: direct map is not usable; physical accesses limited to identity map"),
    }
    if info.rsdp != 0 {
        match validate_rsdp(info.rsdp, info.hhdm_offset) {
            Some((revision, length)) => kprintln!(
                "[boot] ACPI RSDP at {:#x}: signature and checksum valid (rev {}, {} bytes)",
                info.rsdp, revision, length
            ),
            None => kprintln!(
                "[boot] WARNING: ACPI RSDP at {:#x} failed signature/checksum validation; ACPI disabled",
                info.rsdp
            ),
        }
    } else {
        kprintln!("[boot] ACPI RSDP: not provided by firmware");
    }
    kprintln!("[boot] loader stack top: {:#x}, tsc at entry: {}", info.stack_top, info.tsc_at_entry);

    let regions = parse_memory_map(&info.memory_map);

    let mut usable_bytes = 0u64;
    let mut largest_usable = 0u64;
    for region in regions {
        if region.kind == RegionKind::Usable as u32 {
            usable_bytes = usable_bytes.saturating_add(region.len);
            largest_usable = largest_usable.max(region.len);
        }
    }
    check_usable_overlap(regions);
    kprintln!(
        "[boot] memory map: {} regions, {} MiB usable, largest block {} MiB",
        regions.len(),
        usable_bytes / (1024 * 1024),
        largest_usable / (1024 * 1024)
    );
    for region in regions.iter().take(24) {
        kprintln!(
            "[boot]   {:#012x}-{:#012x} {:>8} KiB  {}",
            region.phys,
            region.end(),
            region.len / 1024,
            region_kind_name(region.kind)
        );
    }
    if regions.len() > 24 {
        kprintln!("[boot]   ... {} more regions", regions.len() - 24);
    }

    let framebuffer = info.framebuffer;
    if framebuffer.is_valid() {
        // `is_valid` already bounds the span; assert the reasoning here so a
        // future descriptor change cannot silently reach the painter.
        let span = framebuffer.byte_span().unwrap_or(0);
        if span == 0 {
            fatal("framebuffer descriptor has no usable span");
        }
        kprintln!(
            "[boot] framebuffer: {:#x} {}x{} stride {} {} bpp, format {}",
            framebuffer.address,
            framebuffer.width,
            framebuffer.height,
            framebuffer.stride,
            framebuffer.bpp,
            fb::describe(&framebuffer)
        );
    } else {
        kprintln!("[boot] framebuffer: not available (headless boot)");
    }

    Handoff {
        framebuffer,
        usable_bytes,
        largest_usable,
        region_count: regions.len() as u64,
        rsdp: info.rsdp,
        // SAFETY: the loader promises the region array outlives the kernel's
        // boot phase; it lives in reserved memory that is never freed.
        regions: unsafe { core::slice::from_raw_parts(regions.as_ptr(), regions.len()) },
        kernel_phys: info.kernel_phys_base,
        kernel_size: info.kernel_size,
        bootinfo_addr: raw as u64,
        bootinfo_size: info.size as u64,
    }
}

/// Borrow the loader's region array after bounding every field that comes from
/// untrusted boot state.
fn parse_memory_map(map: &MemoryMapInfo) -> &'static [MemoryRegion] {
    if map.regions == 0 || map.count == 0 {
        fatal("empty memory map");
    }
    if map.count > MAX_REGIONS {
        kprintln!(
            "[boot] FATAL: memory map claims {} regions (limit {})",
            map.count,
            MAX_REGIONS
        );
        fatal("absurd region count in boot handoff");
    }
    // SAFETY: the loader promises the array at `regions` stays mapped; the count
    // and pointer were just bounded and alignment-checked.
    let Some(regions) = (unsafe { map.checked_slice() }) else {
        fatal("memory map pointer/count pair is not usable");
    };
    for region in regions {
        if region.len == 0 {
            fatal("zero-length memory region");
        }
        if region.checked_end().is_none() {
            fatal("memory region end address wraps the address space");
        }
        if !region.is_page_aligned() {
            kprintln!(
                "[boot] FATAL: region {:#x}+{:#x} is not 4 KiB aligned",
                region.phys,
                region.len
            );
            fatal("unaligned memory region");
        }
    }
    regions
}

/// Two usable regions that overlap would be handed to the frame allocator twice,
/// i.e. the same physical frame could be owned by two different allocations.
fn check_usable_overlap(regions: &[MemoryRegion]) {
    let usable = RegionKind::Usable as u32;
    let mut overlaps = 0u32;
    for (i, a) in regions.iter().enumerate() {
        if a.kind != usable {
            continue;
        }
        for b in &regions[i + 1..] {
            if b.kind != usable {
                continue;
            }
            let disjoint = a.end() <= b.phys || b.end() <= a.phys;
            if !disjoint {
                kprintln!(
                    "[boot] FATAL: usable regions overlap: {:#x}+{:#x} and {:#x}+{:#x}",
                    a.phys,
                    a.len,
                    b.phys,
                    b.len
                );
                overlaps += 1;
            }
        }
    }
    if overlaps != 0 {
        fatal("overlapping usable memory regions");
    }
}

/// Confirm that the advertised direct-map offset actually resolves: read the
/// handoff block through `hhdm_offset + phys` and compare it with the identity
/// view the loader handed us.
fn verify_direct_map(raw: *const BootInfo, hhdm: u64) -> bool {
    let phys = raw as u64;
    let virt = hhdm.wrapping_add(phys);
    if virt == phys || virt < 0xFFFF_8000_0000_0000 {
        return false;
    }
    let mut mismatches = 0u32;
    for offset in (0..core::mem::size_of::<BootInfo>()).step_by(8) {
        // SAFETY: `raw` is mapped (identity) and `virt` is the same block through
        // the direct map; both were established by the loader.
        let (a, b) = unsafe {
            (
                core::ptr::read_volatile((raw as *const u8).add(offset)),
                core::ptr::read_volatile((virt as *const u8).add(offset)),
            )
        };
        if a != b {
            mismatches += 1;
        }
    }
    mismatches == 0
}

/// Validate the ACPI RSDP the loader reported, through the direct map.
///
/// A pointer alone proves nothing: the kernel checks the signature and the
/// ACPI-defined checksum before any table is dereferenced later in boot.
fn validate_rsdp(rsdp: u64, hhdm: u64) -> Option<(u8, u32)> {
    const SIGNATURE: &[u8; 8] = b"RSD PTR ";
    // The loader identity-maps the first 8 GiB; anything outside is untrusted.
    if rsdp == 0 || rsdp >= 8 * 1024 * 1024 * 1024 {
        return None;
    }
    // `hhdm` is the offset itself (equal to HHDM_BASE for our loader); adding the
    // base again would produce a non-canonical address and #GP.
    let virt = hhdm.wrapping_add(rsdp);
    let mut bytes = [0u8; 36];
    for (i, slot) in bytes.iter_mut().enumerate() {
        // SAFETY: direct-mapped physical memory below the loader's map window.
        *slot = unsafe { core::ptr::read_volatile((virt + i as u64) as *const u8) };
    }
    if &bytes[0..8] != SIGNATURE {
        return None;
    }
    let mut sum = 0u8;
    for byte in &bytes[..20] {
        sum = sum.wrapping_add(*byte);
    }
    if sum != 0 {
        return None;
    }
    let revision = bytes[15];
    let length = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((revision, length))
}

fn region_kind_name(kind: u32) -> &'static str {
    match kind {
        k if k == RegionKind::Usable as u32 => "usable",
        k if k == RegionKind::Reserved as u32 => "reserved",
        k if k == RegionKind::AcpiReclaimable as u32 => "acpi-reclaim",
        k if k == RegionKind::AcpiNvs as u32 => "acpi-nvs",
        k if k == RegionKind::BootServices as u32 => "boot-services",
        k if k == RegionKind::KernelImage as u32 => "kernel-image",
        k if k == RegionKind::Mmio as u32 => "mmio",
        _ => "unknown",
    }
}
