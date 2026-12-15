//! Physical frame allocator (pure logic, host-testable).
//!
//! This crate contains *no* hardware access and no allocation of its own: the
//! kernel hands it a bitmap buffer and describes which page frame corresponds to
//! which physical address. Keeping it free of `unsafe` and globals means the
//! bit arithmetic — the part most likely to be wrong — is covered by ordinary
//! `cargo test` on the host.
//!
//! Model: two bitmaps with one bit per 4 KiB frame.
//!
//! * `used`    — the frame is not available (reserved, or handed out).
//! * `owned`   — the frame was handed out by [`alloc`] and may be freed.
//!
//! Two bits are needed because a bitmap alone cannot distinguish "reserved by
//! firmware" from "allocated by the kernel": without `owned`, `free()` on a
//! reserved frame would silently make firmware memory allocatable. That is a
//! correctness requirement, not an optimisation.
//!
//! The allocator tracks frames from `phys_base` (the address of frame 0) upwards,
//! for at most `bitmap.len() * 8` frames.
//!
//! Policy on `new`: **everything starts in use**. The kernel then frees exactly
//! the regions firmware described as conventional/usable and reserves anything
//! it must keep (kernel image, boot info, ACPI NVS…). Default-deny is the only
//! safe direction for an allocator that consumes a firmware-provided map.

#![cfg_attr(not(test), no_std)]

pub mod heap;

/// Size of one allocation unit.
pub const PAGE_SIZE: u64 = 4096;

/// Allocation statistics, in frames and bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub total_pages: usize,
    pub free_pages: usize,
    pub tracked_bytes: u64,
    pub free_bytes: u64,
}

/// Why a frame could not be released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreeError {
    /// The address is not page aligned.
    Unaligned,
    /// The address lies outside the range this allocator tracks.
    OutOfRange,
    /// The frame was not allocated (double free or never handed out).
    NotAllocated,
}

/// Bitmap-backed first-fit frame allocator.
pub struct FrameAllocator<'a> {
    used: &'a mut [u8],
    owned: &'a mut [u8],
    phys_base: u64,
    pages: usize,
    free: usize,
}

impl<'a> FrameAllocator<'a> {
    /// Create an allocator over two equally sized bitmaps, starting at physical
    /// address `phys_base`. All frames start **used** and **not owned**.
    ///
    /// If `phys_base` is unaligned it is rounded up to the next page.
    pub fn new(used: &'a mut [u8], owned: &'a mut [u8], phys_base: u64) -> Self {
        let aligned = phys_base.div_ceil(PAGE_SIZE) * PAGE_SIZE;
        let pages = used.len().min(owned.len()) * 8;
        for byte in used.iter_mut() {
            *byte = 0xFF;
        }
        for byte in owned.iter_mut() {
            *byte = 0x00;
        }
        Self { used, owned, phys_base: aligned, pages, free: 0 }
    }

    /// Number of frames this allocator can ever track.
    pub fn capacity(&self) -> usize {
        self.pages
    }

    /// Physical address of the first tracked frame.
    pub fn phys_base(&self) -> u64 {
        self.phys_base
    }

    /// Statistics snapshot.
    pub fn stats(&self) -> Stats {
        Stats {
            total_pages: self.pages,
            free_pages: self.free,
            tracked_bytes: self.pages as u64 * PAGE_SIZE,
            free_bytes: self.free as u64 * PAGE_SIZE,
        }
    }

    /// Convert a physical address to a frame index, if tracked.
    fn index_of(&self, phys: u64) -> Option<usize> {
        if phys < self.phys_base {
            return None;
        }
        let index = ((phys - self.phys_base) / PAGE_SIZE) as usize;
        (index < self.pages).then_some(index)
    }

    #[inline]
    fn used_bit(&self, index: usize) -> bool {
        self.used[index / 8] & (1 << (index % 8)) != 0
    }

    #[inline]
    fn owned_bit(&self, index: usize) -> bool {
        self.owned[index / 8] & (1 << (index % 8)) != 0
    }

    #[inline]
    fn set_used(&mut self, index: usize, value: bool) {
        let mask = 1u8 << (index % 8);
        if value {
            self.used[index / 8] |= mask;
        } else {
            self.used[index / 8] &= !mask;
        }
    }

    #[inline]
    fn set_owned(&mut self, index: usize, value: bool) {
        let mask = 1u8 << (index % 8);
        if value {
            self.owned[index / 8] |= mask;
        } else {
            self.owned[index / 8] &= !mask;
        }
    }

    /// Frame indices covering `[start, start + len)`.
    ///
    /// `round_out` selects the rounding direction at both ends:
    /// * `false` (inward) — only frames **fully** covered by the range. Used when
    ///   making memory available, because a partially covered frame may also
    ///   contain data that belongs to a reserved neighbour.
    /// * `true` (outward) — every frame the range touches. Used when reserving,
    ///   so a reservation can never be clipped into something allocatable.
    ///
    /// Returns `(first_index, end_index_exclusive)` clamped to the tracked
    /// window, or `None` if the range does not intersect it.
    fn span(&self, start: u64, len: u64, round_out: bool) -> Option<(usize, usize)> {
        if len == 0 {
            return None;
        }
        let end = start.checked_add(len)?;
        let base = self.phys_base;
        let first = if round_out {
            if end <= base {
                return None;
            }
            ((start.saturating_sub(base)) / PAGE_SIZE) as usize
        } else {
            // Round the start up to the next frame boundary.
            let offset = start.saturating_sub(base);
            offset.div_ceil(PAGE_SIZE) as usize
        };
        if first >= self.pages || end <= base {
            return None;
        }
        let last = if round_out {
            (end - base).div_ceil(PAGE_SIZE) as usize
        } else {
            ((end - base) / PAGE_SIZE) as usize
        };
        if last <= first {
            return None;
        }
        Some((first, last.min(self.pages)))
    }

    /// Mark `[start, start + len)` usable. Frames that are already free are left
    /// alone; the return value counts frames that changed state.
    ///
    /// Intentional: a region that is already free is *not* double counted, which
    /// makes the kernel's `free_region` calls idempotent when firmware maps
    /// overlap (they do on real machines).
    pub fn mark_free(&mut self, start: u64, len: u64) -> usize {
        let Some((first, end)) = self.span(start, len, false) else { return 0 };
        let mut changed = 0;
        for index in first..end {
            if self.used_bit(index) && !self.owned_bit(index) {
                self.set_used(index, false);
                self.free += 1;
                changed += 1;
            }
        }
        changed
    }

    /// Mark `[start, start + len)` as in use. Returns frames newly reserved.
    pub fn mark_used(&mut self, start: u64, len: u64) -> usize {
        let Some((first, end)) = self.span(start, len, true) else { return 0 };
        let mut changed = 0;
        for index in first..end {
            if !self.used_bit(index) {
                self.set_used(index, true);
                self.free -= 1;
                changed += 1;
            }
        }
        changed
    }

    /// Allocate the lowest free frame. First fit keeps early allocations
    /// contiguous, which makes the boot log readable while bringing up paging.
    pub fn alloc(&mut self) -> Option<u64> {
        if self.free == 0 {
            return None;
        }
        // Whole-byte fast path: 0xFF means "eight frames in use".
        let mut byte_index = 0;
        while byte_index < self.used.len() && self.used[byte_index] == 0xFF {
            byte_index += 1;
        }
        while byte_index < self.used.len() {
            let byte = self.used[byte_index];
            if byte != 0xFF {
                for bit in 0..8u8 {
                    if byte & (1 << bit) == 0 {
                        let index = byte_index * 8 + bit as usize;
                        if index >= self.pages {
                            return None;
                        }
                        self.set_used(index, true);
                        self.set_owned(index, true);
                        self.free -= 1;
                        return Some(self.phys_base + index as u64 * PAGE_SIZE);
                    }
                }
            }
            byte_index += 1;
        }
        None
    }

    /// Allocate `count` physically contiguous frames (used later for DMA buffers
    /// and page tables). Returns the first frame's address.
    pub fn alloc_contiguous(&mut self, count: usize) -> Option<u64> {
        if count == 0 || count > self.free {
            return None;
        }
        let mut run_start = 0usize;
        let mut run_len = 0usize;
        let mut index = 0usize;
        while index < self.pages {
            if self.used_bit(index) {
                run_len = 0;
                run_start = index + 1;
            } else {
                run_len += 1;
                if run_len == count {
                    for i in run_start..run_start + count {
                        self.set_used(i, true);
                        self.set_owned(i, true);
                    }
                    self.free -= count;
                    return Some(self.phys_base + run_start as u64 * PAGE_SIZE);
                }
            }
            index += 1;
        }
        None
    }

    /// Release a frame previously returned by [`alloc`](Self::alloc) or
    /// [`alloc_contiguous`](Self::alloc_contiguous).
    pub fn free(&mut self, phys: u64) -> Result<(), FreeError> {
        if phys % PAGE_SIZE != 0 {
            return Err(FreeError::Unaligned);
        }
        let index = self.index_of(phys).ok_or(FreeError::OutOfRange)?;
        // Not owned => reserved, never allocated, or already released.
        if !self.owned_bit(index) {
            return Err(FreeError::NotAllocated);
        }
        self.set_owned(index, false);
        self.set_used(index, false);
        self.free += 1;
        Ok(())
    }

    /// Release `count` frames starting at `phys`, stopping at the first frame
    /// that is not allocated. Returns how many were released.
    pub fn free_many(&mut self, phys: u64, count: usize) -> usize {
        let mut released = 0;
        for i in 0..count as u64 {
            if self.free(phys + i * PAGE_SIZE).is_err() {
                break;
            }
            released += 1;
        }
        released
    }

    /// Is this frame currently free? `None` if untracked.
    pub fn is_free(&self, phys: u64) -> Option<bool> {
        self.index_of(phys).map(|index| !self.used_bit(index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x1000;

    #[test]
    fn starts_fully_reserved() {
        let mut used = vec![0u8; 64];
        let mut owned = vec![0u8; 64];
        let alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        assert_eq!(alloc.stats().free_pages, 0);
        assert_eq!(alloc.capacity(), 64 * 8);
    }

    #[test]
    fn frees_exactly_the_requested_region() {
        let mut used = vec![0u8; 16];
        let mut owned = vec![0u8; 16]; // 128 frames = 512 KiB
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        let freed = alloc.mark_free(BASE + PAGE_SIZE * 8, PAGE_SIZE * 4);
        assert_eq!(freed, 4);
        assert_eq!(alloc.stats().free_pages, 4);
        assert_eq!(alloc.is_free(BASE + PAGE_SIZE * 7), Some(false));
        assert_eq!(alloc.is_free(BASE + PAGE_SIZE * 8), Some(true));
        assert_eq!(alloc.is_free(BASE + PAGE_SIZE * 11), Some(true));
        assert_eq!(alloc.is_free(BASE + PAGE_SIZE * 12), Some(false));
    }

    #[test]
    fn partial_frames_are_clamped_to_tracked_window() {
        // Inward rounding: a range that ends 8 bytes before the window's end
        // only fully covers frames 0..15.
        let mut used = vec![0u8; 2];
        let mut owned = vec![0u8; 2]; // 16 frames
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        // Ends mid-frame at the very top of the tracked window.
        let end = BASE + PAGE_SIZE * 16;
        assert_eq!(alloc.mark_free(BASE, end - BASE - 8), 15);
        // Nothing beyond the window is claimable.
        assert_eq!(alloc.is_free(end), None);
       assert_eq!(alloc.stats().free_pages, 15);
    }

    #[test]
    fn allocation_is_first_fit_and_unique() {
        let mut used = vec![0u8; 8];
        let mut owned = vec![0u8; 8];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        alloc.mark_free(BASE, PAGE_SIZE * 16);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..16 {
            let frame = alloc.alloc().expect("frame available");
            assert!(seen.insert(frame), "allocator handed out {frame:#x} twice");
        }
        assert!(alloc.alloc().is_none());
        assert_eq!(alloc.stats().free_pages, 0);
    }

    #[test]
    fn free_then_realloc_returns_same_frame() {
        let mut used = vec![0u8; 8];
        let mut owned = vec![0u8; 8];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        alloc.mark_free(BASE, PAGE_SIZE * 4);
        let first = alloc.alloc().unwrap();
        alloc.free(first).unwrap();
        assert_eq!(alloc.alloc().unwrap(), first);
    }

    #[test]
    fn double_free_is_rejected() {
        let mut used = vec![0u8; 8];
        let mut owned = vec![0u8; 8];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        alloc.mark_free(BASE, PAGE_SIZE);
        let frame = alloc.alloc().unwrap();
        alloc.free(frame).unwrap();
        assert_eq!(alloc.free(frame), Err(FreeError::NotAllocated));
    }

    #[test]
    fn free_rejects_unaligned_out_of_range_and_reserved() {
        let mut used = vec![0u8; 8];
        let mut owned = vec![0u8; 8];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        alloc.mark_free(BASE + PAGE_SIZE * 2, PAGE_SIZE);
        assert_eq!(alloc.free(BASE + 1), Err(FreeError::Unaligned));
        assert_eq!(alloc.free(BASE + PAGE_SIZE * 100), Err(FreeError::OutOfRange));
        // Tracked but still reserved.
        assert_eq!(alloc.free(BASE), Err(FreeError::NotAllocated));
    }

    #[test]
    fn marking_free_twice_does_not_inflate_counts() {
        let mut used = vec![0u8; 8];
        let mut owned = vec![0u8; 8];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        assert_eq!(alloc.mark_free(BASE, PAGE_SIZE * 3), 3);
        assert_eq!(alloc.mark_free(BASE, PAGE_SIZE * 3), 0);
        assert_eq!(alloc.stats().free_pages, 3);
    }

    #[test]
    fn reserve_shrinks_free_pool() {
        let mut used = vec![0u8; 8];
        let mut owned = vec![0u8; 8];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        alloc.mark_free(BASE, PAGE_SIZE * 10);
        assert_eq!(alloc.mark_used(BASE + PAGE_SIZE * 4, PAGE_SIZE * 2), 2);
        assert_eq!(alloc.stats().free_pages, 8);
        assert_eq!(alloc.is_free(BASE + PAGE_SIZE * 4), Some(false));
    }

    #[test]
    fn contiguous_allocation_is_contiguous_and_reserved() {
        let mut used = vec![0u8; 8];
        let mut owned = vec![0u8; 8];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        alloc.mark_free(BASE, PAGE_SIZE * 16);
        // Carve a hole so the first run cannot start at the base.
        alloc.mark_used(BASE, PAGE_SIZE);
        alloc.mark_used(BASE + PAGE_SIZE, PAGE_SIZE);
        let run = alloc.alloc_contiguous(4).expect("contiguous run");
        assert_eq!(run, BASE + PAGE_SIZE * 2);
        for i in 0..4 {
            assert_eq!(alloc.is_free(run + i * PAGE_SIZE), Some(false));
        }
        // Not enough left for another run of 4 after using 4 of 14 remaining?
        // (16 - 2 reserved - 4 allocated = 10 free, so a second run fits.)
        assert!(alloc.alloc_contiguous(4).is_some());
        assert!(alloc.alloc_contiguous(100).is_none());
    }

    #[test]
    fn free_many_stops_at_first_reserved_frame() {
        let mut used = vec![0u8; 8];
        let mut owned = vec![0u8; 8];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        alloc.mark_free(BASE, PAGE_SIZE * 4);
        let start = alloc.alloc_contiguous(4).expect("four frames");
        // Frames 4.. were never allocated, so releasing eight stops after four.
        assert_eq!(alloc.free_many(start, 8), 4);
        assert_eq!(alloc.stats().free_pages, 4);
    }

    #[test]
    fn bitmap_is_exhausted_safely_when_pages_not_multiple_of_eight() {
        // 3 bytes = 24 slots; capacity is exactly 24 pages.
        let mut used = vec![0u8; 3];
        let mut owned = vec![0u8; 3];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        alloc.mark_free(BASE, PAGE_SIZE * 24);
        for _ in 0..24 {
            assert!(alloc.alloc().is_some());
        }
        assert!(alloc.alloc().is_none());
        assert_eq!(alloc.stats().free_pages, 0);
    }

    #[test]
    fn stats_are_in_bytes() {
        let mut used = vec![0u8; 4];
        let mut owned = vec![0u8; 4];
        let mut alloc = FrameAllocator::new(&mut used, &mut owned, BASE);
        alloc.mark_free(BASE, PAGE_SIZE * 5);
        let stats = alloc.stats();
        assert_eq!(stats.free_pages, 5);
        assert_eq!(stats.free_bytes, 5 * PAGE_SIZE);
        assert_eq!(stats.total_pages, 32);
    }
}
