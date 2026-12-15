//! 8254 PIT channel 2 as a short, precise time reference.
//!
//! The APIC timer's frequency is a per-machine constant that firmware does not
//! report, so it has to be measured. The PIT is the traditional reference: its
//! input clock is 1.193182 MHz on every PC-compatible machine, and channel 2 is
//! gated by port 0x61, which means measuring with it does not disturb the
//! (masked) timer IRQ on channel 0.
//!
//! Only short delays are supported: 16-bit counter, so ≤ 54.9 ms per call. Longer
//! waits are built from repeated calls.

use super::port::{inb, outb};

/// PIT input clock in Hz.
pub const PIT_HZ: u32 = 1_193_182;
const MAX_MS_PER_CALL: u32 = 50;

const CHANNEL2: u16 = 0x42;
const COMMAND: u16 = 0x43;
const PORT_61: u16 = 0x61;

/// Wait roughly `ms` milliseconds (best effort, ±1 PIT tick of granularity).
pub fn wait_ms(ms: u32) {
    let mut remaining = ms;
    while remaining > 0 {
        let chunk = remaining.min(MAX_MS_PER_CALL);
        wait_ms_once(chunk);
        remaining -= chunk;
    }
}

fn wait_ms_once(ms: u32) {
    let count = ((PIT_HZ as u64 * ms as u64) / 1000).min(0xFFFF) as u16;
    if count == 0 {
        return;
    }
    // SAFETY: port I/O in ring 0; the PIT is present on all PC-compatible
    // machines and QEMU implements it.
    unsafe {
        // Gate channel 2 off (bit 0 of port 0x61) and disable the speaker.
        let port = inb(PORT_61);
        outb(PORT_61, (port & 0xFC) | 0x01);

        // Channel 2, lobyte/hibyte access, mode 0 (interrupt on terminal count),
        // binary counting.
        outb(COMMAND, 0b1011_0000);
        outb(CHANNEL2, (count & 0xFF) as u8);
        outb(CHANNEL2, (count >> 8) as u8);

        // Start the countdown by clearing the gate.
        let port = inb(PORT_61);
        outb(PORT_61, port & 0xFE);
    }

    // Poll OUT (bit 5 of port 0x61) until the counter reaches terminal count.
    let mut guard = 0u64;
    loop {
        // SAFETY: reading a status port.
        let status = unsafe { inb(PORT_61) };
        if status & 0x20 != 0 {
            break;
        }
        guard += 1;
        if guard > 50_000_000 {
            // Never spin forever in boot code: the guard is far longer than any
            // legitimate countdown at these frequencies.
            break;
        }
        core::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_millisecond_fits_in_the_counter() {
        let count = (PIT_HZ as u64 * 1) / 1000;
        assert!(count < 0xFFFF);
        assert!(count > 1000);
    }

    #[test]
    fn chunking_never_exceeds_the_counter_width() {
        let count = (PIT_HZ as u64 * MAX_MS_PER_CALL as u64) / 1000;
        assert!(count <= 0xFFFF, "chunk is wider than the 16-bit counter");
    }
}
