//! Cooperative kernel threads.
//!
//! Scope of this milestone, stated honestly: tasks run in ring 0, share one
//! address space and switch only when they call [`yield_now`] (or as part of the
//! scheduler's own bookkeeping). The timer tick runs and is counted, but it does
//! not preempt a task yet — preemption is the next milestone and is deliberately
//! separated because it changes the interrupt return path (the handler must
//! rewrite the saved frame, not just count).
//!
//! What is already real:
//!
//! * each task has its own stack, obtained from the frame allocator (so a stack
//!   overflow cannot silently corrupt another task);
//! * the switch path is one assembly routine with no special cases;
//! * task creation writes an initial context that enters through the same
//!   `ret`-based path as a resumed task;
//! * the scheduler keeps run-queue state consistent with interrupts disabled.

use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicU64, Ordering};

use aum_mem::PAGE_SIZE;

use crate::arch::context;
use crate::arch::interrupt;
use crate::mem;
use crate::kprintln;

/// Maximum number of tasks (including the idle task).
pub const MAX_TASKS: usize = 8;
/// Stack size per task: 16 KiB is generous for a non-reentrant kernel task.
pub const TASK_STACK_BYTES: usize = 16 * 1024;

/// Task lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Free,
    Ready,
    Running,
    Finished,
}

/// One task slot. The context pointer is the saved stack pointer.
pub struct Task {
    pub rsp: u64,
    pub stack_base: u64,
    pub state: State,
    pub name: &'static str,
    pub switches: u64,
}

impl Task {
    const fn empty() -> Self {
        Self { rsp: 0, stack_base: 0, state: State::Free, name: "", switches: 0 }
    }
}

static mut TASKS: [Task; MAX_TASKS] = [const { Task::empty() }; MAX_TASKS];
static mut CURRENT: usize = 0;
static mut INITIALISED: bool = false;
/// Total context switches performed (also used by the boot self-test).
static SWITCHES: AtomicU64 = AtomicU64::new(0);

/// Task stacks reclaimed by [`reap`].
static REAPED: AtomicU64 = AtomicU64::new(0);

/// Snapshot for logging and tests.
#[derive(Debug, Clone, Copy)]
pub struct Stats {
    pub tasks: usize,
    pub ready: usize,
    pub finished: usize,
    pub switches: u64,
}

/// Prepare the scheduler with the calling context as the idle task.
///
/// # Safety
/// Must be called exactly once from `kmain`, after the frame allocator and the
/// IDT/APIC are online, with interrupts disabled.
pub unsafe fn init() -> bool {
    if unsafe { INITIALISED } {
        return false;
    }
    // SAFETY: single-threaded init; statics are exclusively ours.
    unsafe {
        let tasks = &mut *addr_of_mut!(TASKS);
        tasks[0] = Task {
            rsp: 0,
            stack_base: 0,
            state: State::Running,
            name: "idle",
            switches: 0,
        };
        *addr_of_mut!(CURRENT) = 0;
        *addr_of_mut!(INITIALISED) = true;
    }
    true
}

/// Create a task from `entry`. Returns its id, or `None` if the table is full or
/// no stack could be allocated.
///
/// # Safety
/// Scheduler state is mutated; must be called with interrupts disabled and after
/// [`init`].
pub unsafe fn spawn(name: &'static str, entry: extern "C" fn()) -> Option<usize> {
    // Claim the slot *before* allocating: if the table is full we must not leak a
    // freshly allocated stack (the previous order did).
    let slot = unsafe {
        let tasks = &*addr_of_mut!(TASKS);
        tasks.iter().position(|t| t.state == State::Free)?
    };
    let frames = TASK_STACK_BYTES / PAGE_SIZE as usize;
    let stack = mem::alloc_contiguous(frames)?;
    // SAFETY: the frames are exclusively owned by this task; the identity map
    // makes the physical address a valid kernel pointer.
    let rsp = unsafe {
        context::prepare_stack(stack as *mut u8, TASK_STACK_BYTES, entry, name)?
    };
    // SAFETY: single-threaded mutation under the caller's interrupt contract.
    unsafe {
        let tasks = &mut *addr_of_mut!(TASKS);
        tasks[slot] = Task {
            rsp,
            stack_base: stack,
            state: State::Ready,
            name,
            switches: 0,
        };
        Some(slot)
    }
}

/// Current task id.
pub fn current() -> usize {
    // SAFETY: read of scheduler state; a torn read is impossible for usize on
    // x86-64 and callers only use it for logging.
    unsafe { CURRENT }
}

/// Statistics snapshot.
pub fn stats() -> Stats {
    let mut tasks = 0;
    let mut ready = 0;
    let mut finished = 0;
    // SAFETY: single CPU; the scheduler is only mutated with interrupts off.
    unsafe {
        let table = &*addr_of_mut!(TASKS);
        for task in table.iter() {
            match task.state {
                State::Free => {}
                State::Ready => {
                    tasks += 1;
                    ready += 1;
                }
                State::Running => tasks += 1,
                State::Finished => {
                    tasks += 1;
                    finished += 1;
                }
            }
        }
    }
    Stats { tasks, ready, finished, switches: SWITCHES.load(Ordering::Relaxed) }
}

/// Next runnable task after `from`, or `from` itself if none other exists.
///
/// The idle task (slot 0) is always runnable.
fn next_runnable(from: usize) -> usize {
    // SAFETY: single CPU, interrupts disabled by the caller.
    unsafe {
        let table = &*addr_of_mut!(TASKS);
        for offset in 1..=MAX_TASKS {
            let candidate = (from + offset) % MAX_TASKS;
            if candidate == 0 {
                // Idle is eligible only if nothing else is ready; try it last.
                continue;
            }
            if matches!(table[candidate].state, State::Ready | State::Running) {
                return candidate;
            }
        }
    }
    0
}

/// Give up the CPU to the next runnable task.
///
/// Returns immediately if no other task is runnable, so a single-task kernel
/// (and the boot self-tests) behave exactly as before.
///
/// # Safety
/// Must be called from a task context (not from an interrupt handler), with the
/// scheduler initialised.
pub unsafe fn yield_now() {
    let from = current();
    let to = next_runnable(from);
    if to == from {
        return;
    }
    // SAFETY: scheduler invariant - interrupts off across the state change and
    // the switch itself, so no handler can observe a half-updated task table.
    unsafe {
        let was_enabled = interrupt::disable_save();
        let tasks = addr_of_mut!(TASKS);
        let table = &mut *tasks;
        if table[from].state == State::Running {
            table[from].state = State::Ready;
        }
        table[to].state = State::Running;
        table[to].switches += 1;
        *addr_of_mut!(CURRENT) = to;
        SWITCHES.fetch_add(1, Ordering::Relaxed);
        let from_rsp = addr_of_mut!(table[from].rsp);
        let to_rsp = table[to].rsp;
        context::switch(from_rsp, &to_rsp);
        interrupt::restore(was_enabled);
    }
    // We are on this task's stack again: any task that finished while we were
    // switched out can now have its stack released safely.
    reap();
}

/// Number of tasks that have finished and not yet been reaped.
pub fn finished_count() -> usize {
    // SAFETY: read-only snapshot of scheduler state; a torn read cannot happen for
    // a byte-sized state field.
    unsafe {
        let table = &*addr_of_mut!(TASKS);
        table.iter().filter(|t| t.state == State::Finished).count()
    }
}

/// Total task stacks returned to the frame allocator since boot.
pub fn reaped_stacks() -> u64 {
    REAPED.load(Ordering::Relaxed)
}

/// Return the stacks of finished tasks to the frame allocator.
///
/// Called from the *next* task's context (never from the task being reaped), so
/// the memory being freed is not the memory currently being executed on.
/// Returns the number of stacks reclaimed.
pub fn reap() -> usize {
    let mut reaped = 0;
    // SAFETY: single CPU; interrupts are masked around the table mutation and
    // every stack freed here belongs to a task that can never run again.
    unsafe {
        let was_enabled = interrupt::disable_save();
        let table = &mut *addr_of_mut!(TASKS);
        for task in table.iter_mut() {
            // `State::Finished` is the only thing that says "this stack is
            // outstanding"; the address itself is never used as a sentinel (a
            // legitimate stack can be based at a low address, and the allocator
            // once handed out frame 0).
            if task.state == State::Finished {
                let frames = TASK_STACK_BYTES / PAGE_SIZE as usize;
                match mem::free_contiguous(task.stack_base, frames) {
                    Ok(()) => {
                        task.stack_base = 0;
                        task.state = State::Free;
                        reaped += 1;
                        REAPED.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(err) => {
                        // Loud, because a failure here is a leak that will never be
                        // reclaimed: the task is already Finished and unreapable.
                        crate::kprintln!(
                            "[sched] WARNING: could not release task stack {:#x}: {:?}",
                            task.stack_base,
                            err
                        );
                    }
                }
            }
        }
        interrupt::restore(was_enabled);
    }
    reaped
}

/// Mark the calling task as finished and switch away for the last time.
///
/// # Safety
/// Called by a task that will not run again.
pub unsafe fn exit() -> ! {
    let from = current();
    // SAFETY: see `yield_now`; the task's stack is intentionally not freed yet
    // (the idle task reaps it once it is not the running stack).
    unsafe {
        let table = &mut *addr_of_mut!(TASKS);
        table[from].state = State::Finished;
    }
    // Switch to idle forever.
    unsafe {
        let table = &mut *addr_of_mut!(TASKS);
        table[0].state = State::Running;
        *addr_of_mut!(CURRENT) = 0;
        let from_rsp = addr_of_mut!(table[from].rsp);
        let to_rsp = table[0].rsp;
        SWITCHES.fetch_add(1, Ordering::Relaxed);
        context::switch(from_rsp, &to_rsp);
    }
    // The idle task resumes here only if something went very wrong.
    kprintln!("[sched] FATAL: finished task resumed");
    crate::arch::cpu::park();
}

/// Log the scheduler state.
pub fn log_stats(prefix: &str) {
    let stats = stats();
    kprintln!(
        "[sched] {prefix}: {} tasks ({} ready, {} finished), {} switches",
        stats.tasks,
        stats.ready,
        stats.finished,
        stats.switches
    );
}
