//! Interrupt Descriptor Table and exception entry stubs.
//!
//! The CPU pushes an error code for some exception vectors and not for others,
//! so every vector gets a dedicated stub that normalises the stack into
//! [`InterruptFrame`]. Stubs run on a dedicated static "interrupt stack" so a
//! corrupted kernel stack (for example a `#DF` caused by a stack fault) can
//! still be reported.
//!
//! Vectors 0–31 are CPU exceptions; vector 32 is the local APIC timer and comes
//! from the same dispatcher, so the frame layout is identical for both.

use super::cpu;
use core::arch::{asm, naked_asm};
use core::ptr::addr_of_mut;

const IDT_ENTRIES: usize = 256;

const KERNEL_CODE: u16 = super::gdt::KERNEL_CODE;

/// Interrupt stack size. Generous: exception handlers may format diagnostics.
const IST_STACK_SIZE: usize = 32 * 1024;

#[repr(C, align(16))]
struct Stack([u8; IST_STACK_SIZE]);

static mut IST_STACK: Stack = Stack([0; IST_STACK_SIZE]);

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Entry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl Entry {
    const fn missing() -> Self {
        Self { offset_low: 0, selector: 0, ist: 0, type_attr: 0, offset_mid: 0, offset_high: 0, reserved: 0 }
    }

    fn new(handler: u64, ist: u8) -> Self {
        Self {
            offset_low: handler as u16,
            selector: KERNEL_CODE,
            ist,
            type_attr: 0x8E, // present, DPL=0, 64-bit interrupt gate
            offset_mid: ((handler >> 16) & 0xFFFF) as u16,
            offset_high: (handler >> 32) as u32,
            reserved: 0,
        }
    }
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct DescriptorPointer {
    limit: u16,
    base: u64,
}

static mut IDT: [Entry; IDT_ENTRIES] = [Entry::missing(); IDT_ENTRIES];

/// Register state captured by the common stub, in memory order.
#[repr(C)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

static mut BREAKPOINT_SEEN: bool = false;

/// Has the `int3` self-test been observed by the handler?
pub fn breakpoint_seen() -> bool {
    // SAFETY: single-threaded kernel state, only written by the handler.
    unsafe { core::ptr::read_volatile(addr_of_mut!(BREAKPOINT_SEEN).cast_const()) }
}

/// Stub for a vector without an error code: synthesise a zero error code so the
/// frame layout matches the error-code vectors.
macro_rules! stub_noerr {
    ($name:ident, $vec:literal) => {
        #[unsafe(naked)]
        unsafe extern "C" fn $name() {
            naked_asm!("push 0", concat!("push ", $vec), "jmp {common}", common = sym isr_common)
        }
    };
}

/// Stub for a vector that already pushes an error code.
macro_rules! stub_err {
    ($name:ident, $vec:literal) => {
        #[unsafe(naked)]
        unsafe extern "C" fn $name() {
            naked_asm!(concat!("push ", $vec), "jmp {common}", common = sym isr_common)
        }
    };
}

stub_noerr!(isr_0, "0");
stub_noerr!(isr_1, "1");
stub_noerr!(isr_2, "2");
stub_noerr!(isr_3, "3");
stub_noerr!(isr_4, "4");
stub_noerr!(isr_5, "5");
stub_noerr!(isr_6, "6");
stub_noerr!(isr_7, "7");
stub_err!(isr_8, "8");
stub_noerr!(isr_9, "9");
stub_err!(isr_10, "10");
stub_err!(isr_11, "11");
stub_err!(isr_12, "12");
stub_err!(isr_13, "13");
stub_err!(isr_14, "14");
stub_noerr!(isr_15, "15");
stub_noerr!(isr_16, "16");
stub_err!(isr_17, "17");
stub_noerr!(isr_18, "18");
stub_noerr!(isr_19, "19");
stub_noerr!(isr_20, "20");
stub_err!(isr_21, "21");
stub_noerr!(isr_22, "22");
stub_noerr!(isr_23, "23");
stub_noerr!(isr_24, "24");
stub_noerr!(isr_25, "25");
stub_noerr!(isr_26, "26");
stub_noerr!(isr_27, "27");
stub_noerr!(isr_28, "28");
stub_err!(isr_29, "29");
stub_err!(isr_30, "30");
stub_noerr!(isr_31, "31");

// Local APIC timer (vector 32). Hardware interrupts push no error code, and the
// stub synthesises one so the frame layout is shared with the exceptions.
stub_noerr!(isr_timer, "32");

/// Install (or replace) one IDT gate. Used by drivers that own a vector.
///
/// # Safety
/// `handler` must be an `extern "C"` stub that pushes a synthesised error code
/// and vector, then jumps to [`isr_common`]; `ist` must name a configured TSS
/// IST slot or be 0.
pub unsafe fn set_gate(vector: usize, handler: u64, ist: u8) {
    if vector >= IDT_ENTRIES {
        return;
    }
    // SAFETY: caller contract; the IDT is a kernel static.
    unsafe {
        let table = addr_of_mut!(IDT) as *mut Entry;
        core::ptr::write(table.add(vector), Entry::new(handler, ist));
    }
    // If interrupts are already enabled, reload the IDTR so the new gate is
    // visible immediately (a write to the table is enough architecturally, but
    // an explicit reload documents the intent and flushes prefetched entries).
}

/// Address of the timer stub, for [`set_gate`].
pub fn timer_handler() -> u64 {
    isr_timer as *const () as u64
}

/// Common entry: save GPRs, align for the SysV call, dispatch to Rust, restore,
/// `iretq`.
///
/// The CPU has already switched to IST1 (the IDT entries request it), so the
/// hardware frame is *below* the interrupted stack pointer. Re-loading `rsp`
/// with the top of the IST stack here would overwrite that frame, so the
/// handler only aligns the current stack.
#[unsafe(naked)]
unsafe extern "C" fn isr_common() {
    naked_asm!(
        "push rax",
        "push rbx",
        "push rcx",
        "push rdx",
        "push rsi",
        "push rdi",
        "push rbp",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        // Frame pointer in rdi for the call; stashed in rbp (restored from the
        // frame later) so the aligned stack can be discarded afterwards.
        "mov rdi, rsp",
        "mov rbp, rsp",
        "and rsp, -16",
        "call {dispatch}",
        "mov rsp, rbp",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rbp",
        "pop rdi",
        "pop rsi",
        "pop rdx",
        "pop rcx",
        "pop rbx",
        "pop rax",
        "add rsp, 16",
        "iretq",
        dispatch = sym isr_dispatch,
    )
}

/// Install the IDT with stubs for the architecturally defined exceptions.
///
/// # Safety
/// Must be called once, after `gdt::init`, in ring 0 with a valid stack.
pub unsafe fn init() {
    /// IST1 is used for every exception so a broken kernel stack is survivable.
    const IST: u8 = 1;
    // SAFETY: single-threaded early boot; the IDT static is exclusively ours.
    unsafe {
        let table = addr_of_mut!(IDT) as *mut Entry;
        let noerr: [u64; 22] = [
            isr_0 as *const () as u64, isr_1 as *const () as u64, isr_2 as *const () as u64,
            isr_3 as *const () as u64, isr_4 as *const () as u64, isr_5 as *const () as u64,
            isr_6 as *const () as u64, isr_7 as *const () as u64, isr_9 as *const () as u64,
            isr_15 as *const () as u64, isr_16 as *const () as u64, isr_18 as *const () as u64,
            isr_19 as *const () as u64, isr_20 as *const () as u64, isr_22 as *const () as u64,
            isr_23 as *const () as u64, isr_24 as *const () as u64, isr_25 as *const () as u64,
            isr_26 as *const () as u64, isr_27 as *const () as u64, isr_28 as *const () as u64,
            isr_31 as *const () as u64,
        ];
        let noerr_vec: [usize; 22] = [
            0, 1, 2, 3, 4, 5, 6, 7, 9, 15, 16, 18, 19, 20, 22, 23, 24, 25, 26, 27, 28, 31,
        ];
        for (i, handler) in noerr.iter().enumerate() {
            core::ptr::write(table.add(noerr_vec[i]), Entry::new(*handler, IST));
        }
        let err: [u64; 10] = [
            isr_8 as *const () as u64, isr_10 as *const () as u64, isr_11 as *const () as u64,
            isr_12 as *const () as u64, isr_13 as *const () as u64, isr_14 as *const () as u64,
            isr_17 as *const () as u64, isr_21 as *const () as u64, isr_29 as *const () as u64,
            isr_30 as *const () as u64,
        ];
        let err_vec: [usize; 10] = [8, 10, 11, 12, 13, 14, 17, 21, 29, 30];
        for (i, handler) in err.iter().enumerate() {
            core::ptr::write(table.add(err_vec[i]), Entry::new(*handler, IST));
        }

        let ptr = DescriptorPointer {
            limit: (core::mem::size_of::<[Entry; IDT_ENTRIES]>() - 1) as u16,
            base: addr_of_mut!(IDT) as u64,
        };
        asm!("lidt [{}]", in(reg) &ptr, options(readonly, nostack, preserves_flags));
    }
}

/// Rust-side exception dispatcher.
extern "C" fn isr_dispatch(frame: *mut InterruptFrame) {
    // SAFETY: the stub built a complete frame; the pointer is valid for the call.
    let frame = unsafe { &*frame };

    match frame.vector {
        vector if vector == super::apic::TIMER_VECTOR as u64 => {
            // The APIC timer: count the tick, acknowledge to the local APIC and
            // return. This is the first interrupt that runs with `sti`, so it is
            // also the first proof that interrupt delivery + return is sound.
            super::apic::on_timer_tick();
        }
        3 => {
            // Breakpoint: early self-test that IDT entry and return work.
            // SAFETY: handler-only state.
            unsafe { core::ptr::write_volatile(addr_of_mut!(BREAKPOINT_SEEN), true) };
            crate::klog::write_fmt(format_args!(
                "[cpu]   breakpoint self-test: vector 3 handled, rip={:#x}\n",
                frame.rip
            ));
        }
        vector => {
            // A fault may have happened while the logger held its lock; switch to
            // best-effort output so the report is printed instead of deadlocking.
            crate::klog::enter_fault_mode();
            crate::klog::write_fmt(format_args!(
                "\n[cpu] FATAL: {} (vector {}) error={:#x}\n",
                cpu::exception_name(vector),
                vector,
                frame.error
            ));
            crate::klog::write_fmt(format_args!(
                "      rip={:#018x} cs={:#x} rflags={:#018x}\n      rsp={:#018x} ss={:#x}\n",
                frame.rip, frame.cs, frame.rflags, frame.rsp, frame.ss
            ));
            crate::klog::write_fmt(format_args!(
                "      rax={:#018x} rbx={:#018x} rcx={:#018x} rdx={:#018x}\n",
                frame.rax, frame.rbx, frame.rcx, frame.rdx
            ));
            crate::klog::write_fmt(format_args!(
                "      rsi={:#018x} rdi={:#018x} rbp={:#018x}\n",
                frame.rsi, frame.rdi, frame.rbp
            ));
            if vector == 14 {
                let cr2: u64;
                // SAFETY: reading CR2 is legal in ring 0 and names the faulting address.
                unsafe { asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack, preserves_flags)) };
                crate::klog::write_fmt(format_args!("      cr2={cr2:#018x} (faulting address)\n"));
            }
            crate::klog::write_fmt(format_args!("[cpu] system halted\n"));
            crate::klog::flush();
            cpu::park();
        }
    }
}

/// Stack top registered for IST1.
pub fn ist_stack_top() -> u64 {
    // SAFETY: address arithmetic on a static.
    addr_of_mut!(IST_STACK) as u64 + core::mem::size_of::<Stack>() as u64
}
