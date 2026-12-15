//! Kernel logging.
//!
//! A single serialised sink today (16550 UART). Framebuffer mirroring arrives
//! with the rendering engine; everything already goes through this module so
//! that change stays local.

use crate::arch::serial::{self, SerialWriter};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

static LOCKED: AtomicBool = AtomicBool::new(false);

struct Guard;

impl Guard {
    fn acquire() -> Self {
        while LOCKED.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        Guard
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        LOCKED.store(false, Ordering::Release);
    }
}

/// Write a formatted message to all kernel log sinks.
pub fn write_fmt(args: fmt::Arguments<'_>) {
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
