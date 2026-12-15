//! `aum-bootinfo` — the boot ABI shared by the AUM OS UEFI loader and the kernel.
//!
//! This crate is the *contract* between boot stage and kernel. It is `no_std`,
//! dependency-free and `#[repr(C)]` so that both sides agree on layout
//! regardless of compiler version. Any change here is a boot ABI version bump.
//!
//! Rules:
//! - Only plain data crosses this boundary (no pointers into loader-only state
//!   except buffers the loader explicitly promises to keep alive).
//! - All addresses are *physical* unless a field name says otherwise.

#![no_std]

/// Magic value "AUMOSBOO" (ASCII, little-endian) identifying a valid BootInfo.
pub const BOOTINFO_MAGIC: u64 = 0x4F4F_4253_4F4D_5541;

/// Current boot ABI version. Bumped on any layout or semantic change.
pub const BOOTINFO_VERSION: u32 = 1;

/// Pixel format of the linear framebuffer.
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PixelFormat {
    /// 32bpp, 0x00RRGGBB
    Rgb = 0,
    /// 32bpp, 0x00BBGGRR
    Bgr = 1,
    /// Unknown / unsupported layout: kernel must fall back to text only.
    Unknown = 0xFFFF_FFFF,
}

/// Linear framebuffer handed over by the UEFI Graphics Output Protocol.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FramebufferInfo {
    /// Physical base address of the framebuffer.
    pub address: u64,
    /// Usable width in pixels.
    pub width: u32,
    /// Usable height in pixels.
    pub height: u32,
    /// Pixels per scanline (may exceed `width`).
    pub stride: u32,
    /// Bits per pixel (32 for the UEFI GOP common case).
    pub bpp: u32,
    /// Encoded `PixelFormat`.
    pub format: u32,
    /// Red mask, e.g. 0x00FF0000.
    pub red_mask: u32,
    /// Green mask.
    pub green_mask: u32,
    /// Blue mask.
    pub blue_mask: u32,
}

impl FramebufferInfo {
    /// A framebuffer descriptor that consumers must treat as absent.
    pub const NONE: Self = Self {
        address: 0,
        width: 0,
        height: 0,
        stride: 0,
        bpp: 0,
        format: PixelFormat::Unknown as u32,
        red_mask: 0,
        green_mask: 0,
        blue_mask: 0,
    };

    /// True when the loader handed over a usable framebuffer.
    pub const fn is_valid(&self) -> bool {
        self.address != 0 && self.width != 0 && self.height != 0 && self.stride >= self.width && self.bpp == 32
    }
}

/// Normalised memory region kinds (loader translates firmware types into these).
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RegionKind {
    /// Firmware-reserved, do not touch.
    Reserved = 0,
    /// Free conventional RAM: kernel may allocate.
    Usable = 1,
    /// ACPI reclaimable (tables).
    AcpiReclaimable = 2,
    /// ACPI NVS.
    AcpiNvs = 3,
    /// Loader/boot-services code+data, reclaimable after kernel init.
    BootServices = 4,
    /// Memory holding the kernel image and BootInfo: never free.
    KernelImage = 5,
    /// MMIO or otherwise unusable as RAM.
    Mmio = 6,
}

/// One physical memory region.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryRegion {
    /// Physical start address (4 KiB aligned).
    pub phys: u64,
    /// Length in bytes (4 KiB multiple).
    pub len: u64,
    /// Encoded `RegionKind`.
    pub kind: u32,
    pub _pad: u32,
}

impl MemoryRegion {
    pub const fn end(&self) -> u64 {
        self.phys + self.len
    }
}

/// Pointer to the loader-built normalised memory map. The region array lives in
/// memory the loader guarantees to keep mapped and untouched after handoff.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryMapInfo {
    /// Physical address of the first `MemoryRegion`.
    pub regions: u64,
    /// Number of regions.
    pub count: u64,
}

impl MemoryMapInfo {
    pub const NONE: Self = Self { regions: 0, count: 0 };

    /// Borrow the region array. Caller must ensure the pointer and length are valid
    /// (kernel validates before calling).
    ///
    /// # Safety
    /// `regions` must point to at least `count` valid `MemoryRegion` values.
    pub unsafe fn as_slice<'a>(&self) -> &'a [MemoryRegion] {
        if self.regions == 0 || self.count == 0 {
            &[]
        } else {
            core::slice::from_raw_parts(self.regions as *const MemoryRegion, self.count as usize)
        }
    }
}

/// Full handoff structure. Passed to the kernel entry point by physical pointer.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BootInfo {
    pub magic: u64,
    pub version: u32,
    /// Size of this structure in bytes (allows forward-compatible growth).
    pub size: u32,
    pub framebuffer: FramebufferInfo,
    pub memory_map: MemoryMapInfo,
    /// Physical address of the ACPI RSDP (0 if firmware exposed none).
    pub rsdp: u64,
    /// Physical base of the loaded kernel image.
    pub kernel_phys_base: u64,
    /// Size in bytes of the kernel image mapping.
    pub kernel_size: u64,
    /// Offset added to a physical address to obtain its kernel virtual address.
    pub hhdm_offset: u64,
    /// Virtual address of the top of the stack the loader handed to the kernel.
    pub stack_top: u64,
    /// TSC value captured just before jumping to the kernel.
    pub tsc_at_entry: u64,
}

impl BootInfo {
    pub const fn empty() -> Self {
        Self {
            magic: 0,
            version: BOOTINFO_VERSION,
            size: core::mem::size_of::<BootInfo>() as u32,
            framebuffer: FramebufferInfo::NONE,
            memory_map: MemoryMapInfo::NONE,
            rsdp: 0,
            kernel_phys_base: 0,
            kernel_size: 0,
            hhdm_offset: 0,
            stack_top: 0,
            tsc_at_entry: 0,
        }
    }

    /// True when the structure carries the correct magic and a size the kernel
    /// can trust.
    pub const fn is_valid(&self) -> bool {
        self.magic == BOOTINFO_MAGIC && self.size as usize >= core::mem::size_of::<BootInfo>()
    }
}

/// Kernel virtual base: the kernel is linked in the top 2 GiB of the address space.
pub const KERNEL_VIRT_BASE: u64 = 0xFFFF_FFFF_8000_0000;

/// Direct-map ("higher half direct map") base: `virt = phys + HHDM_BASE`.
pub const HHDM_BASE: u64 = 0xFFFF_8000_0000_0000;
