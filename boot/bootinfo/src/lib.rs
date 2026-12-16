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

/// Page size assumed by the page tables and the frame allocator.
pub const PAGE_SIZE: u64 = 4096;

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
    ///
    /// The check is deliberately conservative: a descriptor that passes must be
    /// safe to write through, so the total span has to be computable without
    /// overflow and small enough to be a real scanout buffer.
    pub const fn is_valid(&self) -> bool {
        if self.address == 0 || self.width == 0 || self.height == 0 || self.bpp != 32 {
            return false;
        }
        if self.stride < self.width {
            return false;
        }
        // `stride * height` must stay in range and describe a plausible buffer
        // (a display larger than 32 megapixels does not exist).
        match (self.stride as u64).checked_mul(self.height as u64) {
            Some(words) => words <= MAX_FRAMEBUFFER_WORDS,
            None => false,
        }
    }

    /// Total bytes spanned by the scanout buffer, or `None` when the descriptor
    /// is not usable (see [`is_valid`](Self::is_valid)).
    pub const fn byte_span(&self) -> Option<u64> {
        if !self.is_valid() {
            return None;
        }
        match ((self.stride as u64) * (self.height as u64)).checked_mul(4) {
            Some(bytes) => Some(bytes),
            None => None,
        }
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
    /// Exclusive end address, or `None` when `phys + len` would wrap.
    pub const fn checked_end(&self) -> Option<u64> {
        self.phys.checked_add(self.len)
    }

    /// Exclusive end address. Saturates instead of wrapping; prefer
    /// [`checked_end`](Self::checked_end) when validating untrusted input.
    pub const fn end(&self) -> u64 {
        match self.checked_end() {
            Some(end) => end,
            None => u64::MAX,
        }
    }

    /// True when the region is 4 KiB aligned in both base and length, which the
    /// frame allocator requires.
    pub const fn is_page_aligned(&self) -> bool {
        self.phys % PAGE_SIZE == 0 && self.len % PAGE_SIZE == 0
    }
}

/// Upper bound on the number of regions the kernel will consume. Firmware
/// reports tens of regions, not thousands; the bound exists so that a corrupt or
/// hostile `count` cannot turn into an out-of-bounds slice walk.
pub const MAX_REGIONS: u64 = 256;

/// Largest framebuffer the kernel will accept, in 32-bit words (32 Mpx).
pub const MAX_FRAMEBUFFER_WORDS: u64 = 32 * 1024 * 1024;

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
        match unsafe { self.checked_slice() } {
            Some(slice) => slice,
            None => &[],
        }
    }

    /// Borrow the region array after bounding `count` and the pointer.
    ///
    /// Returns `None` when the descriptor cannot describe a real array: null or
    /// misaligned pointer, zero count, or a count above [`MAX_REGIONS`]. This is
    /// the entry point untrusted boot data should use.
    ///
    /// # Safety
    /// When `Some` is returned, `regions` must point to at least `count` valid
    /// `MemoryRegion` values.
    pub unsafe fn checked_slice<'a>(&self) -> Option<&'a [MemoryRegion]> {
        const ALIGN: u64 = core::mem::align_of::<MemoryRegion>() as u64;
        if self.regions == 0 || self.count == 0 || self.count > MAX_REGIONS {
            return None;
        }
        if self.regions % ALIGN != 0 {
            return None;
        }
        // SAFETY: caller guarantees the array described by the bounds above.
        Some(unsafe {
            core::slice::from_raw_parts(self.regions as *const MemoryRegion, self.count as usize)
        })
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
        self.magic == BOOTINFO_MAGIC
            && self.size as usize >= core::mem::size_of::<BootInfo>()
            // A sane structure is a page or two, never megabytes.
            && (self.size as usize) <= 16 * 1024
    }
}

/// Kernel virtual base: the kernel is linked in the top 2 GiB of the address space.
pub const KERNEL_VIRT_BASE: u64 = 0xFFFF_FFFF_8000_0000;

/// Direct-map ("higher half direct map") base: `virt = phys + HHDM_BASE`.
pub const HHDM_BASE: u64 = 0xFFFF_8000_0000_0000;

#[cfg(test)]
mod tests {
    //! Host-side tests for the boot contract. These cover the "loader lied" and
    //! "loader was corrupted" cases that the kernel must survive without walking
    //! off the end of mapped memory.
    use super::*;

    fn region(phys: u64, len: u64, kind: RegionKind) -> MemoryRegion {
        MemoryRegion { phys, len, kind: kind as u32, _pad: 0 }
    }

    #[test]
    fn framebuffer_accepts_a_typical_gop_descriptor() {
        let info = FramebufferInfo {
            address: 0x8000_0000,
            width: 1280,
            height: 800,
            stride: 1280,
            bpp: 32,
            format: PixelFormat::Rgb as u32,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
        };
        assert!(info.is_valid());
        assert_eq!(info.byte_span(), Some(1280 * 800 * 4));
    }

    #[test]
    fn framebuffer_rejects_impossible_geometry() {
        let mut info = FramebufferInfo {
            address: 0x1000,
            width: 1920,
            height: 1080,
            stride: 1920,
            bpp: 32,
            format: PixelFormat::Rgb as u32,
            red_mask: 0xFF_0000,
            green_mask: 0xFF00,
            blue_mask: 0xFF,
        };
        assert!(info.is_valid());

        let mut narrow = info;
        narrow.stride = 100; // narrower than the visible width
        assert!(!narrow.is_valid());

        let mut huge = info;
        huge.height = u32::MAX; // stride * height would overflow
        assert!(!huge.is_valid());
        assert_eq!(huge.byte_span(), None);

        let mut wrong_depth = info;
        wrong_depth.bpp = 24;
        assert!(!wrong_depth.is_valid());

        info.address = 0;
        assert!(!info.is_valid());
    }

    #[test]
    fn memory_region_end_does_not_wrap() {
        let ok = region(0x1000, 0x2000, RegionKind::Usable);
        assert_eq!(ok.checked_end(), Some(0x3000));
        assert_eq!(ok.end(), 0x3000);
        assert!(ok.is_page_aligned());

        let wrapping = region(u64::MAX - 0x10, 0x1000, RegionKind::Usable);
        assert_eq!(wrapping.checked_end(), None);
        assert_eq!(wrapping.end(), u64::MAX);

        let unaligned = region(0x1001, 0x2000, RegionKind::Usable);
        assert!(!unaligned.is_page_aligned());
    }

    #[test]
    fn region_array_is_rejected_when_the_count_is_hostile() {
        let storage = [region(0, 0x1000, RegionKind::Usable); 4];
        let ptr = storage.as_ptr() as u64;

        let good = MemoryMapInfo { regions: ptr, count: 4 };
        // SAFETY: the pointer really does describe four regions.
        assert_eq!(unsafe { good.checked_slice() }.map(|s| s.len()), Some(4));

        let too_many = MemoryMapInfo { regions: ptr, count: MAX_REGIONS + 1 };
        // SAFETY: never actually dereferenced - the bound rejects it first.
        assert!(unsafe { too_many.checked_slice() }.is_none());
        // SAFETY: as above; `as_slice` degrades to empty instead of walking.
        assert!(unsafe { too_many.as_slice() }.is_empty());

        let null = MemoryMapInfo { regions: 0, count: 4 };
        // SAFETY: null is rejected before any dereference.
        assert!(unsafe { null.checked_slice() }.is_none());

        let misaligned = MemoryMapInfo { regions: ptr + 1, count: 4 };
        // SAFETY: rejected on alignment before any dereference.
        assert!(unsafe { misaligned.checked_slice() }.is_none());

        let exhausted = MemoryMapInfo { regions: ptr, count: u64::MAX };
        // SAFETY: rejected by MAX_REGIONS; this is the case that used to build a
        // 2^64-element slice.
        assert!(unsafe { exhausted.checked_slice() }.is_none());
    }

    #[test]
    fn bootinfo_validation_bounds_the_declared_size() {
        let mut info = BootInfo::empty();
        assert!(!info.is_valid()); // magic not set yet
        info.magic = BOOTINFO_MAGIC;
        assert!(info.is_valid());

        info.size = (core::mem::size_of::<BootInfo>() - 1) as u32;
        assert!(!info.is_valid(), "size smaller than the structure must fail");

        info.size = 1024 * 1024;
        assert!(!info.is_valid(), "a megabyte-sized BootInfo is nonsense");
    }
}
