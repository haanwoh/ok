//! Port-mapped I/O primitives (`in`/`out`).

use core::arch::asm;

/// Read a byte from an I/O port.
#[inline]
pub unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: caller guarantees the port is valid for an 8-bit read.
    unsafe {
        asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags));
    }
    value
}

/// Write a byte to an I/O port.
#[inline]
pub unsafe fn outb(port: u16, value: u8) {
    // SAFETY: caller guarantees the port is valid for an 8-bit write.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
    }
}

/// Short delay by writing to the unused port 0x80 (standard ISA trick).
#[inline]
pub fn io_wait() {
    // SAFETY: port 0x80 is the legacy "POST/delay" port on all x86 PCs.
    unsafe { outb(0x80, 0) };
}
