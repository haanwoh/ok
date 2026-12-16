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
    // Enter fault mode before printing: the panic may have come from inside the
    // logger's own critical section, in which case taking the lock would deadlock.
    crate::klog::enter_fault_mode();
    kprintln!();
    kprintln!("[panic] kernel panic: {info}");
    if let Some(location) = info.location() {
        kprintln!("[panic] at {}:{}:{}", location.file(), location.line(), location.column());
    }
    crate::klog::flush();
    crate::arch::cpu::park();
}
