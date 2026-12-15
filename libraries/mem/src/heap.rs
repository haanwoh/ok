//! A small first-fit heap with address-ordered free blocks and coalescing.
//!
//! The heap is built over one contiguous, already-writable region (in the kernel:
//! physical frames that the frame allocator handed out while the loader's
//! identity map is still in place). It is deliberately simple:
//!
//! * free blocks are kept in one singly linked list sorted by address;
//! * allocation is first fit;
//! * freeing inserts in address order and merges with both neighbours;
//! * every block carries an 16-byte header (`size`, `next`).
//!
//! Correctness is established by host tests (`Heap` is a plain struct over a
//! caller-provided region, so the tests allocate a `Vec<u8>` and treat it as the
//! heap), not by reasoning in the kernel.

use core::alloc::Layout;
use core::mem::{align_of, size_of};
use core::ptr;

/// On-heap block header. `size` counts the header itself.
#[repr(C)]
struct Block {
    size: usize,
    next: *mut Block,
}

const HEADER: usize = size_of::<Block>();
/// Smallest block worth creating: header plus room for a minimal payload.
const MIN_BLOCK: usize = HEADER + 16;

/// Heap state. All fields are plain numbers except the list head.
pub struct Heap {
    head: *mut Block,
    start: usize,
    end: usize,
    free_bytes: usize,
    allocated_bytes: usize,
    peak_allocated: usize,
    allocations: usize,
}

/// Failure reasons, useful in the kernel log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeapError {
    /// The heap region is too small or misaligned to hold even one block.
    RegionTooSmall,
    /// `deallocate` was called with a pointer that is not in this heap.
    OutOfRange,
}

impl Heap {
    /// Create an empty heap: does not write anything yet.
    pub const fn empty() -> Self {
        Self {
            head: ptr::null_mut(),
            start: 0,
            end: 0,
            free_bytes: 0,
            allocated_bytes: 0,
            peak_allocated: 0,
            allocations: 0,
        }
    }

    /// Turn `region` into a heap covering one free block.
    ///
    /// # Safety
    /// `region` must point to `len` bytes of writable memory that nothing else
    /// accesses for the lifetime of the heap, and must remain valid forever — a
    /// heap cannot be moved after `init`.
    pub unsafe fn init(&mut self, region: *mut u8, len: usize) -> Result<(), HeapError> {
        let start = (region as usize + align_of::<Block>() - 1) & !(align_of::<Block>() - 1);
        let end = region as usize + len;
        if end <= start + MIN_BLOCK {
            return Err(HeapError::RegionTooSmall);
        }
        let block = start as *mut Block;
        // SAFETY: caller guarantees the region is writable and large enough.
        unsafe {
            block.write(Block { size: end - start, next: ptr::null_mut() });
        }
        self.head = block;
        self.start = start;
        self.end = end;
        self.free_bytes = end - start - HEADER;
        self.allocated_bytes = 0;
        self.peak_allocated = 0;
        self.allocations = 0;
        Ok(())
    }

    /// Bytes currently handed out to callers.
    pub fn allocated(&self) -> usize {
        self.allocated_bytes
    }

    /// Largest total the heap ever handed out (diagnostics).
    pub fn peak(&self) -> usize {
        self.peak_allocated
    }

    /// Number of live allocations (diagnostics).
    pub fn allocations(&self) -> usize {
        self.allocations
    }

    /// Free bytes available to callers (payload only, headers excluded).
    pub fn free(&self) -> usize {
        self.free_bytes
    }

    /// Total usable span of the heap region.
    pub fn span(&self) -> usize {
        self.end - self.start
    }

    /// Allocate `layout`. Returns null on exhaustion.
    ///
    /// The returned pointer is preceded by a header that records the *whole*
    /// extent of the block (including absorbed alignment padding and a tail
    /// remainder too small to become its own block). `deallocate` therefore never
    /// needs the layout to reconstruct the extent, which removes a class of
    /// corruption bugs from the free path.
    ///
    /// # Safety
    /// The heap must have been initialised and must not be used concurrently.
    pub unsafe fn allocate(&mut self, layout: Layout) -> *mut u8 {
        let align = layout.align().max(align_of::<Block>());
        let size = layout.size().max(1);

        let mut prev: *mut Block = ptr::null_mut();
        let mut current = self.head;
        while !current.is_null() {
            // SAFETY: `current` is a live block header inside the heap.
            let block = unsafe { &mut *current };
            let block_start = current as usize;
            let block_end = block_start + block.size;

            // Header must sit in front of the payload, inside this block.
            // Parentheses matter: `&` binds looser than `-`.
            let header_addr = ((block_start + HEADER + align - 1) & !(align - 1)) - HEADER;
            let payload = header_addr + HEADER;
            let Some(payload_end) = payload.checked_add(size) else { return ptr::null_mut() };
            if payload_end > block_end {
                prev = current;
                current = block.next;
                continue;
            }

            let old_next = block.next;
            let front_len = header_addr - block_start;
            let has_front = front_len >= MIN_BLOCK;
            let tail_start = (payload_end + align_of::<Block>() - 1) & !(align_of::<Block>() - 1);
            let tail_len = block_end.saturating_sub(tail_start);
            let has_tail = tail_len >= MIN_BLOCK;
            let alloc_end = if has_tail { tail_start } else { block_end };

            // Build the free-list remainder for this block: an optional tail
            // node, and either the original node (front kept) or nothing.
            let rem_head: *mut Block = if has_tail {
                // SAFETY: tail_start..block_end is inside this block.
                let tail = tail_start as *mut Block;
                unsafe { tail.write(Block { size: tail_len, next: old_next }) };
                if has_front {
                    block.size = front_len;
                    block.next = tail;
                    current
                } else {
                    tail
                }
            } else if has_front {
                block.size = front_len;
                block.next = old_next;
                current
            } else {
                old_next
            };
            if !has_front {
                if prev.is_null() {
                    self.head = rem_head;
                } else {
                    // SAFETY: prev is a live header.
                    unsafe { (*prev).next = rem_head };
                }
            }

            // The allocated block's header.
            // SAFETY: header_addr..alloc_end is inside the original block.
            unsafe { (header_addr as *mut Block).write(Block { size: alloc_end - header_addr, next: ptr::null_mut() }) };

            let consumed = alloc_end - header_addr - HEADER;
            self.free_bytes -= consumed;
            self.allocated_bytes += size;
            self.peak_allocated = self.peak_allocated.max(self.allocated_bytes);
            self.allocations += 1;
            return payload as *mut u8;
        }
        ptr::null_mut()
    }

    /// Return a block obtained from [`allocate`](Self::allocate).
    ///
    /// # Safety
    /// `ptr` must come from this heap and must not be used afterwards.
    pub unsafe fn deallocate(&mut self, ptr: *mut u8, _layout: Layout) -> Result<(), HeapError> {
        if ptr.is_null() {
            return Ok(());
        }
        let payload = ptr as usize;
        if payload < self.start || payload >= self.end {
            return Err(HeapError::OutOfRange);
        }
        let header = payload - HEADER;
        // SAFETY: the header was written by `allocate` and the caller promises
        // the block is still live.
        let block_size = unsafe { (header as *const Block).read().size };
        let block_end = header + block_size;
        let payload_size = _layout.size().max(1);

        // Find the insertion point: the last block starting below `header`.
        let mut prev: *mut Block = ptr::null_mut();
        let mut current = self.head;
        while !current.is_null() && (current as usize) < header {
            prev = current;
            // SAFETY: list traversal over live headers.
            current = unsafe { (*current).next };
        }

        let new_block = header as *mut Block;
        // SAFETY: header..block_end is inside the heap.
        unsafe { new_block.write(Block { size: block_size, next: current }) };

        // Merge forward.
        if !current.is_null() && block_end == current as usize {
            // SAFETY: current is a live header.
            unsafe {
                (*new_block).size += (*current).size;
                (*new_block).next = (*current).next;
            }
        }
        // Merge backward.
        if !prev.is_null() {
            // SAFETY: prev is a live header.
            let prev_size = unsafe { (*prev).size };
            if prev as usize + prev_size == header {
                unsafe {
                    (*prev).size = prev_size + (*new_block).size;
                    (*prev).next = (*new_block).next;
                }
                self.free_bytes += block_size - HEADER;
                self.allocated_bytes = self.allocated_bytes.saturating_sub(payload_size);
                self.allocations = self.allocations.saturating_sub(1);
                return Ok(());
            }
        }
        if prev.is_null() {
            self.head = new_block;
        } else {
            // SAFETY: prev is a live header.
            unsafe { (*prev).next = new_block };
        }
        self.free_bytes += block_size - HEADER;
        self.allocated_bytes = self.allocated_bytes.saturating_sub(payload_size);
        self.allocations = self.allocations.saturating_sub(1);
        Ok(())
    }

    /// Number of free blocks (fragmentation diagnostic).
    pub fn free_blocks(&self) -> usize {
        let mut count = 0;
        let mut current = self.head;
        while !current.is_null() {
            count += 1;
            // SAFETY: list traversal over live headers.
            current = unsafe { (*current).next };
        }
        count
    }

    /// Total free payload by walking the list; cross-checks the running counter.
    pub fn walk_free(&self) -> (usize, usize) {
        let mut count = 0;
        let mut payload = 0;
        let mut current = self.head;
        while !current.is_null() {
            // SAFETY: list traversal over live headers.
            let block = unsafe { &*current };
            count += 1;
            payload += block.size.saturating_sub(HEADER);
            current = block.next;
        }
        (count, payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Owns the storage so the heap's region outlives every test allocation.
    struct TestHeap {
        storage: Vec<u8>,
        heap: Heap,
    }

    impl TestHeap {
        fn new(len: usize) -> Self {
            let mut storage = vec![0u8; len];
            let mut heap = Heap::empty();
            // SAFETY: storage is not touched while the heap is live, and it is
            // moved only before `init` runs (the Vec's buffer does not move when
            // the Vec itself moves).
            unsafe { heap.init(storage.as_mut_ptr(), len) }.expect("heap init");
            Self { storage, heap }
        }

        fn alloc(&mut self, size: usize, align: usize) -> *mut u8 {
            let layout = Layout::from_size_align(size, align).unwrap();
            // SAFETY: single-threaded test.
            let ptr = unsafe { self.heap.allocate(layout) };
            assert!(!ptr.is_null(), "allocation of {size}/{align} failed");
            assert_eq!(ptr as usize % align, 0, "misaligned result for align {align}");
            ptr
        }

        fn free(&mut self, ptr: *mut u8, size: usize, align: usize) {
            let layout = Layout::from_size_align(size, align).unwrap();
            // SAFETY: ptr came from this heap.
            unsafe { self.heap.deallocate(ptr, layout) }.expect("free");
        }
    }

    #[test]
    fn init_rejects_tiny_region() {
        let mut region = [0u8; 16];
        let mut heap = Heap::empty();
        // SAFETY: local buffer, used only here.
        let result = unsafe { heap.init(region.as_mut_ptr(), region.len()) };
        assert_eq!(result, Err(HeapError::RegionTooSmall));
    }

    #[test]
    fn allocations_are_aligned_and_disjoint() {
        let mut h = TestHeap::new(64 * 1024);
        let mut ranges = Vec::new();
        for i in 0..32usize {
            let align = 1 << (i % 7); // 1..64
            let size = 8 + i * 3;
            let ptr = h.alloc(size, align);
            ranges.push((ptr as usize, ptr as usize + size));
        }
        ranges.sort();
        for pair in ranges.windows(2) {
            assert!(pair[0].1 <= pair[1].0, "overlapping allocations: {pair:?}");
        }
    }

    #[test]
    fn large_alignment_works() {
        let mut h = TestHeap::new(128 * 1024);
        let ptr = h.alloc(4096, 4096);
        assert_eq!(ptr as usize % 4096, 0);
        for offset in 0..4096 {
            // SAFETY: within the allocation.
            unsafe { ptr.add(offset).write(0xA5) };
        }
        h.free(ptr, 4096, 4096);
        assert_eq!(h.heap.allocations(), 0);
    }

    #[test]
    fn free_coalesces_back_to_one_block() {
        let mut h = TestHeap::new(32 * 1024);
        let a = h.alloc(1024, 8);
        let b = h.alloc(1024, 8);
        let c = h.alloc(1024, 8);
        let blocks_after_alloc = h.heap.free_blocks();
        h.free(b, 1024, 8);
        h.free(a, 1024, 8);
        h.free(c, 1024, 8);
        assert_eq!(h.heap.free_blocks(), 1, "expected full coalescing");
        assert_eq!(h.heap.allocations(), 0);
        assert!(
            h.heap.free_blocks() <= blocks_after_alloc,
            "fragmentation cannot decrease block count"
        );
    }

    #[test]
    fn coalescing_restores_the_whole_region() {
        let len = 16 * 1024;
        let mut h = TestHeap::new(len);
        let initial_free = h.heap.free();
        let ptrs: Vec<_> = (0..16).map(|_| h.alloc(256, 16)).collect();
        for ptr in &ptrs {
            h.free(*ptr, 256, 16);
        }
        assert_eq!(h.heap.free(), initial_free);
        assert_eq!(h.heap.walk_free().0, 1);
        let (count, payload) = h.heap.walk_free();
        assert_eq!(count, 1);
        assert_eq!(payload, initial_free);
    }

    #[test]
    fn exhaustion_returns_null_and_preserves_state() {
        let mut h = TestHeap::new(4096);
        let mut got = Vec::new();
        loop {
            let layout = Layout::from_size_align(128, 8).unwrap();
            // SAFETY: single-threaded.
            let ptr = unsafe { h.heap.allocate(layout) };
            if ptr.is_null() {
                break;
            }
            got.push(ptr);
        }
        assert!(!got.is_empty(), "heap should supply at least one block");
        let layout = Layout::from_size_align(128, 8).unwrap();
        // SAFETY: single-threaded.
        assert!(unsafe { h.heap.allocate(layout) }.is_null());
        for ptr in got {
            h.free(ptr, 128, 8);
        }
        assert_eq!(h.heap.walk_free().0, 1);
    }

    #[test]
    fn reuse_after_free_returns_low_address() {
        let mut h = TestHeap::new(8192);
        let first = h.alloc(256, 8);
        let second = h.alloc(256, 8);
        h.free(first, 256, 8);
        let again = h.alloc(256, 8);
        assert_eq!(again, first);
        h.free(again, 256, 8);
        h.free(second, 256, 8);
        assert_eq!(h.heap.allocations(), 0);
    }

    #[test]
    fn out_of_range_free_is_rejected() {
        let mut h = TestHeap::new(4096);
        let mut outside = [0u8; 64];
        let layout = Layout::from_size_align(16, 8).unwrap();
        // SAFETY: pointer is definitely outside the heap region.
        let result = unsafe { h.heap.deallocate(outside.as_mut_ptr(), layout) };
        assert_eq!(result, Err(HeapError::OutOfRange));
    }

    #[test]
    fn accounting_tracks_peak_and_live_bytes() {
        let mut h = TestHeap::new(8192);
        let a = h.alloc(1024, 8);
        let b = h.alloc(2048, 8);
        assert_eq!(h.heap.allocated(), 3072);
        assert_eq!(h.heap.peak(), 3072);
        h.free(a, 1024, 8);
        assert_eq!(h.heap.allocated(), 2048);
        assert_eq!(h.heap.peak(), 3072);
        h.free(b, 2048, 8);
        assert_eq!(h.heap.allocated(), 0);
    }

    #[test]
    fn many_small_allocations_stay_consistent() {
        let mut h = TestHeap::new(256 * 1024);
        let mut live = Vec::new();
        for round in 0..8 {
            for i in 0..64 {
                let size = 16 + (i % 5) * 8;
                live.push((h.alloc(size, 8), size));
            }
            // Free every other allocation to create holes.
            let mut keep = Vec::new();
            for (index, (ptr, size)) in live.into_iter().enumerate() {
                if index % 2 == 0 {
                    h.free(ptr, size, 8);
                } else {
                    keep.push((ptr, size));
                }
            }
            live = keep;
            assert!(h.heap.walk_free().1 <= h.heap.free() + 64, "round {round} accounting drift");
        }
        for (ptr, size) in live {
            h.free(ptr, size, 8);
        }
        assert_eq!(h.heap.allocations(), 0);
        assert_eq!(h.heap.free_blocks(), 1, "all blocks should coalesce at the end");
    }
}
