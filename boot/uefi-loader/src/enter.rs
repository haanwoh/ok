//! Final transition into the kernel.
//!
//! Runs *after* `ExitBootServices`: no firmware services may be called past this
//! point, so the sequence is deliberately minimal and self-contained.

use core::arch::asm;

/// Load the boot page tables and jump to `entry` in long mode.
///
/// # Safety
/// * `cr3` must be the physical address of a valid PML4 built by `paging::build`.
/// * `entry` and `boot_info` must be mapped by those tables.
/// * `stack_top` must point to the top of a writable, 16-byte aligned stack.
/// * Firmware boot services must already be gone.
pub unsafe fn jump_to_kernel(cr3: u64, entry: u64, boot_info: u64, stack_top: u64) -> ! {
    // SAFETY: contract above; interrupts are disabled before the switch so no
    // firmware interrupt handler can run against the new address space.
    unsafe {
        asm!(
            "cli",
            "mov cr3, {cr3}",
            "mov rsp, {stack}",
            "xor rbp, rbp",
            "mov rdi, {bi}",
            "jmp {entry}",
            cr3 = in(reg) cr3,
            stack = in(reg) stack_top,
            bi = in(reg) boot_info,
            entry = in(reg) entry,
            options(noreturn, nostack),
        );
    }
}
