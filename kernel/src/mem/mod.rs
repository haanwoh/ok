//! Kernel memory management.
//!
//! Milestone 2 starts with the physical frame allocator: the kernel takes the
//! firmware memory map, frees exactly the regions the firmware says are
//! conventional memory, reserves everything it must keep, and then serves 4 KiB
//! frames out of that pool.
//!
//! The policy lives in `aum_mem` (a pure, host-tested crate); this module owns
//! the kernel's static bitmaps and the boot-time translation of the ACPI/UEFI
//! memory descriptors into allocator calls.
//!
//! Known limitation (documented in `KNOWN_ISSUES.md`): the bitmaps cover the
//! first 4 GiB of physical address space. Memory above that is not lost — it is
//! simply not handed out until the direct map exists (P5b), which is when the
//! bitmap storage itself becomes heap-allocated and the cap disappears.

pub mod kheap;

use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicBool, Ordering};

use aum_mem::{FrameAllocator, FreeError, Stats, PAGE_SIZE};
use aum_bootinfo::{MemoryRegion, RegionKind};

use crate::boot::Handoff;
use crate::kprintln;

/// Highest physical address the boot allocator tracks.
pub const MAX_TRACKED_PHYS: u64 = 4 << 30;
const FRAMES: usize = (MAX_TRACKED_PHYS / PAGE_SIZE) as usize;
const BITMAP_BYTES: usize = FRAMES / 8;

/// One bit per frame: "not available" (reserved by firmware or allocated).
static mut USED_BITS: [u8; BITMAP_BYTES] = [0; BITMAP_BYTES];
/// One bit per frame: "handed out by `alloc`, therefore legally freeable".
static mut OWNED_BITS: [u8; BITMAP_BYTES] = [0; BITMAP_BYTES];

/// The boot allocator. `None` until [`init`] runs.
static mut ALLOCATOR: Option<FrameAllocator<'static>> = None;

/// Result of bringing the allocator up, reported in the boot log.
#[derive(Debug, Clone, Copy)]
pub struct Summary {
    pub stats: Stats,
    pub skipped_bytes: u64,
    pub usable_regions: usize,
}

/// Initialise the frame allocator from the validated boot handoff.
///
/// # Safety
/// Must be called once, from `kmain`, before any other subsystem allocates, with
/// interrupts disabled. The bitmaps are kernel statics; the `'static` slices
/// handed to the allocator alias them, which is sound only under that
/// single-initialisation contract (and because the allocator is the only owner
/// afterwards).
pub unsafe fn init(handoff: &Handoff) -> Summary {
    // SAFETY: see the function contract — one initialisation, no aliasing.
    let used = unsafe { &mut *addr_of_mut!(USED_BITS) };
    let owned = unsafe { &mut *addr_of_mut!(OWNED_BITS) };
    let mut alloc = FrameAllocator::new(used, owned, 0);

    let mut usable_regions = 0usize;
    let mut skipped_bytes = 0u64;
    for region in handoff.regions {
        if region.kind != RegionKind::Usable as u32 {
            continue;
        }
        usable_regions += 1;
        let start = region.phys;
        let end = region.end();
        if start >= MAX_TRACKED_PHYS {
            skipped_bytes += region.len;
            continue;
        }
        let tracked_end = end.min(MAX_TRACKED_PHYS);
        alloc.mark_free(start, tracked_end - start);
        if end > MAX_TRACKED_PHYS {
            skipped_bytes += end - MAX_TRACKED_PHYS;
        }
    }

    // Everything below is already reserved by construction (default-deny), but
    // reserving explicitly documents the invariant and protects against a
    // firmware map that claims our own image as usable.
    // The first frame is never allocatable. It holds the real-mode IVT/BDA that
    // firmware may still touch, and "address zero" is a terrible value to see
    // returning from an allocator (it is indistinguishable from a sentinel).
    alloc.mark_used(0, PAGE_SIZE as u64);

    let kernel = handoff.kernel_phys;
    let kernel_len = handoff.kernel_size;
    alloc.mark_used(kernel, kernel_len);
    alloc.mark_used(handoff.bootinfo_addr, handoff.bootinfo_size);
    if handoff.framebuffer.is_valid() {
        let fb_bytes = handoff.framebuffer.stride as u64 * handoff.framebuffer.height as u64;
        alloc.mark_used(handoff.framebuffer.address, fb_bytes);
    }

    let stats = alloc.stats();
    // SAFETY: single-threaded initialisation; the allocator is stored exactly once.
    unsafe { *addr_of_mut!(ALLOCATOR) = Some(alloc) };

    Summary { stats, skipped_bytes, usable_regions }
}

/// Serialises frame-allocator access once tasks exist.
static LOCKED: AtomicBool = AtomicBool::new(false);

/// Access the boot allocator. Halts the machine if called before [`init`].
///
/// Interrupts are masked across the critical section (the saved flag state is
/// restored afterwards) so an interrupt handler cannot interleave with an
/// allocation, and a task cannot be switched out mid-update. Tasks are
/// cooperative today, but the lock keeps the invariant local instead of relying
/// on that.
fn with_allocator<R>(f: impl FnOnce(&mut FrameAllocator<'static>) -> R) -> R {
    // SAFETY: single CPU; the lock plus masked interrupts make the section atomic
    // with respect to both interrupt handlers and task switches.
    unsafe {
        let was_enabled = crate::arch::interrupt::disable_save();
        while LOCKED.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        let slot = addr_of_mut!(ALLOCATOR);
        let result = match &mut *slot {
            Some(alloc) => Some(f(alloc)),
            None => None,
        };
        LOCKED.store(false, Ordering::Release);
        crate::arch::interrupt::restore(was_enabled);
        match result {
            Some(value) => value,
            None => {
                crate::kprintln!("[mem] FATAL: frame allocator used before init");
                crate::klog::flush();
                crate::arch::cpu::park()
            }
        }
    }
}

/// Allocate one 4 KiB frame. Returns its physical address.
pub fn alloc_frame() -> Option<u64> {
    with_allocator(|alloc| alloc.alloc())
}

/// Allocate `count` physically contiguous frames (for DMA buffers, page tables).
pub fn alloc_contiguous(count: usize) -> Option<u64> {
    with_allocator(|alloc| alloc.alloc_contiguous(count))
}

/// Release a frame previously returned by [`alloc_frame`] / [`alloc_contiguous`].
pub fn free_frame(phys: u64) -> Result<(), FreeError> {
    with_allocator(|alloc| alloc.free(phys))
}

/// Release `count` contiguous frames starting at `phys`, as returned by
/// [`alloc_contiguous`]. Partial failure is possible but reported: the frames
/// released before the error stay released.
pub fn free_contiguous(phys: u64, count: usize) -> Result<(), FreeError> {
    for i in 0..count {
        free_frame(phys + (i as u64) * PAGE_SIZE as u64)?;
    }
    Ok(())
}

/// Current statistics.
pub fn stats() -> Stats {
    with_allocator(|alloc| alloc.stats())
}

/// Boot-time self test: prove the allocator hands out unique frames from
/// allocatable memory, that reservations are respected, and that the pool is
/// restored exactly afterwards.
///
/// Returns `Ok(frames)` with the number of frames exercised, or `Err(reason)`
/// describing the first violation.
pub fn self_test(handoff: &Handoff) -> Result<usize, &'static str> {
    const COUNT: usize = 1024;
    let before = stats();
    if before.free_pages < COUNT {
        return Err("not enough free frames for the self test");
    }

    let mut addresses = [0u64; COUNT];
    for slot in addresses.iter_mut() {
        let frame = alloc_frame().ok_or("allocator ran dry during the self test")?;
        if frame % PAGE_SIZE != 0 {
            return Err("allocator returned a misaligned frame");
        }
        if overlaps(frame, handoff.kernel_phys, handoff.kernel_size) {
            return Err("allocator returned a frame inside the kernel image");
        }
        if overlaps(frame, handoff.bootinfo_addr, handoff.bootinfo_size) {
            return Err("allocator returned a frame holding BootInfo");
        }
        if handoff.framebuffer.is_valid() {
            let fb_bytes = handoff.framebuffer.stride as u64 * handoff.framebuffer.height as u64;
            if overlaps(frame, handoff.framebuffer.address, fb_bytes) {
                return Err("allocator returned a frame inside the framebuffer");
            }
        }
        *slot = frame;
    }

    // Uniqueness: the batch is only 1024 entries, so an O(n^2) sweep is fine and
    // avoids depending on any allocation to sort.
    for i in 0..COUNT {
        for j in (i + 1)..COUNT {
            if addresses[i] == addresses[j] {
                return Err("allocator returned the same frame twice");
            }
        }
    }

    let during = stats();
    if during.free_pages != before.free_pages - COUNT {
        return Err("free-frame accounting is wrong after allocating");
    }

    for &frame in addresses.iter() {
        free_frame(frame).map_err(|_| "freeing a returned frame failed")?;
    }
    if free_frame(addresses[0]) != Err(FreeError::NotAllocated) {
        return Err("double free was not rejected");
    }

    let after = stats();
    if after.free_pages != before.free_pages {
        return Err("free-frame accounting is wrong after freeing");
    }
    Ok(COUNT)
}

#[inline]
fn overlaps(addr: u64, start: u64, len: u64) -> bool {
    addr < start + len && start < addr + PAGE_SIZE
}

/// Print the allocator state for the boot log.
pub fn log_summary(summary: &Summary) {
    kprintln!(
        "[mem] pmm: {} frames tracked ({} MiB), {} free ({} MiB) from {} usable regions",
        summary.stats.total_pages,
        summary.stats.tracked_bytes / (1024 * 1024),
        summary.stats.free_pages,
        summary.stats.free_bytes / (1024 * 1024),
        summary.usable_regions
    );
    if summary.skipped_bytes > 0 {
        kprintln!(
            "[mem] pmm: {} MiB above {:#x} not tracked yet (needs the direct map)",
            summary.skipped_bytes / (1024 * 1024),
            MAX_TRACKED_PHYS
        );
    }
}

/// Convenience wrapper used by `kmain`: initialise, log, self-test, log.
///
/// # Safety
/// Same contract as [`init`].
pub unsafe fn bring_up(handoff: &Handoff) -> Summary {
    // SAFETY: forwarded from the caller (one-time, interrupts off).
    let summary = unsafe { init(handoff) };
    log_summary(&summary);
    match self_test(handoff) {
        Ok(count) => kprintln!("[mem] pmm self-test passed: {count} frames alloc/free, no aliasing"),
        Err(reason) => {
            kprintln!("[mem] FATAL: pmm self-test failed: {reason}");
            crate::klog::flush();
            crate::arch::cpu::park();
        }
    }

    // The heap needs the frame allocator, so it is part of memory bring-up.
    let heap = match kheap::init(kheap::HEAP_BYTES) {
        Ok(heap) => heap,
        Err(reason) => {
            kprintln!("[mem] FATAL: heap init failed: {reason}");
            crate::klog::flush();
            crate::arch::cpu::park();
        }
    };
    kheap::log(&heap);
    match kheap::self_test() {
        Ok(()) => kprintln!("[mem] heap self-test passed: Box/Vec/String allocate and free cleanly"),
        Err(reason) => {
            kprintln!("[mem] FATAL: heap self-test failed: {reason}");
            crate::klog::flush();
            crate::arch::cpu::park();
        }
    }
    summary
}

const _: () = assert!(
    BITMAP_BYTES * 8 == FRAMES,
    "bitmap must cover exactly the tracked frames"
);

/// Helper for diagnostics: is this address inside any usable region of the map?
pub fn is_usable(regions: &[MemoryRegion], addr: u64) -> bool {
    regions
        .iter()
        .any(|r| r.kind == RegionKind::Usable as u32 && addr >= r.phys && addr < r.end())
}
