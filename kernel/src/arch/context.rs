//! Kernel thread context switching.
//!
//! AUM OS threads are ring-0 tasks that share one address space, so a switch only
//! has to preserve the callee-saved registers and the stack pointer. Everything
//! else (flags, FPU state) is either caller-saved by the compiler, unchanged, or
//! already per-task by construction:
//!
//! * the FPU/SSE state is initialised once for the whole kernel and never
//!   modified by the scheduler;
//! * interrupts are disabled while a switch is in progress, and the timer handler
//!   never touches scheduler state.
//!
//! `switch` is the only assembly in the scheduler: six pushes, a stack-pointer
//! exchange, six pops and a `ret`. A newly created thread is given a synthetic
//! stack whose "return address" is [`thread_trampoline`], so it starts executing
//! with the same prologue as a resumed thread and the trampoline calls the entry
//! point. This keeps the switch path identical for first-run and resumed tasks —
//! no special cases in the asm.

use core::arch::{naked_asm, asm};

/// Callee-saved registers pushed by [`switch`], in push order.
pub const SAVED_REGS: usize = 6;

/// Save the current context into `*from` and resume the context in `*to`.
///
/// # Safety
/// `from` must be a valid, writable pointer; `to` must point at a stack prepared
/// by [`prepare_stack`] or at a context previously saved by this function. Must
/// run with interrupts disabled on a single CPU.
#[unsafe(naked)]
pub unsafe extern "C" fn switch(from: *mut u64, to: *const u64) {
    naked_asm!(
        "push rbx",
        "push rbp",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        // *from = rsp
        "mov [rdi], rsp",
        // rsp = *to
        "mov rsp, [rsi]",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbp",
        "pop rbx",
        "ret",
    )
}

/// Entry shim for a brand-new thread: enables interrupts (threads run with them
/// on) and calls the task entry point.
///
/// The task function is passed in `rbx` by [`prepare_stack`] because the stack
/// cannot carry extra arguments through `switch`.
#[unsafe(naked)]
unsafe extern "C" fn thread_trampoline() {
    naked_asm!(
        // Interrupts must be enabled in a thread: it is a normal kernel context.
        "sti",
        // `rbx` holds the task entry point (set by prepare_stack).
        "call rbx",
        // A task that returns goes to sleep forever; the scheduler never reaps a
        // running task on its own.
        "2:",
        "cli",
        "hlt",
        "jmp 2b",
    )
}

/// Build an initial context in `stack` (top-down) and return the stack pointer to
/// resume from.
///
/// Layout produced (ascending addresses): `r15, r14, r13, r12, rbp, rbx` then the
/// trampoline return address — matching the pop order in [`switch`]. `rbx`
/// carries the entry point into the trampoline.
///
/// Returns `None` if the stack is too small. The stack pointer is aligned to 16
/// bytes because the trampoline calls a C function.
///
/// # Safety
/// `stack` must point at `len` bytes of writable memory owned by the new thread.
pub unsafe fn prepare_stack(
    stack: *mut u8,
    len: usize,
    entry: extern "C" fn(),
    name: &'static str,
) -> Option<u64> {
    if len < 64 {
        return None;
    }
    let top = (stack as usize + len) & !0xF;
    // Write the name pointer just below the context so a crash dump can print it
    // without relying on allocator state.
    let name_slot = top - (SAVED_REGS + 2) * 8 - 8;
    // SAFETY: within the caller-provided stack.
    unsafe { (name_slot as *mut usize).write(name.as_ptr() as usize) };
    let base = name_slot as *mut u64;
    // SAFETY: the slots below `base` are inside the stack.
    unsafe {
        base.sub(1).write(thread_trampoline as *const () as u64); // return address
        base.sub(2).write(entry as *const () as u64); // rbx -> entry point
        base.sub(3).write(0); // rbp
        base.sub(4).write(0); // r12
        base.sub(5).write(0); // r13
        base.sub(6).write(0); // r14
        base.sub(7).write(0); // r15
        Some(base.sub(7) as u64)
    }
}

/// Read the current stack pointer (diagnostics only).
pub fn stack_pointer() -> u64 {
    let rsp: u64;
    // SAFETY: reading rsp has no side effects.
    unsafe { asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    rsp
}
