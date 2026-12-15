//! Freestanding memory primitives.
//!
//! The Rust core library (compiled for the host target) expects a C library to
//! provide `memcpy`/`memset`/... . AUM OS has no C library, so these are
//! implemented here with `rep movsb`/`rep stosb` (ERMS is present on every
//! x86-64 CPU AUM OS targets).

use core::arch::asm;

/// Copy `n` bytes from `src` to `dst` (regions must not overlap).
///
/// # Safety
/// Both pointers must be valid for `n` bytes and non-overlapping.
#[no_mangle]
pub unsafe extern "C" fn memcpy(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    // SAFETY: caller contract; `rep movsb` is exactly a non-overlapping copy.
    unsafe {
        asm!(
            "rep movsb",
            inout("rcx") n => _,
            inout("rdi") dst => _,
            inout("rsi") src => _,
            options(nostack, preserves_flags),
        );
    }
    dst
}

/// Copy `n` bytes from `src` to `dst`, tolerating overlap.
///
/// # Safety
/// Both pointers must be valid for `n` bytes.
#[no_mangle]
pub unsafe extern "C" fn memmove(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    if (dst as usize) <= (src as usize) || (dst as usize) >= (src as usize + n) {
        // SAFETY: forward copy is safe when dst is below src or ranges are disjoint.
        return unsafe { memcpy(dst, src, n) };
    }
    // Overlapping and dst above src: copy backwards.
    // SAFETY: caller guarantees both ranges are `n` bytes.
    unsafe {
        asm!(
            "std",
            "rep movsb",
            "cld",
            inout("rcx") n => _,
            inout("rdi") dst.add(n - 1) => _,
            inout("rsi") src.add(n - 1) => _,
            options(nostack),
        );
    }
    dst
}

/// Fill `n` bytes at `dst` with `value`.
///
/// # Safety
/// `dst` must be valid for `n` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn memset(dst: *mut u8, value: i32, n: usize) -> *mut u8 {
    // SAFETY: caller contract; `rep stosb` writes exactly `n` bytes.
    unsafe {
        asm!(
            "rep stosb",
            inout("rcx") n => _,
            inout("rdi") dst => _,
            in("al") value as u8,
            options(nostack, preserves_flags),
        );
    }
    dst
}

/// Lexicographic comparison of two byte ranges.
///
/// # Safety
/// Both pointers must be valid for `n` bytes.
#[no_mangle]
pub unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    let mut i = 0usize;
    while i < n {
        // SAFETY: caller guarantees both ranges are readable for `n` bytes.
        let (x, y) = unsafe { (*a.add(i), *b.add(i)) };
        if x != y {
            return x as i32 - y as i32;
        }
        i += 1;
    }
    0
}

/// BSD `bcmp`: equality predicate used by the compiler for slice comparisons.
///
/// # Safety
/// Both pointers must be valid for `n` bytes.
#[no_mangle]
pub unsafe extern "C" fn bcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    // SAFETY: forwarded to `memcmp` with the same contract.
    unsafe { memcmp(a, b, n) }
}

/// Length of a NUL-terminated string.
///
/// # Safety
/// `s` must point to a NUL-terminated byte sequence.
#[no_mangle]
pub unsafe extern "C" fn strlen(s: *const u8) -> usize {
    let mut i = 0usize;
    // SAFETY: caller contract.
    while unsafe { *s.add(i) } != 0 {
        i += 1;
    }
    i
}
