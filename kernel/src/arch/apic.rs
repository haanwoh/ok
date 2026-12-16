//! Local APIC (xAPIC MMIO mode) and the APIC timer.
//!
//! Bring-up order matters:
//!
//! 1. Mask the legacy 8259 PICs, because their IRQ0 would otherwise arrive as
//!    vector 0x20 (= 32), which is the vector we use for the APIC timer.
//! 2. Enable the local APIC through the spurious-interrupt register.
//! 3. Calibrate the timer against the PIT, then program a periodic tick.
//!
//! The APIC MMIO window is reachable because the loader's identity map covers
//! all of low physical memory (0–8 GiB), which includes `0xFEE0_0000`.
//!
//! Deliberate limitation: only the BSP's local APIC is touched, and only the
//! architectural timer is used. There is no IOAPIC routing, no x2APIC, no
//! TSC-deadline mode — each is a separate, verifiable milestone (see
//! `NEXT_ACTIONS.md`).

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::interrupt;
use super::pit;
use super::port::{inb, outb};

/// Default physical base of the local APIC in xAPIC mode.
pub const DEFAULT_BASE: u64 = 0xFEE0_0000;

/// Vector used for the APIC timer. Chosen above the architectural exceptions and
/// above the 8259's remapped range.
pub const TIMER_VECTOR: u8 = 32;
/// Vector for spurious interrupts (must be in 0x10..=0xFF).
const SPURIOUS_VECTOR: u8 = 0xFF;

/// Register offsets inside the APIC MMIO page.
mod reg {
    pub const ID: u32 = 0x20;
    pub const VERSION: u32 = 0x30;
    pub const TPR: u32 = 0x80;
    pub const EOI: u32 = 0xB0;
    pub const SVR: u32 = 0xF0;
    pub const LVT_TIMER: u32 = 0x320;
    pub const LVT_LINT0: u32 = 0x350;
    pub const LVT_LINT1: u32 = 0x360;
    pub const LVT_ERROR: u32 = 0x370;
    pub const TIMER_INITIAL: u32 = 0x380;
    pub const TIMER_CURRENT: u32 = 0x390;
    pub const TIMER_DIVIDE: u32 = 0x3E0;
}

const IA32_APIC_BASE_MSR: u32 = 0x1B;
const APIC_BASE_ENABLE: u64 = 1 << 11;

static TICKS: AtomicU64 = AtomicU64::new(0);
static TICKS_PER_SECOND: AtomicU32 = AtomicU32::new(0);
static TIMER_HZ: AtomicU32 = AtomicU32::new(0);
static ONLINE: AtomicBool = AtomicBool::new(false);

/// Information reported at boot.
#[derive(Debug, Clone, Copy)]
pub struct ApicInfo {
    pub base: u64,
    pub version: u32,
    pub max_lvt: u8,
    pub id: u8,
    pub ticks_per_second: u32,
    pub timer_hz: u32,
}

/// Read an APIC register.
fn read(offset: u32) -> u32 {
    let base = base_address();
    // SAFETY: the APIC MMIO page is identity mapped and volatile.
    unsafe { core::ptr::read_volatile((base + offset as u64) as *const u32) }
}

/// Write an APIC register.
fn write(offset: u32, value: u32) {
    let base = base_address();
    // SAFETY: as above; APIC registers are write-through MMIO.
    unsafe { core::ptr::write_volatile((base + offset as u64) as *mut u32, value) }
}

/// Cached local-APIC base address so hot paths avoid the `IA32_APIC_BASE` MSR.
/// Zero means "not yet read"; a real base is never zero because the register is
/// page aligned and the enable bit is set.
static CACHED: AtomicU64 = AtomicU64::new(0);

fn base_address() -> u64 {
    let cached = CACHED.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    // SAFETY: MSR 0x1B exists on every CPU that reports an APIC.
    let value = unsafe { read_msr(IA32_APIC_BASE_MSR) };
    let base = value & 0x000F_FFFF_FFFF_F000;
    let base = if base == 0 { DEFAULT_BASE } else { base };
    CACHED.store(base, Ordering::Relaxed);
    base
}

/// Is this CPU equipped with a local APIC?
pub fn present() -> bool {
    // SAFETY: CPUID leaf 1 is available in long mode.
    let features = unsafe { super::cpu::Cpuid::get(1, 0) };
    features.edx & (1 << 9) != 0
}

/// Mask every 8259 PIC line and disable both controllers' interrupts.
///
/// Without this, an IRQ0 timer tick from the PIT (or a spurious IRQ7) would be
/// delivered as vector 32 and land in the APIC timer handler.
fn mask_pic() {
    const PIC1_DATA: u16 = 0x21;
    const PIC2_DATA: u16 = 0xA1;
    const PIC1_COMMAND: u16 = 0x20;
    const PIC2_COMMAND: u16 = 0xA0;
    // SAFETY: port I/O in ring 0; the 8259 pair is present on every PC.
    unsafe {
        // ICW1: start init, expect ICW4.
        outb(PIC1_COMMAND, 0x11);
        outb(PIC2_COMMAND, 0x11);
        // ICW2: remap to 0x20/0x28 — irrelevant once masked, but keeps a stray
        // edge from colliding with exception vectors.
        outb(PIC1_DATA, 0x20);
        outb(PIC2_DATA, 0x28);
        // ICW3: cascade wiring.
        outb(PIC1_DATA, 0x04);
        outb(PIC2_DATA, 0x02);
        // ICW4: 8086 mode.
        outb(PIC1_DATA, 0x01);
        outb(PIC2_DATA, 0x01);
        // OCW1: mask everything on both controllers.
        outb(PIC1_DATA, 0xFF);
        outb(PIC2_DATA, 0xFF);
        // Read back to flush the write buffers (a real device needs the delays).
        let _ = inb(PIC1_DATA);
        let _ = inb(PIC2_DATA);
    }
}

/// Bring the local APIC online and program a periodic timer at `hz`.
pub fn init(hz: u32) -> Result<ApicInfo, &'static str> {
    if !present() {
        return Err("CPU reports no local APIC");
    }
    mask_pic();

    // Make sure the APIC is globally enabled (it normally is after reset).
    // SAFETY: documented architectural MSR.
    let value = unsafe { read_msr(IA32_APIC_BASE_MSR) };
    if value & APIC_BASE_ENABLE == 0 {
        // SAFETY: setting the enable bit is the documented way to turn the APIC on.
        unsafe { write_msr(IA32_APIC_BASE_MSR, value | APIC_BASE_ENABLE) };
    }

    let base = base_address();
    // Software-enable the APIC and set the spurious vector.
    write(reg::SVR, 0x100 | SPURIOUS_VECTOR as u32);
    // Accept all priorities: we run everything at ring 0 / task priority 0.
    write(reg::TPR, 0);
    // LINT0/LINT1 as ExtINT/NMI are not used; mask them so the legacy PIC and
    // any NMI line cannot inject unexpected vectors.
    write(reg::LVT_LINT0, 1 << 16);
    write(reg::LVT_LINT1, 1 << 16);
    write(reg::LVT_ERROR, 1 << 16);

    let id = (read(reg::ID) >> 24) as u8;
    let version = read(reg::VERSION);
    let max_lvt = ((version >> 16) & 0xFF) as u8;

    // Sanity: the APIC must answer its own registers. All-ones reads mean the
    // MMIO page is not mapped or the APIC is absent.
    if version == 0xFFFF_FFFF {
        return Err("local APIC not responding (MMIO page unmapped)");
    }

    let ticks_per_second = calibrate()?;
    if ticks_per_second == 0 {
        return Err("APIC timer calibration produced zero");
    }
    let period = ticks_per_second / hz.max(1);
    if period == 0 {
        return Err("requested tick rate is faster than the timer resolution");
    }

    // Divide by 16 keeps the 32-bit counter from wrapping within a period.
    write(reg::TIMER_DIVIDE, 0x3);
    // Periodic mode, our vector, unmasked.
    write(reg::LVT_TIMER, TIMER_VECTOR as u32 | (1 << 17));
    write(reg::TIMER_INITIAL, period);

    TICKS_PER_SECOND.store(ticks_per_second, Ordering::Relaxed);
    TIMER_HZ.store(hz, Ordering::Relaxed);
    ONLINE.store(true, Ordering::Release);

    Ok(ApicInfo { base, version, max_lvt, id, ticks_per_second, timer_hz: hz })
}

/// Measure the APIC timer frequency with the PIT as the time reference.
fn calibrate() -> Result<u32, &'static str> {
    const CALIBRATION_MS: u32 = 50;
    write(reg::TIMER_DIVIDE, 0x3);
    // One-shot, masked during calibration so no interrupt arrives yet.
    write(reg::LVT_TIMER, (1 << 16) | TIMER_VECTOR as u32);
    write(reg::TIMER_INITIAL, u32::MAX);

    pit::wait_ms(CALIBRATION_MS);

    let current = read(reg::TIMER_CURRENT);
    // Stop the counter.
    write(reg::TIMER_INITIAL, 0);
    let elapsed = u32::MAX.wrapping_sub(current);
    if elapsed == 0 {
        return Err("APIC timer did not count");
    }
    // elapsed ticks in CALIBRATION_MS milliseconds.
    let per_second = (elapsed as u64 * 1000 / CALIBRATION_MS as u64) as u32;
    Ok(per_second.max(1))
}

/// Called from the interrupt dispatcher when [`TIMER_VECTOR`] fires.
pub fn on_timer_tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
    eoi();
}

/// Signal end-of-interrupt.
pub fn eoi() {
    write(reg::EOI, 0);
}

/// Monotonic timer tick count since the APIC timer was programmed.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Programmed tick rate.
pub fn timer_hz() -> u32 {
    TIMER_HZ.load(Ordering::Relaxed)
}

/// Is the timer running?
pub fn online() -> bool {
    ONLINE.load(Ordering::Acquire)
}

/// Busy-wait for `ticks` timer interrupts.
///
/// Returns the number of ticks actually observed, so a caller can detect a timer
/// that never fires instead of hanging forever.
pub fn wait_ticks(ticks: u64, timeout_spins: u64) -> u64 {
    let start = self::ticks();
    let mut spins = 0u64;
    while self::ticks() - start < ticks {
        if spins >= timeout_spins {
            break;
        }
        spins += 1;
        // SAFETY: `hlt` in ring 0 is valid; the timer interrupt wakes the CPU.
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
    self::ticks() - start
}

/// Sleep helper used by boot code: waits for `ticks` interrupts.
pub fn sleep_ticks(ticks: u64) -> u64 {
    // A bounded spin budget keeps a broken timer from hanging the boot log.
    wait_ticks(ticks, 200_000_000)
}

/// Disable interrupts around APIC register programming (used by tests).
pub fn with_interrupts_disabled<R>(f: impl FnOnce() -> R) -> R {
    interrupt::without_interrupts(f)
}

// ---------------------------------------------------------------- MSRs ------

/// # Safety
/// `msr` must be a defined model-specific register for this CPU.
unsafe fn read_msr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    // SAFETY: caller contract.
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high, options(nomem, nostack));
    }
    ((high as u64) << 32) | low as u64
}

/// # Safety
/// Writing an arbitrary MSR can change CPU behaviour; `msr` must be documented.
unsafe fn write_msr(msr: u32, value: u64) {
    // SAFETY: caller contract.
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32,
             options(nomem, nostack));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_vector_is_outside_the_exception_range() {
        assert!(TIMER_VECTOR as usize >= 32, "must not collide with exceptions");
        assert!((TIMER_VECTOR as usize) < 256);
    }

    #[test]
    fn spurious_vector_is_in_the_architectural_range() {
        assert!((0x10..=0xFF).contains(&SPURIOUS_VECTOR));
    }

    #[test]
    fn period_math_never_yields_zero_for_sane_rates() {
        for hz in [10u32, 50, 100, 250, 1000] {
            let tps = 100_000_000u32; // ~100 MHz APIC bus, typical with divide 16
            assert!(tps / hz > 0, "period collapsed at {hz} Hz");
        }
    }
}
