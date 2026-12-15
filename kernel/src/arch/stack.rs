//! Kernel stacks.
//!
//! The loader hands over a stack it allocated from firmware memory. That stack
//! is usable but belongs to the loader's address space assumptions, so the very
//! first kernel action is to move to a stack inside the kernel image itself
//! (mapped read/write by the boot page tables).

use aum_bootinfo::BootInfo;
use core::arch::naked_asm;

/// Main kernel stack size. Interrupts use a separate stack (see `idt`).
pub const KERNEL_STACK_SIZE: usize = 128 * 1024;

#[repr(C, align(16))]
struct Stack([u8; KERNEL_STACK_SIZE]);

static mut KERNEL_STACK: Stack = Stack([0; KERNEL_STACK_SIZE]);

/// Top (highest address) of the main kernel stack.
pub fn top() -> u64 {
    // SAFETY: address arithmetic on a static, no aliasing.
    core::ptr::addr_of_mut!(KERNEL_STACK) as u64 + KERNEL_STACK_SIZE as u64
}

/// Switch to the kernel stack and call `entry(boot_info)`.
///
/// # Safety
/// Called exactly once from `kernel_entry`; the passed function must never
/// return (`-> !`), otherwise `ud2` traps.
#[unsafe(naked)]
pub unsafe extern "C" fn switch_to_kernel_stack(
    entry: extern "C" fn(*const BootInfo) -> !,
    boot_info: *const BootInfo,
) -> ! {
    naked_asm!(
        "mov rax, rdi",                     // entry point
        "mov rdi, rsi",                     // first argument
        "lea rsp, [rip + {stack} + 131072]",
        "and rsp, -16",
        "xor rbp, rbp",                     // terminate backtraces here
        "call rax",
        "ud2",
        stack = sym KERNEL_STACK,
    )
}
