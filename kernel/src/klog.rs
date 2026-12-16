//! Kernel logging.
//!
//! One serialised sink today (16550 UART); framebuffer mirroring arrives with the
//! rendering engine, so everything goes through this module.
//!
//! ## Re-entrancy and fault safety
//!
//! The sink is protected by a lock, but the lock is only correct if it cannot be
//! re-entered by the same CPU. Two things guarantee that:
//!
//! 1. Normal logging runs with interrupts disabled while the lock is held, so an
//!    interrupt handler cannot preempt the writer and then log itself.
//! 2. Fault paths call [`enter_fault_mode`] first. In fault mode the lock is
//!    bypassed entirely (output may interleave) because the alternative — a
//!    kernel that deadlocks inside a panic instead of printing it — is strictly
//!    worse. Bypassing also keeps the panic path free of any dependency on
//!    allocator or scheduler state.
//!
//! This is the standard trade-off in kernel diagnostics: serialisation while
//! healthy, best-effort delivery while dying.

use crate::arch::interrupt;
use crate::arch::serial::{self, SerialWriter};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

static LOCKED: AtomicBool = AtomicBool::new(false);
static FAULT_MODE: AtomicBool = AtomicBool::new(false);

/// Switch the logger into fault mode: no locking, no spinning, best effort.
///
/// Safe to call repeatedly and from any context.
pub fn enter_fault_mode() {
    FAULT_MODE.store(true, Ordering::Release);
}

/// Is the kernel in a fault path?
pub fn in_fault_mode() -> bool {
    FAULT_MODE.load(Ordering::Acquire)
}

struct Guard {
    interrupts_were_enabled: bool,
}

impl Guard {
    fn acquire() -> Self {
        // Disable interrupts *before* taking the lock so a handler cannot
        // interrupt the writer while it owns the lock.
        let interrupts_were_enabled = interrupt::disable_save();
        while LOCKED.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        Guard { interrupts_were_enabled }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        LOCKED.store(false, Ordering::Release);
        // SAFETY: restoring the exact flag state observed on entry.
        unsafe { interrupt::restore(self.interrupts_were_enabled) };
    }
}

/// Write a formatted message to all kernel log sinks.
pub fn write_fmt(args: fmt::Arguments<'_>) {
    if in_fault_mode() {
        // Fault path: the lock may be owned by the context that faulted.
        let mut writer = SerialWriter;
        let _ = writer.write_fmt(args);
        return;
    }
    let _guard = Guard::acquire();
    let mut writer = SerialWriter;
    let _ = writer.write_fmt(args);
}

/// Ensure pending output reached the hardware.
pub fn flush() {
    serial::flush();
}

/// Print to the kernel log (serial today).
#[macro_export]
macro_rules! kprint {
    ($($arg:tt)*) => { $crate::klog::write_fmt(format_args!($($arg)*)) };
}

/// Print to the kernel log with a trailing newline.
#[macro_export]
macro_rules! kprintln {
    () => { $crate::klog::write_fmt(format_args!("\n")) };
    ($($arg:tt)*) => { $crate::klog::write_fmt(format_args!("{}\n", format_args!($($arg)*))) };
}
