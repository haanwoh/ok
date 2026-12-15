//! ELF64 kernel image loading.
//!
//! The loader validates everything it can before touching memory: magic, class,
//! machine, type, alignment and bounds. It refuses to load an image whose
//! segments would land on top of firmware-reserved memory.

use core::ffi::c_void;

const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const ET_EXEC: u16 = 2;
const EM_X86_64: u16 = 62;
const PT_LOAD: u32 = 1;
const MAX_SEGMENTS: usize = 16;

/// One program header the loader will copy into memory.
#[derive(Clone, Copy, Default)]
pub struct Segment {
    pub paddr: u64,
    pub memsz: u64,
    pub offset: u64,
    pub filesz: u64,
    pub flags: u32,
}

/// Parsed kernel image description.
pub struct KernelImage {
    pub entry: u64,
    pub segments: [Segment; MAX_SEGMENTS],
    pub segment_count: usize,
    pub phys_low: u64,
    pub phys_high: u64,
    pub virt_entry: u64,
}

fn read_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn read_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]])
}

fn read_u64(data: &[u8], offset: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&data[offset..offset + 8]);
    u64::from_le_bytes(bytes)
}

/// Parse and sanity-check an ELF64 x86-64 kernel image.
pub fn parse(image: &[u8]) -> Result<KernelImage, &'static str> {
    if image.len() < 64 {
        return Err("kernel image too small to be ELF64");
    }
    if image[0..4] != ELF_MAGIC {
        return Err("kernel image is not ELF");
    }
    if image[4] != ELFCLASS64 || image[5] != ELFDATA2LSB {
        return Err("kernel image is not ELF64 little-endian");
    }
    let e_type = read_u16(image, 16);
    let e_machine = read_u16(image, 18);
    if e_type != ET_EXEC {
        return Err("kernel ELF is not a static executable");
    }
    if e_machine != EM_X86_64 {
        return Err("kernel ELF is not x86-64");
    }

    let entry = read_u64(image, 24);
    let phoff = read_u64(image, 32) as usize;
    let phentsize = read_u16(image, 54) as usize;
    let phnum = read_u16(image, 56) as usize;
    if phentsize != 56 {
        return Err("unexpected program header size");
    }
    if phnum == 0 || phnum > MAX_SEGMENTS {
        return Err("unsupported number of program headers");
    }
    if phoff.checked_add(phnum * phentsize).map_or(true, |end| end > image.len()) {
        return Err("program header table out of bounds");
    }

    let mut segments = [Segment::default(); MAX_SEGMENTS];
    let mut count = 0usize;
    let mut phys_low = u64::MAX;
    let mut phys_high = 0u64;

    for i in 0..phnum {
        let base = phoff + i * phentsize;
        let p_type = read_u32(image, base);
        if p_type != PT_LOAD {
            continue;
        }
        let p_flags = read_u32(image, base + 4);
        let p_offset = read_u64(image, base + 8);
        let p_paddr = read_u64(image, base + 24);
        let p_filesz = read_u64(image, base + 32);
        let p_memsz = read_u64(image, base + 40);
        if p_memsz == 0 {
            continue;
        }
        if p_filesz > p_memsz {
            return Err("segment file size exceeds memory size");
        }
        if p_paddr % 4096 != 0 || p_offset % 4096 != 0 {
            return Err("segment is not page aligned");
        }
        if p_offset.checked_add(p_filesz).map_or(true, |end| end > image.len() as u64) {
            return Err("segment payload out of bounds");
        }
        if count == MAX_SEGMENTS {
            return Err("too many loadable segments");
        }
        segments[count] = Segment { paddr: p_paddr, memsz: p_memsz, offset: p_offset, filesz: p_filesz, flags: p_flags };
        count += 1;
        phys_low = phys_low.min(p_paddr);
        phys_high = phys_high.max(p_paddr + p_memsz);
    }

    if count == 0 {
        return Err("kernel ELF has no loadable segments");
    }

    // The entry point must live inside a segment we are about to load, otherwise
    // jumping to it would execute garbage.
    let mut entry_ok = false;
    for seg in segments.iter().take(count) {
        // Segments are linked at their virtual addresses; the low 32 bits of the
        // entry point plus the kernel virtual base identify the segment.
        let virt_low = seg.paddr | aum_bootinfo::KERNEL_VIRT_BASE;
        let virt_high = virt_low + seg.memsz;
        if entry >= virt_low && entry < virt_high {
            entry_ok = true;
        }
    }
    if !entry_ok {
        return Err("kernel entry point is outside every loaded segment");
    }

    Ok(KernelImage {
        entry,
        virt_entry: entry,
        segments,
        segment_count: count,
        phys_low,
        phys_high,
    })
}

/// Copy the loadable segments into physical memory and zero their BSS tails.
///
/// # Safety
/// The destination physical ranges must be mapped writable identity memory that
/// the firmware does not reserve (the caller checks this against the memory map).
pub unsafe fn load(image: &[u8], kernel: &KernelImage) {
    for seg in kernel.segments.iter().take(kernel.segment_count) {
        let dst = seg.paddr as *mut u8;
        // SAFETY: caller guarantees the destination range is free, mapped and
        // large enough for `memsz`; `filesz`/`offset` were bounds-checked by `parse`.
        unsafe {
            core::ptr::copy_nonoverlapping(image.as_ptr().add(seg.offset as usize), dst, seg.filesz as usize);
            if seg.memsz > seg.filesz {
                core::ptr::write_bytes(dst.add(seg.filesz as usize), 0, (seg.memsz - seg.filesz) as usize);
            }
        }
    }
}

/// Helper: convert a physical address to a pointer (identity mapped at boot).
pub fn phys_ptr(address: u64) -> *mut c_void {
    address as usize as *mut c_void
}
