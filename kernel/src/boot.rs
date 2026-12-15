//! Boot handoff validation.
//!
//! The kernel trusts nothing it did not verify: the BootInfo structure is
//! magic-checked, size-checked, and the memory map is sanity-checked before any
//! subsystem consumes it.

use crate::{kprintln, fb};
use aum_bootinfo::{BootInfo, FramebufferInfo, MemoryRegion, RegionKind};

/// Outcome of the handoff validation.
pub struct Handoff {
    pub framebuffer: FramebufferInfo,
    pub usable_bytes: u64,
    pub largest_usable: u64,
    pub region_count: u64,
    pub rsdp: u64,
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
    kprintln!("[boot] direct map offset: {:#x}", info.hhdm_offset);
    if info.rsdp != 0 {
        kprintln!("[boot] ACPI RSDP at {:#x}", info.rsdp);
    } else {
        kprintln!("[boot] ACPI RSDP: not provided by firmware");
    }
    kprintln!("[boot] loader stack top: {:#x}, tsc at entry: {}", info.stack_top, info.tsc_at_entry);

    let regions: &[MemoryRegion] = if info.memory_map.regions != 0 {
        // SAFETY: loader promises the region array stays valid; count/size are
        // produced together by the loader.
        unsafe { info.memory_map.as_slice() }
    } else {
        &[]
    };
    if regions.is_empty() {
        fatal("empty memory map");
    }

    let mut usable_bytes = 0u64;
    let mut largest_usable = 0u64;
    for region in regions {
        if region.kind == RegionKind::Usable as u32 {
            usable_bytes += region.len;
            largest_usable = largest_usable.max(region.len);
        }
        if region.len == 0 {
            fatal("zero-length memory region");
        }
    }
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
    }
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
