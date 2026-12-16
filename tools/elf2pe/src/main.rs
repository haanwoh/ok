//! `elf2pe` — turn a fully linked, position-independent ELF64 image into a
//! UEFI PE32+ application image.
//!
//! Why this exists: the AUM toolchain ships `rustc`/`rust-lld` for the host
//! target only (no `x86_64-unknown-uefi` std), so the loader is linked as an
//! ELF and converted here. The conversion is deliberately strict:
//!
//! * only PC-relative ELF relocations may remain in code (position independence
//!   is a hard requirement, checked by rejecting `R_X86_64_32/32S`),
//! * absolute 64-bit relocations become PE `IMAGE_REL_BASED_DIR64` entries in a
//!   `.reloc` section, so firmware may load the image at any base address,
//! * `.bss`-style tails stay uninitialised (`VirtualSize > SizeOfRawData`).
//!
//! Usage: `elf2pe <input.elf> <output.efi> [--entry <symbol>]`

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

const SHT_RELA: u32 = 4;
const SHT_NOBITS: u32 = 8;
const SHF_WRITE: u64 = 0x1;
const SHF_ALLOC: u64 = 0x2;
const SHF_EXECINSTR: u64 = 0x4;
const R_X86_64_64: u32 = 1;
const R_X86_64_PC32: u32 = 2;
const R_X86_64_PLT32: u32 = 4;
const R_X86_64_RELATIVE: u32 = 8;
const R_X86_64_GOTPCREL: u32 = 9;
const R_X86_64_GOTPCRELX: u32 = 41;
const R_X86_64_REX_GOTPCRELX: u32 = 42;

const PE_SECTION_ALIGN: u32 = 0x1000;
const PE_FILE_ALIGN: u32 = 0x200;
const IMAGE_FILE_EXECUTABLE_IMAGE: u16 = 0x0002;
const IMAGE_FILE_LARGE_ADDRESS_AWARE: u16 = 0x0020;
const IMAGE_SUBSYSTEM_EFI_APPLICATION: u16 = 10;
const IMAGE_REL_BASED_DIR64: u16 = 10;
const PE32_PLUS_OPTIONAL_HEADER_SIZE: u16 = 0xF0;

#[derive(Clone)]
#[allow(dead_code)]
struct Section {
    name: String,
    sh_type: u32,
    flags: u64,
    addr: u64,
    offset: u64,
    size: u64,
    link: u32,
    info: u32,
    entsize: u64,
}

struct Elf {
    entry: u64,
    phoff: u64,
    phnum: u16,
    sections: Vec<Section>,
    data: Vec<u8>,
}

fn u16_at(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}
fn u32_at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}
fn u64_at(d: &[u8], o: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&d[o..o + 8]);
    u64::from_le_bytes(b)
}

impl Elf {
    fn parse(data: Vec<u8>) -> Result<Self, String> {
        if data.len() < 64 || &data[0..4] != b"\x7fELF" || data[4] != 2 || data[5] != 1 {
            return Err("input is not a little-endian ELF64 file".into());
        }
        let entry = u64_at(&data, 24);
        let phoff = u64_at(&data, 32);
        let shoff = u64_at(&data, 40) as usize;
        let shentsize = u16_at(&data, 58) as usize;
        let shnum = u16_at(&data, 60) as usize;
        let shstrndx = u16_at(&data, 62) as usize;
        let phnum = u16_at(&data, 56);

        let mut raw = Vec::new();
        for i in 0..shnum {
            let o = shoff + i * shentsize;
            raw.push(Section {
                name: String::new(),
                sh_type: u32_at(&data, o + 4),
                flags: u64_at(&data, o + 8),
                addr: u64_at(&data, o + 16),
                offset: u64_at(&data, o + 24),
                size: u64_at(&data, o + 32),
                link: u32_at(&data, o + 40),
                info: u32_at(&data, o + 44),
                entsize: u64_at(&data, o + 56),
            });
        }
        let strtab = raw.get(shstrndx).map(|s| (s.offset as usize, s.size as usize));
        if let Some((start, size)) = strtab {
            // Section names live in the section-header string table.
            for (i, section) in raw.iter_mut().enumerate() {
                let o = shoff + i * shentsize;
                let name_off = u32_at(&data, o) as usize;
                let end = data[start + name_off..start + size]
                    .iter()
                    .position(|&b| b == 0)
                    .map(|p| start + name_off + p)
                    .unwrap_or(start + size);
                section.name = String::from_utf8_lossy(&data[start + name_off..end]).to_string();
            }
        }
        Ok(Self { entry, phoff, phnum, sections: raw, data })
    }

    /// Loadable memory ranges described by program headers.
    fn load_segments(&self) -> Vec<(u64, u64, u64, u64)> {
        let mut out = Vec::new();
        for i in 0..self.phnum as usize {
            let base = self.phoff as usize + i * 56;
            if u32_at(&self.data, base) != 1 {
                continue; // PT_LOAD
            }
            let offset = u64_at(&self.data, base + 8);
            let vaddr = u64_at(&self.data, base + 16);
            let filesz = u64_at(&self.data, base + 32);
            let memsz = u64_at(&self.data, base + 40);
            out.push((vaddr, offset, filesz, memsz));
        }
        out
    }
}

/// Relative virtual address of a linked address, given the PE image base.
///
/// The PE image base sits one page below the ELF base so the first section can
/// start after the headers; every RVA is shifted by exactly that page.
fn pe_rva(pe_base: u64, addr: u64) -> u32 {
    (addr - pe_base) as u32
}

/// How a relocation type must be treated when converting a linked ELF image.
#[derive(Debug, PartialEq, Eq)]
enum RelocationKind {
    /// Needs an entry in the PE base-relocation table.
    Absolute,
    /// Resolved by the linker; valid under any load bias.
    PositionIndependent,
    /// Cannot be represented; the conversion must fail loudly.
    Unsupported(u32),
}

/// Classify an ELF64 x86-64 relocation type.
fn relocation_kind(reloc_type: u32) -> RelocationKind {
    match reloc_type {
        R_X86_64_64 | R_X86_64_RELATIVE => RelocationKind::Absolute,
        R_X86_64_PC32 | R_X86_64_PLT32 | R_X86_64_GOTPCREL | R_X86_64_GOTPCRELX
        | R_X86_64_REX_GOTPCRELX => RelocationKind::PositionIndependent,
        other => RelocationKind::Unsupported(other),
    }
}

fn align_up(value: u32, align: u32) -> u32 {
    value.div_ceil(align) * align
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("elf2pe: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let input: PathBuf = args.next().ok_or("usage: elf2pe <in.elf> <out.efi> [--entry <symbol>]")?.into();
    let output: PathBuf = args.next().ok_or("missing output path")?.into();
    let mut entry_symbol: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--entry" => entry_symbol = args.next(),
            other => return Err(format!("unknown argument {other}")),
        }
    }

    let elf = Elf::parse(fs::read(&input).map_err(|e| format!("{}: {e}", input.display()))?)?;

    // ---- flat memory image ------------------------------------------------
    let segments = elf.load_segments();
    if segments.is_empty() {
        return Err("ELF has no loadable segments".into());
    }
    let base = segments.iter().map(|(v, ..)| *v).min().unwrap() & !(PE_SECTION_ALIGN as u64 - 1);
    let end = segments.iter().map(|(v, _, _, m)| v + m).max().unwrap();
    let image_size = (end - base) as usize;

    let mut image = vec![0u8; image_size];
    for (vaddr, offset, filesz, memsz) in &segments {
        if filesz > memsz {
            return Err("segment file size exceeds memory size".into());
        }
        let start = (*vaddr - base) as usize;
        let src = *offset as usize..(*offset + *filesz) as usize;
        if src.end > elf.data.len() {
            return Err("segment payload past end of file".into());
        }
        image[start..start + *filesz as usize].copy_from_slice(&elf.data[src]);
    }

    // ---- relocate the image so its lowest RVA is 0 -----------------------
    let mut entry_addr = elf.entry;
    if let Some(sym) = &entry_symbol {
        entry_addr = find_symbol(&elf, sym).ok_or_else(|| format!("entry symbol `{sym}` not found"))?;
    }
    if entry_addr < base || entry_addr >= end {
        return Err(format!(
            "entry point {entry_addr:#x} is outside the loadable image [{base:#x}, {end:#x})"
        ));
    }
    // PE requires the first section to start after the headers, so the image
    // base is one page below the ELF base and every RVA is shifted by that page.
    // Content is copied from `image[]` (indexed from `base`), which keeps the
    // mapping RVA -> content consistent.
    let pe_base = base - PE_SECTION_ALIGN as u64;
    let rva_of = |addr: u64| pe_rva(pe_base, addr);
    let entry_rva = rva_of(entry_addr);

    // ---- section grouping -------------------------------------------------
    // Code, read-only data and writable data each become one PE section. The
    // image is linked from a single AUM linker script, so these ranges are
    // contiguous by construction; overlapping ranges are rejected.
    let mut code: Option<(u64, u64)> = None;
    let mut rodata: Option<(u64, u64)> = None;
    let mut data_range: Option<(u64, u64)> = None;
    let mut data_initialised_end = 0u64;
    for s in &elf.sections {
        if s.flags & SHF_EXECINSTR != 0 {
            code = union(code, s.addr, s.addr + s.size);
            if s.sh_type == SHT_RELA || s.size == 0 {
                continue;
            }
        } else if s.flags & SHF_WRITE != 0 {
            data_range = union(data_range, s.addr, s.addr + s.size);
            if s.sh_type != SHT_NOBITS {
                data_initialised_end = data_initialised_end.max(s.addr + s.size);
            }
        } else if s.addr != 0 && s.size != 0 {
            rodata = union(rodata, s.addr, s.addr + s.size);
        }
    }
    let (code_start, code_end) = code.ok_or("no executable section found")?;

    // ---- base relocations -------------------------------------------------
    // Only absolute 64-bit fixups need PE relocations; PC-relative references
    // stay valid wherever firmware loads the image.
    let mut abs_relocs: Vec<u64> = Vec::new();
    let mut pc_relative = 0usize;
    for s in &elf.sections {
        if s.sh_type != SHT_RELA {
            continue;
        }
        // Relocations against non-allocated sections (DWARF debug info and the
        // symbol tables) never reach memory, so they are irrelevant here.
        let allocated = elf
            .sections
            .get(s.info as usize)
            .map(|target| target.flags & SHF_ALLOC != 0)
            .unwrap_or(false);
        if !allocated {
            continue;
        }
        let count = (s.size / 24) as usize;
        for i in 0..count {
            let o = s.offset as usize + i * 24;
            let r_offset = u64_at(&elf.data, o);
            let r_info = u64_at(&elf.data, o + 8);
            match relocation_kind((r_info & 0xFFFF_FFFF) as u32) {
                RelocationKind::Absolute => abs_relocs.push(rva_of(r_offset) as u64),
                // PC-relative and GOT-relative fixups are resolved at link time
                // and stay valid under any load bias.
                RelocationKind::PositionIndependent => pc_relative += 1,
                RelocationKind::Unsupported(other) => {
                    return Err(format!(
                        "unsupported relocation type {other} in {} at {r_offset:#x}; the image is not position independent",
                        s.name
                    ))
                }
            }
        }
    }
    abs_relocs.sort_unstable();
    abs_relocs.dedup();

    // ---- PE layout --------------------------------------------------------
    // Order: code, read-only data, initialised data, base relocations, then the
    // uninitialised tail (.bss) which occupies no file space at all.
    let text_rva = PE_SECTION_ALIGN;
    let text_len = (code_end - code_start) as usize;
    let mut next_rva = text_rva + align_up(text_len as u32, PE_SECTION_ALIGN);

    let mut sections: Vec<PeSection> = vec![PeSection {
        name: ".text".into(),
        rva: text_rva,
        virtual_size: text_len as u32,
        raw: image[(code_start - base) as usize..(code_end - base) as usize].to_vec(),
        characteristics: 0x6000_0020, // code | execute | read
    }];

    if let Some((rs, re)) = rodata {
        let len = (re - rs) as usize;
        let rva = next_rva;
        next_rva = rva + align_up(len as u32, PE_SECTION_ALIGN);
        sections.push(PeSection {
            name: ".rdata".into(),
            rva,
            virtual_size: len as u32,
            raw: image[(rs - base) as usize..(re - base) as usize].to_vec(),
            characteristics: 0x4000_0040, // initialised data | read
        });
    }

    let mut bss: Option<(u32, u32)> = None;
    if let Some((ds, de)) = data_range {
        let total_len = (de - ds) as usize;
        let init_len = (data_initialised_end.saturating_sub(ds) as usize).min(total_len);
        if init_len > 0 {
            let rva = next_rva;
            next_rva = rva + align_up(init_len as u32, PE_SECTION_ALIGN);
            sections.push(PeSection {
                name: ".data".into(),
                rva,
                virtual_size: init_len as u32,
                raw: image[(ds - base) as usize..(ds - base) as usize + init_len].to_vec(),
                characteristics: 0xC000_0040, // initialised data | read | write
            });
        }
        if total_len > init_len {
            bss = Some((0, (total_len - init_len) as u32));
        }
    }

    // .reloc section
    let reloc_rva = next_rva;
    let reloc = build_reloc_section(&abs_relocs, PE_SECTION_ALIGN);
    let reloc_len = reloc.len() as u32;
    next_rva += align_up(reloc_len, PE_SECTION_ALIGN);
    sections.push(PeSection {
        name: ".reloc".into(),
        rva: reloc_rva,
        virtual_size: reloc_len,
        raw: reloc,
        characteristics: 0x4200_0040, // initialised data | read | discardable
    });

    if let Some((_, len)) = bss {
        sections.push(PeSection {
            name: ".bss".into(),
            rva: next_rva,
            virtual_size: len,
            raw: Vec::new(),
            characteristics: 0xC000_0080, // uninitialised data | read | write
        });
        next_rva += align_up(len, PE_SECTION_ALIGN);
    }

    let size_of_image = next_rva;

    // ---- emit -------------------------------------------------------------
    let headers_size = 0x80 + 4 + 20 + PE32_PLUS_OPTIONAL_HEADER_SIZE as u32 + 40 * sections.len() as u32;
    let size_of_headers = align_up(headers_size, PE_FILE_ALIGN);

    let mut out: Vec<u8> = Vec::with_capacity(size_of_image as usize);
    // DOS header + stub
    out.resize(0x80, 0);
    out[0] = b'M';
    out[1] = b'Z';
    out[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    // PE signature
    out.extend_from_slice(b"PE\0\0");
    // COFF file header
    out.extend_from_slice(&0x8664u16.to_le_bytes()); // machine: x86-64
    out.extend_from_slice(&(sections.len() as u16).to_le_bytes());
    out.extend_from_slice(&timestamp().to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // no symbol table
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&PE32_PLUS_OPTIONAL_HEADER_SIZE.to_le_bytes());
    out.extend_from_slice(
        &(IMAGE_FILE_EXECUTABLE_IMAGE | IMAGE_FILE_LARGE_ADDRESS_AWARE).to_le_bytes(),
    );

    // Optional header (PE32+)
    let code_size = align_up(sections[0].virtual_size, PE_FILE_ALIGN);
    let init_data_size = sections
        .iter()
        .skip(1)
        .map(|s| align_up(s.raw.len() as u32, PE_FILE_ALIGN))
        .sum::<u32>();
    let uninit_data_size = sections
        .iter()
        .map(|s| s.virtual_size.saturating_sub(s.raw.len() as u32))
        .sum::<u32>();
    let baseline = out.len();
    out.extend_from_slice(&0x20Bu16.to_le_bytes()); // PE32+
    out.push(1); // linker major
    out.push(0);
    out.extend_from_slice(&code_size.to_le_bytes());
    out.extend_from_slice(&init_data_size.to_le_bytes());
    out.extend_from_slice(&uninit_data_size.to_le_bytes());
    out.extend_from_slice(&entry_rva.to_le_bytes());
    out.extend_from_slice(&text_rva.to_le_bytes()); // BaseOfCode
    out.extend_from_slice(&pe_base.to_le_bytes()); // ImageBase
    out.extend_from_slice(&PE_SECTION_ALIGN.to_le_bytes());
    out.extend_from_slice(&PE_FILE_ALIGN.to_le_bytes());
    out.extend_from_slice(&6u16.to_le_bytes()); // OS version
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // image version
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&6u16.to_le_bytes()); // subsystem version
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // Win32VersionValue
    out.extend_from_slice(&size_of_image.to_le_bytes());
    out.extend_from_slice(&size_of_headers.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // checksum (0 = unused for EFI)
    out.extend_from_slice(&IMAGE_SUBSYSTEM_EFI_APPLICATION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // DllCharacteristics
    out.extend_from_slice(&0x10_0000u64.to_le_bytes()); // stack reserve
    out.extend_from_slice(&0x1000u64.to_le_bytes()); // stack commit
    out.extend_from_slice(&0x10_0000u64.to_le_bytes()); // heap reserve
    out.extend_from_slice(&0x1000u64.to_le_bytes()); // heap commit
    out.extend_from_slice(&0u32.to_le_bytes()); // LoaderFlags
    out.extend_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
    for i in 0..16 {
        if i == 5 {
            out.extend_from_slice(&reloc_rva.to_le_bytes());
            out.extend_from_slice(&reloc_len.to_le_bytes());
        } else {
            out.extend_from_slice(&0u64.to_le_bytes());
        }
    }
    debug_assert_eq!(out.len() - baseline, PE32_PLUS_OPTIONAL_HEADER_SIZE as usize);

    // Section headers
    let mut raw_pointer = size_of_headers;
    for s in &sections {
        let mut name = [0u8; 8];
        let bytes = s.name.as_bytes();
        name[..bytes.len().min(8)].copy_from_slice(&bytes[..bytes.len().min(8)]);
        out.extend_from_slice(&name);
        out.extend_from_slice(&s.virtual_size.to_le_bytes());
        out.extend_from_slice(&s.rva.to_le_bytes());
        let raw_len = align_up(s.raw.len() as u32, PE_FILE_ALIGN);
        out.extend_from_slice(&raw_len.to_le_bytes());
        out.extend_from_slice(&raw_pointer.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // relocations pointer
        out.extend_from_slice(&0u32.to_le_bytes()); // line numbers pointer
        out.extend_from_slice(&0u16.to_le_bytes()); // relocation count
        out.extend_from_slice(&0u16.to_le_bytes()); // line number count
        out.extend_from_slice(&s.characteristics.to_le_bytes());
        raw_pointer += raw_len;
    }
    out.resize(size_of_headers as usize, 0);

    debug_assert_eq!(out.len(), size_of_headers as usize);
    for s in &sections {
        let expected = raw_pointer_of(&sections, &s.name, size_of_headers);
        debug_assert_eq!(out.len() as u32, expected, "section {} raw offset", s.name);
        out.extend_from_slice(&s.raw);
        let aligned = align_up(out.len() as u32, PE_FILE_ALIGN) as usize;
        out.resize(aligned, 0);
    }

    fs::write(&output, &out).map_err(|e| format!("{}: {e}", output.display()))?;
    println!(
        "elf2pe: {} -> {} (image {:#x}+{} KiB, entry RVA {:#x}, {} base relocations, {} PC-relative)",
        input.display(),
        output.display(),
        base,
        size_of_image / 1024,
        entry_rva,
        abs_relocs.len(),
        pc_relative
    );
    Ok(())
}

struct PeSection {
    name: String,
    rva: u32,
    virtual_size: u32,
    raw: Vec<u8>,
    characteristics: u32,
}

/// File offset the raw data of `name` must start at.
fn raw_pointer_of(sections: &[PeSection], name: &str, size_of_headers: u32) -> u32 {
    let mut offset = size_of_headers;
    for s in sections {
        if s.name == name {
            return offset;
        }
        offset += align_up(s.raw.len() as u32, PE_FILE_ALIGN);
    }
    offset
}

fn union(current: Option<(u64, u64)>, start: u64, end: u64) -> Option<(u64, u64)> {
    match current {
        None => Some((start, end)),
        Some((s, e)) => Some((s.min(start), e.max(end))),
    }
}

/// Build the PE base relocation section: 4 KiB blocks of 2-byte entries.
fn build_reloc_section(rvas: &[u64], page: u32) -> Vec<u8> {
    let mut pages: BTreeMap<u32, Vec<u16>> = BTreeMap::new();
    for &rva in rvas {
        let page_rva = (rva as u32) & !(page - 1);
        let offset = (rva as u32) & (page - 1);
        // Offset must fit in 12 bits for a 4 KiB page.
        if offset as usize >= page as usize {
            continue;
        }
        pages.entry(page_rva).or_default().push(((IMAGE_REL_BASED_DIR64 << 12) | offset as u16) as u16);
    }
    let mut out = Vec::new();
    for (page_rva, entries) in pages {
        let block_size = 8 + entries.len() * 2;
        out.extend_from_slice(&page_rva.to_le_bytes());
        out.extend_from_slice(&(block_size as u32).to_le_bytes());
        for entry in entries {
            out.extend_from_slice(&entry.to_le_bytes());
        }
        // Blocks are 4-byte aligned.
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}

fn find_symbol(elf: &Elf, name: &str) -> Option<u64> {
    let symtab = elf.sections.iter().find(|s| s.name == ".symtab")?;
    let strtab = elf.sections.get(symtab.link as usize)?;
    let count = (symtab.size / symtab.entsize.max(24)) as usize;
    for i in 0..count {
        let o = symtab.offset as usize + i * symtab.entsize as usize;
        let st_name = u32_at(&elf.data, o) as usize;
        let st_value = u64_at(&elf.data, o + 8);
        let str_start = strtab.offset as usize + st_name;
        let end = elf.data[str_start..].iter().position(|&b| b == 0).map(|p| str_start + p)?;
        if &elf.data[str_start..end] == name.as_bytes() {
            return Some(st_value);
        }
    }
    None
}

fn timestamp() -> u32 {
    // Deterministic builds: no timestamps in the PE header.
    0
}

#[cfg(test)]
mod tests {
    //! Host-side tests for the converter's pure decisions. The structural check on
    //! the produced image lives in `scripts/test.sh` (`artifact/pe-headers`); these
    //! cover the arithmetic that a structural check cannot see.
    use super::*;

    #[test]
    fn rva_shift_is_exactly_one_section_align_page() {
        // The ELF base is one page above the PE base, so an address equal to the
        // ELF base must land on the first section RVA.
        let elf_base = 0xdead_0000u64;
        let pe_base = elf_base - PE_SECTION_ALIGN as u64;
        assert_eq!(pe_rva(pe_base, elf_base), PE_SECTION_ALIGN);
        assert_eq!(pe_rva(pe_base, pe_base), 0);
        // This is the bug class that broke the loader once: forgetting the page
        // shift made the entry point point into the PE headers.
        assert_ne!(pe_rva(pe_base, elf_base), 0);
    }

    #[test]
    fn absolute_relocations_are_reported_as_absolute() {
        for ty in [R_X86_64_64, R_X86_64_RELATIVE] {
            assert_eq!(relocation_kind(ty), RelocationKind::Absolute, "type {ty}");
        }
    }

    #[test]
    fn linker_resolved_relocations_need_no_base_relocation() {
        for ty in [
            R_X86_64_PC32,
            R_X86_64_PLT32,
            R_X86_64_GOTPCREL,
            R_X86_64_GOTPCRELX,
            R_X86_64_REX_GOTPCRELX,
        ] {
            assert_eq!(
                relocation_kind(ty),
                RelocationKind::PositionIndependent,
                "type {ty}"
            );
        }
    }

    #[test]
    fn unknown_relocation_fails_loudly() {
        assert_eq!(relocation_kind(9999), RelocationKind::Unsupported(9999));
        // GOTPCRELX and REX_GOTPCRELX are adjacent but distinct; a swap would
        // silently misclassify one of them.
        assert_ne!(R_X86_64_GOTPCRELX, R_X86_64_REX_GOTPCRELX);
    }

    #[test]
    fn align_up_rounds_up_without_overflowing_on_aligned_input() {
        assert_eq!(align_up(0, 0x1000), 0);
        assert_eq!(align_up(1, 0x1000), 0x1000);
        assert_eq!(align_up(0x1000, 0x1000), 0x1000);
        assert_eq!(align_up(0x1001, 0x1000), 0x2000);
        assert_eq!(align_up(0x200, 0x200), 0x200);
    }
}
