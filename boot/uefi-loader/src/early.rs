//! Earliest-stage trace channel.
//!
//! Before (and independently of) the UEFI console binding, the loader writes
//! trace markers straight to the COM1 data port. Firmware has already
//! programmed the UART when a serial console is present, and the port works in
//! the firmware environment, so this survives console-driver problems and makes
//! startup failures observable from a serial capture alone.

use core::arch::asm;

const COM1: u16 = 0x3F8;

/// Write one byte to COM1 (never blocks: drops the byte if the FIFO is full).
pub fn put(byte: u8) {
    // SAFETY: port I/O in the firmware environment (ring 0); COM1 is not owned
    // by any other AUM OS component at this point.
    unsafe {
        let mut spins = 0u32;
        while spins < 100_000 {
            let status: u8;
            asm!("in al, dx", in("dx") COM1 + 5, out("al") status, options(nomem, nostack, preserves_flags));
            if status & 0x20 != 0 {
                asm!("out dx, al", in("dx") COM1, in("al") byte, options(nomem, nostack, preserves_flags));
                return;
            }
            spins += 1;
        }
    }
}

/// Write an ASCII marker followed by CRLF.
pub fn mark(text: &str) {
    for byte in text.bytes() {
        put(byte);
    }
    put(b'\r');
    put(b'\n');
}

/// Write an ASCII marker with a hex value, followed by CRLF.
pub fn mark_hex(text: &str, value: u64) {
    for byte in text.bytes() {
        put(byte);
    }
    for shift in (0..16).rev() {
        let nibble = ((value >> (shift * 4)) & 0xF) as u8;
        put(if nibble < 10 { b'0' + nibble } else { b'a' + nibble - 10 });
    }
    put(b'\r');
    put(b'\n');
}
