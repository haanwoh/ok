//! Global Descriptor Table.
//!
//! In long mode segmentation is vestigial except for CS.DPL/CS.L and the
//! FS/GS base, but the CPU still requires a valid GDT to load CS/DS/SS and to
//! host the TSS (needed later for IST stacks and ring transitions). We install a
//! minimal, explicit flat model: ring-0 code and data plus a 16 KiB TSS so
//! double faults and future user-mode entries have a known stack.

use core::arch::asm;
use core::mem::size_of;

/// Selector values (byte offsets into the GDT).
pub const KERNEL_CODE: u16 = 0x08;
pub const KERNEL_DATA: u16 = 0x10;
pub const TSS_SELECTOR: u16 = 0x18;

const GDT_LEN: usize = 5; // null, kcode, kdata, tss low, tss high

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct DescriptorPointer {
    limit: u16,
    base: u64,
}

#[repr(C, packed)]
struct Tss {
    reserved0: u32,
    rsp0: u64,
    rsp1: u64,
    rsp2: u64,
    reserved1: u64,
    ist: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    iomap_base: u16,
}

impl Tss {
    const fn new() -> Self {
        Self {
            reserved0: 0,
            rsp0: 0,
            rsp1: 0,
            rsp2: 0,
            reserved1: 0,
            ist: [0; 7],
            reserved2: 0,
            reserved3: 0,
            iomap_base: size_of::<Self>() as u16, // no I/O bitmap
        }
    }
}

static mut TSS: Tss = Tss::new();
static mut GDT: [u64; GDT_LEN] = [0; GDT_LEN];

/// Build a flat 4 GiB code/data descriptor.
///
/// 64-bit descriptor layout: limit[15:0], base[39:16], access[47:40],
/// limit[51:48], flags[55:52] (G|D/B|L|AVL), base[63:56].
const fn code_data_descriptor(access: u8, flags: u8) -> u64 {
    0xFFFF
        | ((access as u64) << 40)
        | (0xF << 48) // limit high nibble: 0xFFFFF with G=1 -> 4 GiB
        | (((flags as u64) & 0xF) << 52)
}

/// Build the two halves of a 64-bit TSS descriptor.
const fn tss_descriptor(base: u64, limit: u32) -> [u64; 2] {
    let mut low: u64 = 0;
    low |= (limit as u64) & 0xFFFF;
    low |= (base & 0xFFFFFF) << 16;
    low |= 0x89u64 << 40; // present, type = available 64-bit TSS
    low |= (((limit as u64) >> 16) & 0xF) << 48;
    low |= ((base >> 24) & 0xFF) << 56;
    let high: u64 = (base >> 32) & 0xFFFF_FFFF;
    [low, high]
}

/// Install the GDT and TSS and reload all segment selectors.
///
/// # Safety
/// Must run once in ring 0 with a valid stack; invalidates all other segment
/// caches, so it must not be called while code is executing from a descriptor
/// table it replaces.
pub unsafe fn init() {
    // SAFETY: single-threaded early boot; we own these statics.
    unsafe {
        let tss_base = core::ptr::addr_of!(TSS) as u64;
        let tss_limit = (size_of::<Tss>() - 1) as u32;
        let tss = tss_descriptor(tss_base, tss_limit);

        GDT[0] = 0;
        // 0x9A: present, DPL 0, code, exec/read.  Flags 0xA: G=1, L=1 (64-bit code).
        GDT[1] = code_data_descriptor(0x9A, 0xA);
        // 0x92: present, DPL 0, data, read/write. Flags 0xC: G=1, D/B=1.
        GDT[2] = code_data_descriptor(0x92, 0xC);
        GDT[3] = tss[0];
        GDT[4] = tss[1];

        let ptr = DescriptorPointer {
            limit: (size_of::<[u64; GDT_LEN]>() - 1) as u16,
            base: core::ptr::addr_of!(GDT) as u64,
        };
        asm!(
            "lgdt [{ptr}]",
            // Reload CS with a far return to the kernel code selector.
            "push {code}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            // In long mode only `mov Sreg, r/m16` is architectural for ds/es/ss.
            "mov ax, {data}",
            "mov ds, ax",
            "mov es, ax",
            "mov fs, ax",
            "mov gs, ax",
            "mov ss, ax",
            ptr = in(reg) &ptr,
            code = in(reg) KERNEL_CODE as u64,
            data = const KERNEL_DATA,
            tmp = out(reg) _,
            options(preserves_flags),
        );

        // Load the task register with our TSS.
        asm!("mov ax, {sel}", "ltr ax", sel = const TSS_SELECTOR, options(nomem, nostack, preserves_flags));
    }
}

/// Set the ring-0 stack pointer the CPU loads on privilege transitions.
///
/// # Safety
/// `rsp0` must point to the top of a writable, page-aligned kernel stack.
pub unsafe fn set_kernel_stack(rsp0: u64) {
    // SAFETY: caller supplies a valid stack; single writer during early boot.
    unsafe { TSS.rsp0 = rsp0 };
}

/// Configure one Interrupt Stack Table entry (index 0..=6).
///
/// # Safety
/// `top` must be the top of a writable stack that is never used elsewhere.
pub unsafe fn set_ist(index: usize, top: u64) {
    assert!(index < 7);
    // SAFETY: index bounds-checked above.
    unsafe { TSS.ist[index] = top };
}
