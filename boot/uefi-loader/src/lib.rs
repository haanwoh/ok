//! AUM OS UEFI bootloader.
//!
//! Responsibilities (milestone 1):
//! 1. report the firmware environment on the console,
//! 2. locate the boot volume and read `\EFI\BOOT\kernel.elf`,
//! 3. validate the ELF and copy its segments into free physical memory,
//! 4. capture the memory map, GOP framebuffer and ACPI RSDP,
//! 5. build boot page tables (identity + kernel higher half),
//! 6. `ExitBootServices` and enter the kernel with a validated `BootInfo`.
//!
//! It never writes to firmware variables, EFI boot entries or disk partitions:
//! reading the kernel image is the only storage access it performs.

#![no_std]
#![allow(non_snake_case)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod console;
pub mod efi;
pub mod elf;
pub mod early;
pub mod enter;
pub mod fs;
pub mod paging;

use aum_bootinfo::{
    BootInfo, FramebufferInfo, MemoryMapInfo, MemoryRegion, PixelFormat, RegionKind, BOOTINFO_MAGIC,
    BOOTINFO_VERSION, HHDM_BASE,
};
use core::ffi::c_void;
use efi::*;

/// Maximum kernel image size the loader accepts (staging buffer size).
const KERNEL_STAGING_SIZE: usize = 8 * 1024 * 1024;
/// Firmware memory map buffer (must hold the map plus slack for allocation).
const MEMORY_MAP_SIZE: usize = 128 * 1024;
/// Maximum number of normalised regions handed to the kernel.
const MAX_REGIONS: usize = 320;
/// Kernel stack: 128 KiB of loader-allocated pages.
const KERNEL_STACK_PAGES: usize = 32;

#[repr(C, align(4096))]
struct Aligned<const N: usize>([u8; N]);

static mut KERNEL_STAGING: Aligned<KERNEL_STAGING_SIZE> = Aligned([0; KERNEL_STAGING_SIZE]);
static mut MEMORY_MAP_BUFFER: Aligned<MEMORY_MAP_SIZE> = Aligned([0; MEMORY_MAP_SIZE]);
static mut REGIONS: [MemoryRegion; MAX_REGIONS] = [MemoryRegion { phys: 0, len: 0, kind: 0, _pad: 0 }; MAX_REGIONS];
static mut BOOT_INFO: BootInfo = BootInfo::empty();

/// ACPI 2.0 RSDP GUID for the configuration table.
const ACPI_2_GUID: Guid =
    Guid::new(0x8868_e871, 0xe4f1, 0x11d3, [0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81]);

fn halt(message: &str) -> ! {
    lprintln!("[loader] FATAL: {message}");
    loop {
        // SAFETY: parking in the firmware environment.
        unsafe { core::arch::asm!("cli", "hlt", options(nomem, nostack)) };
    }
}

/// Loader entry point, invoked by firmware as `EFI_STATUS efi_main(EFI_HANDLE, EFI_SYSTEM_TABLE*)`.
///
/// # Safety
/// Called by UEFI firmware with a live system table.
#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(image_handle: Handle, system_table: *mut SystemTable) -> Status {
    early::mark("AUM-L: entry");
    early::mark_hex("AUM-L: system_table", system_table as u64);
    // SAFETY: firmware guarantees a valid system table for the image's lifetime.
    unsafe { run(image_handle, system_table) }
}

unsafe fn run(image_handle: Handle, st: *mut SystemTable) -> Status {
    if st.is_null() {
        return EFI_LOAD_ERROR;
    }
    // SAFETY: system table pointer validated above.
    let st_ref = unsafe { &*st };
    let bs = st_ref.boot_services;
    if bs.is_null() {
        return EFI_LOAD_ERROR;
    }
    early::mark_hex("AUM-L: boot_services", bs as u64);
    early::mark_hex("AUM-L: con_out", st_ref.con_out as u64);
    // SAFETY: `con_out` is provided by the firmware and valid until ExitBootServices.
    unsafe { console::init(st_ref.con_out) };
    early::mark("AUM-L: console bound");

    lprintln!("AUM OS bootloader {} (UEFI, x86-64)", env!("CARGO_PKG_VERSION"));
    console::clear();
    lprintln!();
    lprintln!("[loader] firmware vendor: {}", firmware_vendor_name(&st_ref));
    lprintln!("[loader] system table at {:p}, boot services at {:p}", st, bs);

    // ---- our own image bounds (needed by the paging sanity check) ----------
    let (loader_base, loader_size) = loader_image_bounds(bs, image_handle);
    lprintln!(
        "[loader] loaded at {:#x} ({} KiB)",
        loader_base,
        loader_size / 1024
    );

    // ---- CPU / long mode sanity -------------------------------------------
    // SAFETY: CPUID leaf 1 exists everywhere we support.
    let features = core::arch::x86_64::__cpuid(1);
    lprintln!(
        "[loader] long mode + apic: cpuid.1 edx={:#010x} (nx={})",
        features.edx,
        features.edx & (1 << 20) != 0
    );

    // ---- memory map -------------------------------------------------------
    let mut map_size = MEMORY_MAP_SIZE;
    let mut map_key = 0usize;
    let mut desc_size = 0usize;
    let mut desc_version = 0u32;
    // SAFETY: buffer is a static of at least `map_size` bytes; all out-params are local.
    let status = unsafe {
        ((*bs).get_memory_map)(
            &mut map_size,
            core::ptr::addr_of_mut!(MEMORY_MAP_BUFFER).cast::<MemoryDescriptor>(),
            &mut map_key,
            &mut desc_size,
            &mut desc_version,
        )
    };
    if is_error(status) {
        halt("GetMemoryMap failed");
    }
    lprintln!(
        "[loader] memory map: {} bytes, {} descriptors of {} bytes (v{})",
        map_size,
        map_size / desc_size.max(1),
        desc_size,
        desc_version
    );

    // ---- framebuffer ------------------------------------------------------
    let (framebuffer, gop_mode) = setup_framebuffer(bs);
    if framebuffer.is_valid() {
        lprintln!(
            "[loader] framebuffer: {:#x} {}x{} (stride {}) mode {} format {}",
            framebuffer.address,
            framebuffer.width,
            framebuffer.height,
            framebuffer.stride,
            gop_mode,
            framebuffer.format
        );
    } else {
        lprintln!("[loader] no usable Graphics Output Protocol framebuffer");
    }

    // ---- locate, read and validate the kernel ------------------------------
    // SAFETY: staging buffer is a static of KERNEL_STAGING_SIZE bytes, and the
    // loader is single threaded.
    let staging = unsafe { &mut (&mut *core::ptr::addr_of_mut!(KERNEL_STAGING)).0[..] };
    // The loader writes into the staging buffer through raw pointers; build the
    // mutable view once and keep the borrow for the rest of the function.
    let kernel_len = match read_kernel(bs, staging) {
        Ok((path, len)) => {
            lprintln!("[loader] loaded {} from {}", len, path);
            len
        }
        Err(err) => halt(err),
    };

    // SAFETY: the staging buffer holds `kernel_len` bytes of the kernel image.
    let image = unsafe { &(&*core::ptr::addr_of!(KERNEL_STAGING)).0[..kernel_len] };
    let kernel = match elf::parse(image) {
        Ok(k) => k,
        Err(err) => halt(err),
    };
    lprintln!(
        "[loader] kernel ELF: entry {:#x}, {} segments, phys {:#x}-{:#x}",
        kernel.entry, kernel.segment_count, kernel.phys_low, kernel.phys_high
    );

    // The kernel image must land in memory we are allowed to overwrite.
    if let Err(err) = check_destination(
        core::ptr::addr_of!(MEMORY_MAP_BUFFER).cast::<u8>(),
        map_size,
        desc_size,
        kernel.phys_low,
        kernel.phys_high - kernel.phys_low,
    ) {
        halt(err);
    }

    // SAFETY: destination range was just validated against the firmware map.
    unsafe { elf::load(image, &kernel) };
    lprintln!("[loader] kernel segments copied and BSS zeroed");

    // ---- boot page tables --------------------------------------------------
    // SAFETY: single-threaded, interrupts disabled, before ExitBootServices.
    let cr3 = match unsafe { paging::build(loader_base, loader_size) } {
        Ok(cr3) => cr3,
        Err(err) => halt(err),
    };
    lprintln!(
        "[loader] boot page tables built: CR3={cr3:#x} (identity 8 GiB + direct map at {:#x} + kernel 16 MiB)",
        aum_bootinfo::HHDM_BASE
    );

    // ---- kernel stack ------------------------------------------------------
    let mut stack_base = 0u64;
    // SAFETY: standard boot-services page allocation with local out-param.
    let status = unsafe {
        ((*bs).allocate_pages)(ALLOCATE_ANY_PAGES, MEMORY_TYPE_LOADER_DATA, KERNEL_STACK_PAGES, &mut stack_base)
    };
    if is_error(status) || stack_base == 0 {
        halt("could not allocate the kernel stack");
    }
    let stack_top = stack_base + (KERNEL_STACK_PAGES * paging::PAGE_SIZE) as u64;
    lprintln!("[loader] kernel stack: {:#x}..{:#x}", stack_base, stack_top);

    // ---- normalise the memory map for the kernel ---------------------------
    let region_count = normalise_memory_map(
        core::ptr::addr_of!(MEMORY_MAP_BUFFER).cast::<u8>(),
        map_size,
        desc_size,
        // The kernel image is reserved page-aligned: the handoff contract says
        // every region is a whole number of 4 KiB pages, and rounding here keeps
        // the frame allocator from ever seeing a partial page it cannot reason
        // about (the loader previously handed over a length ending in 0x110).
        kernel.phys_low & !(paging::PAGE_SIZE as u64 - 1),
        (kernel.phys_high + paging::PAGE_SIZE as u64 - 1) & !(paging::PAGE_SIZE as u64 - 1),
    );
    lprintln!("[loader] handoff memory map: {region_count} regions");

    // ---- boot info ---------------------------------------------------------
    let rsdp = find_rsdp(&st_ref);
    let regions_ptr = core::ptr::addr_of!(REGIONS) as u64;
    // SAFETY: static BootInfo, exclusively owned by the loader.
    unsafe {
        let info = &mut *core::ptr::addr_of_mut!(BOOT_INFO);
        info.magic = BOOTINFO_MAGIC;
        info.version = BOOTINFO_VERSION;
        info.size = core::mem::size_of::<BootInfo>() as u32;
        info.framebuffer = framebuffer;
        info.memory_map = MemoryMapInfo { regions: regions_ptr, count: region_count as u64 };
        info.rsdp = rsdp;
        info.kernel_phys_base = kernel.phys_low & !(paging::PAGE_SIZE as u64 - 1);
        info.kernel_size = ((kernel.phys_high + paging::PAGE_SIZE as u64 - 1)
            & !(paging::PAGE_SIZE as u64 - 1))
            - info.kernel_phys_base;
        info.hhdm_offset = HHDM_BASE;
        info.stack_top = stack_top;
        info.tsc_at_entry = read_tsc();
    }
    lprintln!("[loader] ACPI RSDP: {:#x}", rsdp);
    lprintln!("[loader] exiting boot services and entering the kernel");

    // ---- hand over ---------------------------------------------------------
    // Get a fresh map key immediately before exiting: any allocation in between
    // invalidates it.
    let mut key = 0usize;
    for attempt in 0..3 {
        let mut size = MEMORY_MAP_SIZE;
        let mut ds = 0usize;
        let mut dv = 0u32;
        // SAFETY: static buffer and local out-params.
        let status = unsafe {
            ((*bs).get_memory_map)(
                &mut size,
                core::ptr::addr_of_mut!(MEMORY_MAP_BUFFER).cast::<MemoryDescriptor>(),
                &mut key,
                &mut ds,
                &mut dv,
            )
        };
        if is_error(status) {
            halt("GetMemoryMap failed just before ExitBootServices");
        }
        // SAFETY: key matches the map just retrieved.
        let status = unsafe { ((*bs).exit_boot_services)(image_handle, key) };
        if !is_error(status) {
            break;
        }
        if attempt == 2 {
            halt("ExitBootServices rejected three times");
        }
    }

    let boot_info_ptr = core::ptr::addr_of!(BOOT_INFO) as u64;
    // SAFETY: map loaded above; everything the kernel needs is mapped by these
    // tables; firmware services are gone and will not be called again.
    unsafe { enter::jump_to_kernel(cr3, kernel.entry, boot_info_ptr, stack_top) }
}

fn firmware_vendor_name(st: &SystemTable) -> &'static str {
    if st.firmware_vendor.is_null() {
        return "unknown";
    }
    // Firmware strings are UCS-2; ASCII-only decode keeps this allocation-free.
    static mut BUFFER: [u8; 64] = [0; 64];
    // SAFETY: firmware string is NUL terminated UCS-2; buffer is static and sized.
    unsafe {
        let buffer = &mut *core::ptr::addr_of_mut!(BUFFER);
        for i in 0..buffer.len() - 1 {
            let ch = core::ptr::read_volatile(st.firmware_vendor.add(i));
            if ch == 0 {
                buffer[i] = 0;
                break;
            }
            buffer[i] = if ch < 0x80 { ch as u8 } else { b'?' };
        }
        core::str::from_utf8_unchecked(&buffer[..buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len())])
    }
}

fn loader_image_bounds(bs: *mut BootServices, image_handle: Handle) -> (u64, u64) {
    let mut iface: *mut c_void = core::ptr::null_mut();
    // SAFETY: protocol lookup against a firmware-provided handle.
    let status = unsafe { ((*bs).handle_protocol)(image_handle, &LOADED_IMAGE_GUID, &mut iface) };
    if is_error(status) || iface.is_null() {
        return (0, 0);
    }
    let image = iface as *mut LoadedImage;
    // SAFETY: `iface` is a valid LoadedImage instance.
    unsafe { ((*image).image_base as u64, (*image).image_size) }
}

fn setup_framebuffer(bs: *mut BootServices) -> (FramebufferInfo, u32) {
    let mut iface: *mut c_void = core::ptr::null_mut();
    // SAFETY: LocateProtocol with a well-known GUID and local out-param.
    let status =
        unsafe { ((*bs).locate_protocol)(&GRAPHICS_OUTPUT_GUID, core::ptr::null_mut(), &mut iface) };
    if is_error(status) || iface.is_null() {
        return (FramebufferInfo::NONE, 0);
    }
    let gop = iface as *mut GraphicsOutput;
    // SAFETY: `iface` is a valid EFI_GRAPHICS_OUTPUT_PROTOCOL.
    unsafe {
        let mode = (*gop).mode;
        if mode.is_null() || (*mode).info.is_null() {
            return (FramebufferInfo::NONE, 0);
        }
        let info = &*(*mode).info;
        let (format, red, green, blue) = match info.pixel_format {
            0 => (PixelFormat::Rgb, 0x0000_00FF, 0x0000_FF00, 0x00FF_0000),
            1 => (PixelFormat::Bgr, 0x00FF_0000, 0x0000_FF00, 0x0000_00FF),
            2 => (
                PixelFormat::Unknown,
                info.pixel_information.red_mask,
                info.pixel_information.green_mask,
                info.pixel_information.blue_mask,
            ),
            _ => (PixelFormat::Unknown, 0, 0, 0),
        };
        let fb = FramebufferInfo {
            address: (*mode).frame_buffer_base,
            width: info.horizontal_resolution,
            height: info.vertical_resolution,
            stride: info.pixels_per_scan_line,
            bpp: 32,
            format: format as u32,
            red_mask: red,
            green_mask: green,
            blue_mask: blue,
        };
        (fb, (*mode).mode)
    }
}

/// Try to read the kernel image from any Simple File System volume.
fn read_kernel(bs: *mut BootServices, staging: &mut [u8]) -> Result<(&'static str, usize), &'static str> {
    let mut handles: *mut Handle = core::ptr::null_mut();
    let mut count = 0usize;
    // SAFETY: standard protocol enumeration with local out-params; the handle
    // array is firmware-allocated and freed below.
    let status = unsafe {
        ((*bs).locate_handle_buffer)(
            LOCATE_BY_PROTOCOL,
            &SIMPLE_FILE_SYSTEM_GUID,
            core::ptr::null_mut(),
            &mut count,
            &mut handles,
        )
    };
    if is_error(status) || handles.is_null() {
        return Err("no Simple File System volume found");
    }

    let candidates = ["\\EFI\\BOOT\\kernel.elf", "\\kernel.elf"];
    let mut result = Err("kernel.elf not found on any volume");
    for i in 0..count {
        // SAFETY: `handles` holds `count` handles from the firmware.
        let handle = unsafe { *handles.add(i) };
        // SAFETY: handle came from the Simple File System enumeration above.
        let Some(mut volume) = (unsafe { fs::Volume::open(bs, handle) }) else { continue };
        for path in candidates {
            let mut utf16 = [0u16; 128];
            let encoded = fs::path_u16(path, &mut utf16);
            // SAFETY: path is NUL terminated by `path_u16`; staging buffer is valid.
            if let Some(len) = unsafe { volume.read_file(encoded, staging) } {
                result = Ok((path, len));
                break;
            }
        }
        if result.is_ok() {
            break;
        }
    }
    // SAFETY: firmware-allocated handle array is freed exactly once.
    unsafe { ((*bs).free_pool)(handles as *mut u8) };
    result
}

fn read_tsc() -> u64 {
    // SAFETY: RDTSC is unprivileged in the firmware environment.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Walk firmware memory descriptors.
fn for_each_descriptor(
    map: *const u8,
    map_size: usize,
    desc_size: usize,
    mut f: impl FnMut(&MemoryDescriptor),
) {
    let count = map_size / desc_size.max(1);
    for i in 0..count {
        // SAFETY: descriptor array bounds derived from the firmware-reported size.
        let desc = unsafe { &*(map.add(i * desc_size) as *const MemoryDescriptor) };
        f(desc);
    }
}

/// Refuse to load the kernel over firmware-reserved or device memory.
fn check_destination(
    map: *const u8,
    map_size: usize,
    desc_size: usize,
    phys: u64,
    len: u64,
) -> Result<(), &'static str> {
    let mut covered = 0u64;
    let end = phys + len;
    for_each_descriptor(map, map_size, desc_size, |desc| {
        let start = desc.physical_start;
        let stop = start + desc.number_of_pages * paging::PAGE_SIZE as u64;
        if start >= end || stop <= phys {
            return;
        }
        if matches!(desc.ty, MEMORY_TYPE_CONVENTIONAL | MEMORY_TYPE_LOADER_DATA | MEMORY_TYPE_BOOT_SERVICES_DATA)
        {
            covered += stop.min(end) - start.max(phys);
        }
    });
    if covered < len {
        return Err("kernel load range overlaps firmware-reserved memory");
    }
    Ok(())
}

/// Convert firmware descriptors into the kernel's region array, splitting the
/// entry that covers the kernel image so the allocator never hands it out.
fn normalise_memory_map(
    map: *const u8,
    map_size: usize,
    desc_size: usize,
    kernel_start: u64,
    kernel_end: u64,
) -> usize {
    // SAFETY: single-threaded; REGIONS is written only here.
    let regions = unsafe { &mut *core::ptr::addr_of_mut!(REGIONS) };
    let mut count = 0usize;

    let mut push = |phys: u64, len: u64, kind: RegionKind| {
        if len == 0 || count >= MAX_REGIONS {
            return;
        }
        // Merge with the previous region when adjacent and of the same kind.
        if count > 0 {
            let prev = &mut regions[count - 1];
            if prev.kind == kind as u32 && prev.phys + prev.len == phys {
                prev.len += len;
                return;
            }
        }
        regions[count] = MemoryRegion { phys, len, kind: kind as u32, _pad: 0 };
        count += 1;
    };

    for_each_descriptor(map, map_size, desc_size, |desc| {
        let start = desc.physical_start;
        let len = desc.number_of_pages * paging::PAGE_SIZE as u64;
        let end = start + len;
        let kind = match desc.ty {
            MEMORY_TYPE_CONVENTIONAL => RegionKind::Usable,
            MEMORY_TYPE_ACPI_RECLAIM => RegionKind::AcpiReclaimable,
            MEMORY_TYPE_ACPI_NVS => RegionKind::AcpiNvs,
            MEMORY_TYPE_UNUSABLE => RegionKind::Reserved,
            MEMORY_TYPE_MMIO | MEMORY_TYPE_MMIO_COD | MEMORY_TYPE_PAL_CODE => RegionKind::Mmio,
            MEMORY_TYPE_LOADER_CODE
            | MEMORY_TYPE_LOADER_DATA
            | MEMORY_TYPE_BOOT_SERVICES_DATA
            | MEMORY_TYPE_RUNTIME_SERVICES_CODE
            | MEMORY_TYPE_RUNTIME_SERVICES_DATA => RegionKind::BootServices,
            _ => RegionKind::Reserved,
        };

        // Split around the kernel image so an application never maps over it.
        let overlap_start = start.max(kernel_start).min(end);
        let overlap_end = end.min(kernel_end).max(start);
        if overlap_start < overlap_end && kind == RegionKind::Usable {
            push(start, overlap_start - start, kind);
            push(overlap_start, overlap_end - overlap_start, RegionKind::KernelImage);
            push(overlap_end, end - overlap_end, kind);
        } else {
            push(start, len, kind);
        }
    });
    count
}

fn find_rsdp(st: &SystemTable) -> u64 {
    if st.configuration_table.is_null() || st.number_of_table_entries == 0 {
        return 0;
    }
    for i in 0..st.number_of_table_entries {
        // EFI_CONFIGURATION_TABLE is { EFI_GUID VendorGuid; VOID *VendorTable; }
        // SAFETY: entry count comes from the firmware table itself.
        let entry = unsafe { (st.configuration_table as *const u8).add(i * 24) };
        let guid = unsafe { &*(entry as *const Guid) };
        if guid.data1 == ACPI_2_GUID.data1
            && guid.data2 == ACPI_2_GUID.data2
            && guid.data3 == ACPI_2_GUID.data3
            && guid.data4 == ACPI_2_GUID.data4
        {
            // SAFETY: the vendor table pointer sits 16 bytes into the entry.
            return unsafe { *(entry.add(16) as *const u64) };
        }
    }
    0
}
