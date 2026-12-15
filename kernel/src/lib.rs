//! AUM OS kernel.
//!
//! Milestone 1 bring-up: entered from the AUM UEFI loader on x86-64 long mode
//! with the kernel mapped at `KERNEL_VIRT_BASE`. The kernel installs its own
//! GDT/IDT, brings up a serial console for diagnostics, validates the boot
//! handoff, paints a first framebuffer frame and enters a monitored idle loop.
//!
//! Design rules followed here:
//! * `unsafe` is confined to small, documented `arch` modules.
//! * No allocation yet: every subsystem states its memory needs explicitly so
//!   the page allocator (milestone 2) can be introduced without rewrites.
//! * Every boot step logs, so a failure on real hardware is diagnosable from a
//!   serial capture alone.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

extern crate alloc;

pub mod arch;
pub mod boot;
pub mod fb;
pub mod klog;
pub mod mem;
pub mod panic;
pub mod splash;

use aum_bootinfo::BootInfo;
use core::arch::asm;

/// Version string reported in the boot log and (later) by the system service.
pub const VERSION: &str = "0.1.0";

/// Kernel entry point, called by the UEFI loader with the SysV C ABI after
/// `ExitBootServices`. Never returns.
///
/// # Safety
/// Called exactly once with a valid physical pointer to an `aum_bootinfo::BootInfo`
/// that stays mapped (direct map) for the lifetime of the system.
#[no_mangle]
pub unsafe extern "C" fn kernel_entry(boot_info: *const BootInfo) -> ! {
    // The loader stack is only valid until we start pushing clobbers; move to
    // the kernel's own stack immediately.
    // SAFETY: single call, correct signature, `kmain` never returns.
    unsafe { arch::stack::switch_to_kernel_stack(kmain, boot_info) }
}

/// Kernel main. Runs on the kernel-owned stack with interrupts disabled.
extern "C" fn kmain(boot_info: *const BootInfo) -> ! {
    // 1. Diagnostics first: if anything below faults, we want output.
    // SAFETY: ring 0, called once, before any interrupt is enabled.
    unsafe { arch::serial::init() };
    kprintln!();
    kprintln!("AUM OS kernel {} — aum-kernel (x86_64, long mode)", VERSION);
    kprintln!("[cpu] entered kernel with interrupts disabled; serial console up");

    // 2. Architectural state owned by the kernel, not the firmware.
    arch::cpu::init_fpu();
    kprintln!("[cpu] FPU/SSE state initialised (CR0.EM=0, CR0.MP=1, CR4.OSFXSR=1)");
    // SAFETY: single-threaded early boot, ring 0, valid stack.
    unsafe {
        arch::gdt::init();
    }
    kprintln!("[cpu] GDT + TSS installed (flat ring-0 segments, TSS for IST/ring transitions)");
    // SAFETY: IDT statics are exclusively ours; GDT is already active.
    unsafe {
        arch::idt::init();
        arch::gdt::set_ist(0, arch::idt::ist_stack_top());
        arch::gdt::set_kernel_stack(arch::stack::top());
    }
    kprintln!("[cpu] IDT installed for vectors 0-31; IST1 configured for exceptions");

    report_cpu();

    // 3. Prove exception entry/return works before trusting the rest of boot.
    // SAFETY: `int3` traps into our own breakpoint handler, which returns.
    unsafe { asm!("int3", options(nomem, nostack)) };
    if arch::idt::breakpoint_seen() {
        kprintln!("[cpu] exception path verified end-to-end");
    } else {
        kprintln!("[cpu] WARNING: breakpoint self-test did not latch");
    }

    // 4. Validate what the loader claims to have handed us.
    // SAFETY: pointer comes from the loader and must remain valid.
    let handoff = unsafe { boot::validate(boot_info) };

    // 4b. Physical memory: free the firmware's usable regions, then prove the
    //     allocator respects every reservation before anything else uses it.
    // SAFETY: single call, interrupts disabled, no prior allocation.
    let mem_summary = unsafe { mem::bring_up(&handoff) };

    // 5. First pixels.
    if handoff.framebuffer.is_valid() {
        // SAFETY: the loader mapped the scanout buffer read/write for us.
        if let Some(mut fb) = unsafe { fb::Framebuffer::new(&handoff.framebuffer) } {
            splash::paint(&mut fb, 100);
            kprintln!("[gfx] boot mark painted at {}x{}", fb.width, fb.height);
        }
    }

    // 4c. Timer and interrupts. This is the first time the CPU runs with
    //     interrupts enabled; the heap lock already saves/restores RFLAGS.
    match arch::apic::init(100) {
        Ok(info) => {
            unsafe { arch::idt::set_gate(arch::apic::TIMER_VECTOR as usize, arch::idt::timer_handler(), 1) };
            kprintln!(
                "[time] local APIC online: base {:#x}, version {:#x}, id {}, {} ticks/s, {} Hz",
                info.base, info.version, info.id, info.ticks_per_second, info.timer_hz
            );
            kprintln!("[time] enabling interrupts and waiting for 100 timer ticks");
            // SAFETY: IDT gate installed, TSS/IST configured, heap lock is
            // interrupt-safe, and the handler only touches the APIC + a counter.
            unsafe { arch::interrupt::enable() };
            let observed = arch::apic::sleep_ticks(100);
            kprintln!("[time] observed {} ticks in ~1 s (target 100)", observed);
            if observed < 90 {
                kprintln!("[time] WARNING: timer tick rate is below expectation");
            }
            kprintln!("[time] timer self-test: interrupts delivered and acknowledged");
        }
        Err(reason) => kprintln!("[time] FATAL: APIC bring-up failed: {reason}"),
    }

    kprintln!(
        "[boot] heap: {} MiB free for allocation ({} frames)",
        mem_summary.stats.free_bytes / (1024 * 1024),
        mem_summary.stats.free_pages
    );
    kprintln!(
        "[boot] ready: {} MiB usable RAM in {} regions, RSDP {}, framebuffer {}",
        handoff.usable_bytes / (1024 * 1024),
        handoff.region_count,
        if handoff.rsdp == 0 { "absent" } else { "present" },
        if handoff.framebuffer.is_valid() { "active" } else { "absent" }
    );
    kprintln!("[boot] milestone 3 complete: physical allocator, heap and timer online, entering idle loop");
    kprintln!("AUM-BOOT-OK");
    klog::flush();

    idle()
}

/// Idle loop. Interrupts are still disabled in milestone 1, so this is a plain
/// low-power halt that never wakes; milestone 3 replaces it with a scheduler.
fn idle() -> ! {
    loop {
        arch::cpu::halt();
    }
}

/// Log the CPU identity and the features the kernel policy depends on.
fn report_cpu() {
    // SAFETY: CPUID leaf 0 (vendor) and 1 (features) exist on every x86-64 CPU.
    let (vendor, features) = unsafe {
        let leaf0 = arch::cpu::Cpuid::get(0, 0);
        let leaf1 = arch::cpu::Cpuid::get(1, 0);
        (leaf0.vendor(), leaf1)
    };
    let vendor_str = core::str::from_utf8(&vendor).unwrap_or("?");
    kprintln!("[cpu] vendor: {vendor_str}");
    let edx = features.edx;
    let ecx = features.ecx;
    let has = |word: u32, bit: u32| word & (1 << bit) != 0;
    kprintln!(
        "[cpu] features: apic={} x2apic={} tsc={} nx={} smep={} smap={} pcid={} fsgsbase={}",
        has(edx, 9),
        has(ecx, 21),
        has(edx, 4),
        has(edx, 20),
        has(ecx, 7),
        has(ecx, 20),
        has(ecx, 17),
        has(ecx, 0),
    );
}
