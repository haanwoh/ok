//! Panic handling for the kernel.
//!
//! A panic is unrecoverable in milestone 1: report everything we know on every
//! available output, then halt the boot CPU. Later milestones turn this into a
//! fault-containment path (kill the offending thread, keep the system alive).

use crate::kprintln;
use core::panic::PanicInfo;

/// Emit a diagnostic and stop the machine.
#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    kprintln!();
    kprintln!("[panic] kernel panic: {info}");
    crate::klog::flush();
    crate::arch::cpu::park();
}
