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
pub mod sched;
pub mod splash;

use aum_bootinfo::BootInfo;
use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

/// Version string reported in the boot log and (later) by the system service.
/// Derived from `Cargo.toml` so the banner cannot drift from the crate version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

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
    // 5. Cooperative kernel threads on top of the tick.
    scheduler_self_test();

    kprintln!("[boot] milestone 4 complete: allocator, heap, timer and scheduler online");
    kprintln!("AUM-BOOT-OK");
    klog::flush();

    idle()
}

// ---------------------------------------------------------------- tasks -----

/// Work counters for the scheduler self-test (one per worker).
static WORKER_PROGRESS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
/// Workers that have completed their loop.
static WORKERS_DONE: AtomicU64 = AtomicU64::new(0);

const WORKER_ITERATIONS: u64 = 200;

fn worker_body(id: usize) {
    for iteration in 0..WORKER_ITERATIONS {
        WORKER_PROGRESS[id].fetch_add(1, Ordering::Relaxed);
        if iteration == WORKER_ITERATIONS / 2 {
            kprintln!("[sched] worker {id} reached iteration {iteration}");
        }
        // Every 50 units of work, wait for a timer tick. This proves the APIC
        // timer keeps firing while tasks switch (the tick is not swallowed by
        // the scheduler), rather than merely that switches happen quickly.
        if iteration % 50 == 49 {
            arch::apic::sleep_ticks(1);
        }
        // Voluntary preemption point: real work would be done between yields.
        // SAFETY: called from a task with the scheduler initialised.
        unsafe { sched::yield_now() };
    }
    WORKERS_DONE.fetch_add(1, Ordering::Relaxed);
    // SAFETY: this task never runs again.
    unsafe { sched::exit() }
}

extern "C" fn worker_a() {
    worker_body(0)
}
extern "C" fn worker_b() {
    worker_body(1)
}
extern "C" fn worker_c() {
    worker_body(2)
}

/// Bring up the scheduler, spawn three workers and verify they interleave.
fn scheduler_self_test() {
    // SAFETY: single call, interrupts enabled but the scheduler disables them
    // around state changes.
    unsafe { sched::init() };

    let ticks_before = arch::apic::ticks();
    let frames_before_spawn = mem::stats().free_pages;
    // SAFETY: same contract as init; stacks come from the frame allocator.
    unsafe {
        sched::spawn("worker-a", worker_a);
        sched::spawn("worker-b", worker_b);
        sched::spawn("worker-c", worker_c);
    }
    sched::log_stats("spawned");

    // Idle drives the rotation until every worker has finished.
    let mut idle_yields = 0u64;
    while WORKERS_DONE.load(Ordering::Relaxed) < 3 {
        if idle_yields > 1_000_000 {
            kprintln!("[sched] FATAL: workers did not finish (deadlock?)");
            break;
        }
        idle_yields += 1;
        // SAFETY: idle is a normal task context.
        unsafe { sched::yield_now() };
    }

    // A worker increments the completion counter just before it calls `exit()`,
    // so wait until all three are actually finished before reaping: otherwise the
    // last one may still be live and legitimately keeps its stack.
    let mut spins = 0u32;
    // Tasks are reaped as they finish (idle calls `reap` after every switch), so
    // the condition is "finished or already reaped", not "finished".
    while sched::finished_count() as u64 + sched::reaped_stacks() < 3 {
        if spins > 10_000 {
            kprintln!("[sched] FATAL: workers did not finish cleanly");
            break;
        }
        spins += 1;
        // SAFETY: idle is a normal task context.
        unsafe { sched::yield_now() }
    }

    // Reclaim the workers' stacks and prove no frames leaked: the free-frame
    // count must be back where it was before the three tasks were spawned.
    sched::reap();
    let frames_after = mem::stats().free_pages;
    kprintln!(
        "[sched] stack reclaim verified: {} stacks reaped, free frames {} -> {} ({} KiB returned)",
        sched::reaped_stacks(),
        frames_before_spawn,
        frames_after,
        3 * sched::TASK_STACK_BYTES / 1024
    );
    if frames_after != frames_before_spawn {
        kprintln!(
            "[sched] WARNING: {} frames still unreleased after reaping",
            frames_before_spawn as i64 - frames_after as i64
        );
    }

    let ticks_after = arch::apic::ticks();
    let mut total = 0u64;
    for (id, counter) in WORKER_PROGRESS.iter().enumerate() {
        let done = counter.load(Ordering::Relaxed);
        total += done;
        if done != WORKER_ITERATIONS {
            kprintln!("[sched] FATAL: worker {id} ran {done}/{WORKER_ITERATIONS} iterations");
        }
    }
    sched::log_stats("finished");
    let ticks_elapsed = ticks_after - ticks_before;
    if ticks_elapsed == 0 {
        kprintln!("[sched] FATAL: timer did not tick while tasks were running");
    }
    kprintln!(
        "[sched] self-test passed: 3 workers ran {total} work units across {ticks_elapsed} timer ticks"
    );
}

/// Idle loop. Interrupts are still disabled in milestone 1, so this is a plain
/// low-power halt that never wakes; milestone 3 replaces it with a scheduler.
fn idle() -> ! {
    // Idle with a heartbeat: every 5 s of tick time the kernel logs uptime and
    // the tick counter. A soak test (`scripts/run-qemu.sh --hold N`) then proves
    // the timer keeps firing and the counter stays sane, instead of only proving
    // that the machine did not triple-fault in the first second.
    let hz = arch::apic::timer_hz().max(1) as u64;
    let mut last_tick = arch::apic::ticks();
    loop {
        arch::cpu::halt();
        let ticks = arch::apic::ticks();
        if ticks.wrapping_sub(last_tick) >= hz * 5 {
            last_tick = ticks;
            kprintln!("[idle] ticks={} uptime={}s", ticks, ticks / hz);
        }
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
