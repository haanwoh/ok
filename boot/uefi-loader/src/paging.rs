//! Boot page tables.
//!
//! Three mappings are built for handoff:
//!
//! * an identity map of the first 8 GiB (2 MiB pages) so the loader, the kernel
//!   image and the firmware-provided framebuffer stay addressable across the
//!   `CR3` switch;
//! * a higher-half direct map (HHDM) at `0xFFFF800000000000` covering the same
//!   8 GiB, so that `virt = phys + HHDM_BASE` works for every physical address
//!   the loader advertises — the offset in `BootInfo` is a promise, and the
//!   boot page tables now keep it. Both maps share one set of page tables.
//! * the kernel higher-half window at `0xFFFFFFFF80000000` mapping physical
//!   `0..16 MiB`, which is where the kernel ELF is linked.
//!
//! The kernel replaces these tables with its own memory manager later; they only
//! have to be correct for the first instructions of `kernel_entry`.

pub const PAGE_SIZE: usize = 4096;
pub const ENTRY_COUNT: usize = 512;

pub const FLAG_PRESENT: u64 = 1 << 0;
pub const FLAG_WRITABLE: u64 = 1 << 1;
pub const FLAG_PWT: u64 = 1 << 3;
pub const FLAG_PCD: u64 = 1 << 4;
pub const FLAG_LARGE: u64 = 1 << 7;
pub const FLAG_NX: u64 = 1 << 63;

/// Identity-mapped window: 8 GiB in 2 MiB pages.
const IDENT_PDPT_COUNT: usize = 8;
/// Kernel higher-half window: 16 MiB in 2 MiB pages.
const KERNEL_PD_COUNT: usize = 8;
/// PML4 slot used by the kernel half.
const KERNEL_PML4_SLOT: usize = 511;
/// PML4 slot of `HHDM_BASE` (`0xFFFF_8000_0000_0000` => index 256).
const HHDM_PML4_SLOT: usize = 256;
/// PDPT slot for `0xFFFFFFFF80000000` (bits 39:30 of the virtual address).
const KERNEL_PDPT_SLOT: usize = 510;
/// Offset that turns a physical address into its kernel virtual address.
pub const KERNEL_VIRT_OFFSET: u64 = aum_bootinfo::KERNEL_VIRT_BASE;

#[repr(C, align(4096))]
pub struct PageTable(pub [u64; ENTRY_COUNT]);

static mut PML4: PageTable = PageTable([0; ENTRY_COUNT]);
static mut IDENT_PDPT: PageTable = PageTable([0; ENTRY_COUNT]);
static mut IDENT_PD: [PageTable; IDENT_PDPT_COUNT] = [const { PageTable([0; ENTRY_COUNT]) }; IDENT_PDPT_COUNT];
static mut KERNEL_PDPT: PageTable = PageTable([0; ENTRY_COUNT]);
static mut KERNEL_PD: PageTable = PageTable([0; ENTRY_COUNT]);

fn table_ptr(table: &PageTable) -> u64 {
    table as *const PageTable as u64
}

/// Build the boot page tables.
///
/// Returns the physical address to load into `CR3`, or an error string when the
/// loader itself is outside the identity-mapped window (then the handoff would
/// fault on the first instruction after the switch).
///
/// # Safety
/// Must be called once, with interrupts disabled, before `ExitBootServices`.
pub unsafe fn build(loader_base: u64, loader_size: u64) -> Result<u64, &'static str> {
    // SAFETY: all statics touched here are loader-owned and exclusively used
    // during single-threaded boot.
    unsafe {
        let pml4 = &mut *core::ptr::addr_of_mut!(PML4);

        // ---- identity map -------------------------------------------------
        let ident_pdpt = &mut *core::ptr::addr_of_mut!(IDENT_PDPT);
        let ident_pds = &mut *core::ptr::addr_of_mut!(IDENT_PD);
        for (i, pd) in ident_pds.iter_mut().enumerate() {
            let base = (i as u64) * 1024 * 1024 * 1024;
            for (j, entry) in pd.0.iter_mut().enumerate() {
                *entry = (base + (j as u64) * 2 * 1024 * 1024) | FLAG_PRESENT | FLAG_WRITABLE | FLAG_LARGE;
            }
            ident_pdpt.0[i] = table_ptr(pd) | FLAG_PRESENT | FLAG_WRITABLE;
        }
        pml4.0[0] = table_ptr(ident_pdpt) | FLAG_PRESENT | FLAG_WRITABLE;

        // ---- higher-half direct map ---------------------------------------
        // `BootInfo::hhdm_offset` tells the kernel that `virt = phys + HHDM_BASE`
        // for every physical address it knows about. Sharing the identity-map
        // page tables keeps the promise at no additional cost.
        pml4.0[HHDM_PML4_SLOT] = table_ptr(ident_pdpt) | FLAG_PRESENT | FLAG_WRITABLE;

        // ---- kernel higher half -------------------------------------------
        let kernel_pdpt = &mut *core::ptr::addr_of_mut!(KERNEL_PDPT);
        let kernel_pd = &mut *core::ptr::addr_of_mut!(KERNEL_PD);
        for (i, entry) in kernel_pd.0.iter_mut().enumerate().take(KERNEL_PD_COUNT) {
            // NX is deliberately *not* set here: the window contains .text.
            *entry = ((i as u64) * 2 * 1024 * 1024) | FLAG_PRESENT | FLAG_WRITABLE | FLAG_LARGE;
        }
        kernel_pdpt.0[KERNEL_PDPT_SLOT] = table_ptr(kernel_pd) | FLAG_PRESENT | FLAG_WRITABLE;
        pml4.0[KERNEL_PML4_SLOT] = table_ptr(kernel_pdpt) | FLAG_PRESENT | FLAG_WRITABLE;

        // ---- sanity: the direct-map slot must match the advertised base -----
        if HHDM_PML4_SLOT != ((aum_bootinfo::HHDM_BASE >> 39) & 0x1FF) as usize {
            return Err("HHDM_BASE does not sit in the mapped PML4 slot");
        }

        // ---- sanity: the loader must survive the CR3 switch ---------------
        const IDENT_LIMIT: u64 = (IDENT_PDPT_COUNT as u64) * 1024 * 1024 * 1024;
        if loader_base + loader_size > IDENT_LIMIT {
            return Err("loader image lies outside the identity-mapped window");
        }

        // ---- framebuffer caching policy ------------------------------------
        // Scanout memory is written by the CPU and read by the display engine;
        // leaving it write-back is coherent on x86 and much faster than mapping
        // gigabytes of MMIO as uncached. Documented in docs/decisions.

        Ok(table_ptr(pml4))
    }
}

/// Number of bytes the identity map covers.
pub const fn identity_limit() -> u64 {
    (IDENT_PDPT_COUNT as u64) * 1024 * 1024 * 1024
}
