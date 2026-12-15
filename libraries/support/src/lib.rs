//! Freestanding runtime support shared by every AUM OS boot stage.
//!
//! `core` (built for the host target) expects a C library to provide a handful
//! of symbols. AUM OS has no C library, so they live here instead of being
//! duplicated in the kernel, the loader and future components.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod mem;

/// Unwinding personality stub.
///
/// Core references `rust_eh_personality` even with `panic = "abort"` because the
/// host target description advertises unwind tables. AUM OS never unwinds: a
/// fault is reported and contained (kernel) or halts (loader), so this can only
/// be reached in a bug. Parking the CPU is the safe response.
///
/// # Safety
/// Never called by correct code.
#[no_mangle]
pub unsafe extern "C" fn rust_eh_personality() {
    loop {
        // SAFETY: parking in ring 0 is always valid.
        unsafe { core::arch::asm!("cli; hlt", options(nomem, nostack)) };
    }
}
