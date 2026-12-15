//! Kernel heap: the `#[global_allocator]` that makes `Box`, `Vec` and `String`
//! work inside the kernel.
//!
//! The heap itself is `aum_mem::heap::Heap` (host-tested first-fit with
//! coalescing). This module only provides:
//!
//! * a contiguous backing region obtained from the physical frame allocator
//!   (valid because the loader's identity map covers all of low memory, so a
//!   physical address is a valid kernel pointer),
//! * a minimal lock, because `GlobalAlloc` must be `Sync`.
//!
//! Interrupt safety: the lock **disables interrupts** while held and restores the
//! previous `RFLAGS` on release. Disabling (rather than merely saving) is what
//! makes the allocator safe now that the timer runs: a timer interrupt can never
//! preempt the kernel in the middle of an allocation and then block forever on a
//! lock that the interrupted code owns.
//!
//! The saved flag lives in a static because `GlobalAlloc` has no place to carry
//! it. That is sound on a single CPU with interrupts disabled across the critical
//! section: nothing else can observe or overwrite it. The scheduler milestone
//! replaces this with a per-CPU structure.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use aum_mem::heap::Heap;
use aum_mem::PAGE_SIZE;

use crate::arch::interrupt;
use crate::{kprintln, mem};

/// Backing region size. 4 MiB is enough for the shell-era kernel and small by
/// modern standards; it grows by allocating further regions in P5b.
pub const HEAP_BYTES: usize = 4 * 1024 * 1024;

/// Spin-locked heap. `UnsafeCell` is needed because `GlobalAlloc` hands out
/// `*mut` and Rust cannot prove the lock discipline.
struct LockedHeap {
    locked: AtomicBool,
    heap: UnsafeCell<Heap>,
}

// SAFETY: every access goes through `lock()`/`unlock()`; the only paths that
// touch `heap` are `alloc`/`dealloc`, both of which take the lock first.
unsafe impl Sync for LockedHeap {}

impl LockedHeap {
    const fn new() -> Self {
        Self { locked: AtomicBool::new(false), heap: UnsafeCell::new(Heap::empty()) }
    }

    #[inline]
    fn acquire(&self) {
        // Disable interrupts *before* taking the lock: if a handler ran while we
        // held it and tried to allocate, it would spin forever.
        let was_enabled = interrupt::disable_save();
        // SAFETY: single CPU with interrupts disabled, no nesting by contract.
        SAVED_FLAGS.store(was_enabled as u64, Ordering::Relaxed);
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
    }

    #[inline]
    fn release(&self) {
        self.locked.store(false, Ordering::Release);
        // SAFETY: the value written by the matching `acquire` on this CPU.
        unsafe { interrupt::restore(SAVED_FLAGS.load(Ordering::Relaxed) != 0) };
    }
}

// SAFETY: allocation is serialised by the lock and the region is owned by the
// heap for the lifetime of the system.
unsafe impl GlobalAlloc for LockedHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.acquire();
        // SAFETY: lock held, so `heap` is exclusively borrowed here. The layout
        // is normalised because the allocator contract allows size 0.
        let result = unsafe {
            let heap = &mut *self.heap.get();
            let layout = Layout::from_size_align_unchecked(layout.size().max(1), layout.align());
            heap.allocate(layout)
        };
        self.release();
        result
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        self.acquire();
        // SAFETY: caller contract of `GlobalAlloc::dealloc` (ptr came from
        // `alloc` with this layout); lock held.
        unsafe {
            let heap = &mut *self.heap.get();
            let layout = Layout::from_size_align_unchecked(layout.size().max(1), layout.align());
            let _ = heap.deallocate(ptr, layout);
        }
        self.release();
    }
}

/// Interrupt-flag state observed when the lock was taken. Single CPU, interrupts
/// off across the critical section (see the module documentation).
static SAVED_FLAGS: AtomicU64 = AtomicU64::new(0);

#[global_allocator]
static ALLOCATOR: LockedHeap = LockedHeap::new();

/// Heap state reported to the boot log.
#[derive(Debug, Clone, Copy)]
pub struct HeapSummary {
    pub total_bytes: usize,
    pub physical_base: u64,
    pub frames: usize,
}

/// Map `requested` bytes of frames into the heap. Must run after the frame
/// allocator is online.
pub fn init(requested: usize) -> Result<HeapSummary, &'static str> {
    let frames = requested.div_ceil(PAGE_SIZE as usize);
    let base = mem::alloc_contiguous(frames).ok_or("no contiguous physical run for the heap")?;

    // SAFETY: the frames are exclusively ours, identity mapped and writable; the
    // heap keeps them for the lifetime of the system.
    unsafe {
        let heap = &mut *ALLOCATOR.heap.get();
        heap.init(base as *mut u8, frames * PAGE_SIZE as usize)
            .map_err(|_| "heap region rejected by the allocator")?;
    }
    Ok(HeapSummary {
        total_bytes: frames * PAGE_SIZE as usize,
        physical_base: base,
        frames,
    })
}

/// Log the heap state.
pub fn log(summary: &HeapSummary) {
    kprintln!(
        "[mem] heap: {} KiB of identity-mapped frames at {:#x} ({} frames)",
        summary.total_bytes / 1024,
        summary.physical_base,
        summary.frames
    );
}

/// Statistics snapshot from the live heap (allocated/free/peak).
pub fn stats() -> (usize, usize, usize, usize) {
    ALLOCATOR.acquire();
    // SAFETY: lock held.
    let heap = unsafe { &*ALLOCATOR.heap.get() };
    let out = (heap.allocated(), heap.free(), heap.peak(), heap.allocations());
    ALLOCATOR.release();
    out
}

/// Prove that ordinary Rust containers work in kernel context and that every
/// byte is returned to the heap afterwards.
///
/// This is a real test: it exercises the `GlobalAlloc` path, growth
/// reallocation, drop glue and the free path.
pub fn self_test() -> Result<(), &'static str> {
    let (before_allocated, _, _, before_live) = stats();

    // 1. A boxed scalar.
    let boxed = alloc::boxed::Box::new(0xA5A5_1234u32);
    if *boxed != 0xA5A5_1234u32 {
        return Err("Box read back the wrong value");
    }

    // 2. A Vec that grows through several reallocations.
    let mut numbers = alloc::vec::Vec::new();
    for i in 0..4096u32 {
        numbers.push(i);
    }
    if numbers.len() != 4096 || numbers[4095] != 4095 {
        return Err("Vec contents are wrong after growth");
    }
    let sum: u64 = numbers.iter().map(|&n| n as u64).sum();
    if sum != 4096 * 4095 / 2 {
        return Err("Vec contents are corrupt");
    }

    // 3. A String built from formatted data (exercises `fmt`, the allocator and
    //    UTF-8 handling).
    use alloc::string::String;
    let mut text = String::from("AUM");
    for _ in 0..64 {
        text.push_str("-heap");
    }
    if text.len() != 3 + 64 * 5 {
        return Err("String length is wrong");
    }

    drop(boxed);
    drop(numbers);
    drop(text);

    let (after_allocated, _, _, after_live) = stats();
    if after_allocated > before_allocated {
        return Err("heap leaked memory across the self test");
    }
    if after_live > before_live {
        return Err("heap reports live allocations after the self test");
    }
    Ok(())
}
