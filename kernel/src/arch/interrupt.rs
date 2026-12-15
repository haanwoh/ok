//! Interrupt flag control.
//!
//! Every `sti`/`cli` in the kernel goes through this module so the pairing is
//! auditable. The important pattern is "save, disable, restore": a critical
//! section may be entered with interrupts already disabled (from an interrupt
//! handler, for example) and must leave them disabled in that case. Blindly
//! enabling interrupts at the end of a lock is how kernels acquire re-entrancy
//! bugs.

use core::arch::asm;

/// Was the interrupt flag set?
pub fn enabled() -> bool {
    let flags: u64;
    // SAFETY: reading RFLAGS has no side effects.
    unsafe { asm!("pushfq; pop {}", out(reg) flags, options(nomem, preserves_flags)) };
    flags & (1 << 9) != 0
}

/// Disable maskable interrupts, returning whether they were previously enabled.
#[inline]
pub fn disable_save() -> bool {
    let flags: u64;
    // SAFETY: `popfq` restores exactly the flags we just read; the sequence is
    // atomic with respect to interrupts because `cli` precedes any state change.
    unsafe {
        asm!("pushfq; pop {}", out(reg) flags, options(nomem, preserves_flags));
        asm!("cli", options(nomem, nostack));
    }
    flags & (1 << 9) != 0
}

/// Restore the state previously returned by [`disable_save`].
///
/// # Safety
/// The kernel must not depend on deferred work having run while interrupts were
/// disabled; callers are expected to keep the window short.
pub unsafe fn restore(was_enabled: bool) {
    if was_enabled {
        // SAFETY: re-enabling interrupts in ring 0 is valid; the deferred
        // interrupt is delivered after the following instruction.
        unsafe { asm!("sti", options(nomem, nostack)) };
    }
}

/// Enable maskable interrupts.
///
/// # Safety
/// All interrupt sources must be configured (IDT entries for every unmasked
/// vector, a valid TSS with IST stacks, and drivers that can handle their IRQ).
pub unsafe fn enable() {
    // SAFETY: caller guarantees the interrupt subsystem is ready.
    unsafe { asm!("sti", options(nomem, nostack)) };
}

/// Disable maskable interrupts.
pub fn disable() {
    // SAFETY: masking interrupts is always safe.
    unsafe { asm!("cli", options(nomem, nostack)) };
}

/// Run `f` with interrupts disabled, restoring the previous state afterwards.
pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    let was_enabled = disable_save();
    let result = f();
    // SAFETY: `was_enabled` is exactly the state observed on entry.
    unsafe { restore(was_enabled) };
    result
}
