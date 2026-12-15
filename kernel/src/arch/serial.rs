//! 16550-compatible UART driver for COM1.
//!
//! Used as the primary diagnostic channel: it works on every x86 machine and
//! under QEMU (`-serial stdio`), which makes automated boot verification
//! possible without reading the screen.

use super::port::{inb, io_wait, outb};
use core::fmt;

/// Standard I/O port of the first serial port.
pub const COM1: u16 = 0x3F8;

const LSR_DATA_READY: u8 = 0x01;
const LSR_THR_EMPTY: u8 = 0x20;

/// Initialised flag; avoids re-programming the UART from panic paths.
static mut INITIALISED: bool = false;

/// Program COM1 to 115200 8N1 with FIFOs enabled and no interrupts.
///
/// # Safety
/// Must be called once, before any other serial access, with the kernel running
/// in ring 0.
pub unsafe fn init() {
    unsafe {
        outb(COM1 + 1, 0x00); // disable interrupts
        outb(COM1 + 3, 0x80); // enable DLAB
        outb(COM1 + 0, 0x01); // divisor low: 1 -> 115200 baud
        outb(COM1 + 1, 0x00); // divisor high
        outb(COM1 + 3, 0x03); // 8 bits, no parity, one stop bit
        outb(COM1 + 2, 0xC7); // enable FIFO, clear, 14-byte threshold
        outb(COM1 + 4, 0x0B); // IRQs enabled, RTS/DSR set
        INITIALISED = true;
    }
}

/// Best-effort transmit of one byte. Drops the byte if the UART never drains.
pub fn write_byte(byte: u8) {
    // SAFETY: only touches COM1 registers, which we own after `init`.
    unsafe {
        if !INITIALISED {
            return;
        }
        // Bounded wait: a broken/missing UART must never hang the kernel.
        let mut spins = 0u32;
        while spins < 100_000 {
            if inb(COM1 + 5) & LSR_THR_EMPTY != 0 {
                outb(COM1, byte);
                return;
            }
            spins += 1;
        }
    }
}

/// Wait (bounded) for a received byte, returning `None` on timeout.
pub fn try_read_byte() -> Option<u8> {
    // SAFETY: read-only access to the LSR/RBR of our UART.
    unsafe {
        if !INITIALISED {
            return None;
        }
        let mut spins = 0u32;
        while spins < 100_000 {
            let lsr = inb(COM1 + 5);
            if lsr & LSR_DATA_READY != 0 {
                return Some(inb(COM1));
            }
            if lsr == 0xFF {
                return None; // no UART present
            }
            spins += 1;
        }
        None
    }
}

/// Drain the transmit FIFO by waiting for the transmitter to go idle.
pub fn flush() {
    // SAFETY: reads COM1 line status only.
    unsafe {
        for _ in 0..1000 {
            if inb(COM1 + 5) & 0x40 != 0 {
                break;
            }
            io_wait();
        }
    }
}

/// `core::fmt::Write` adapter so `write!`/`writeln!` work directly.
pub struct SerialWriter;

impl fmt::Write for SerialWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            if byte == b'\n' {
                write_byte(b'\r');
            }
            write_byte(byte);
        }
        Ok(())
    }
}
