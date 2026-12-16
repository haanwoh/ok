//! CPU feature detection and control-register policy.

use core::arch::asm;

/// Result of a `CPUID` leaf.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cpuid {
    pub eax: u32,
    pub ebx: u32,
    pub ecx: u32,
    pub edx: u32,
}

impl Cpuid {
    /// Execute `CPUID` with the given leaf/subleaf.
    ///
    /// # Safety
    /// `CPUID` is available on every x86-64 CPU, but some leaves fault when
    /// given unsupported subleaves; callers must check feature bits first.
    pub unsafe fn get(leaf: u32, subleaf: u32) -> Self {
        // CPUID clobbers RBX, which is callee-saved on x86-64. The classic
        // hand-written workaround (save RBX into a spare register, `xchg` it
        // back) is only correct if the compiler does not allocate *that* spare
        // register to be RBX itself — LLVM is free to do so, and it silently
        // destroyed RBX in exactly that case (a real, layout-dependent
        // corruption bug found by a hardware watchpoint session).
        //
        // The compiler intrinsics implement the dance correctly and are the
        // supported way to reach CPUID from Rust.
        // The intrinsics are safe on this target: CPUID does not access memory
        // and every leaf we query is available on x86-64.
        let r = if subleaf == 0 {
            core::arch::x86_64::__cpuid(leaf)
        } else {
            core::arch::x86_64::__cpuid_count(leaf, subleaf)
        };
        Self { eax: r.eax, ebx: r.ebx, ecx: r.ecx, edx: r.edx }
    }

    /// Interpret the 12-byte vendor string (EBX, EDX, ECX order).
    pub fn vendor(&self) -> [u8; 12] {
        let mut out = [0u8; 12];
        out[0..4].copy_from_slice(&self.ebx.to_le_bytes());
        out[4..8].copy_from_slice(&self.edx.to_le_bytes());
        out[8..12].copy_from_slice(&self.ecx.to_le_bytes());
        out
    }
}

/// Read the time-stamp counter.
#[inline]
pub fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: RDTSC is unprivileged whenever CR4.TSD is clear (it is in UEFI/our setup).
    unsafe {
        asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags));
    }
    ((hi as u64) << 32) | lo as u64
}

/// Read CR4.
#[inline]
pub fn read_cr4() -> u64 {
    let value: u64;
    // SAFETY: reading CR4 is legal in ring 0.
    unsafe { asm!("mov {}, cr4", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Write CR4.
///
/// # Safety
/// Caller must set only bits whose prerequisites are satisfied.
pub unsafe fn write_cr4(value: u64) {
    // SAFETY: privileged instruction, ring 0 only; caller validates the value.
    unsafe { asm!("mov cr4, {}", in(reg) value, options(nomem, nostack, preserves_flags)) };
}

/// Read CR0.
#[inline]
pub fn read_cr0() -> u64 {
    let value: u64;
    // SAFETY: reading CR0 is legal in ring 0.
    unsafe { asm!("mov {}, cr0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Write CR0.
///
/// # Safety
/// Caller must keep paging/protected-mode bits consistent.
pub unsafe fn write_cr0(value: u64) {
    // SAFETY: privileged instruction, ring 0 only; caller validates the value.
    unsafe { asm!("mov cr0, {}", in(reg) value, options(nomem, nostack, preserves_flags)) };
}

/// Enable SSE state saving and sane FPU exception semantics.
///
/// The loader leaves the FPU in an unknown state; before any Rust code can use
/// SSE (the x86-64 ABI allows it), the kernel must advertise OS support via
/// CR4.OSFXSR/OSXMMEXCPT and clear CR0.EM / set CR0.MP|NE.
pub fn init_fpu() {
    // SAFETY: ring 0; these bits are architecturally required before OS code
    // executes SSE instructions and are valid on every x86-64 CPU.
    unsafe {
        let mut cr0 = read_cr0();
        cr0 &= !(1 << 2); // clear EM: no x87 emulation
        cr0 |= 1 << 1; // set MP
        cr0 |= 1 << 5; // set NE: native FPU errors
        write_cr0(cr0);

        let mut cr4 = read_cr4();
        cr4 |= 1 << 9; // OSFXSR: enable FXSAVE/FXRSTOR + SSE
        cr4 |= 1 << 10; // OSXMMEXCPT: unmasked SIMD exceptions
        write_cr4(cr4);
    }
}

/// Enable interrupts.
#[inline]
pub fn enable_interrupts() {
    // SAFETY: caller is responsible for IDT validity.
    unsafe { asm!("sti", options(nomem, nostack)) };
}

/// Disable interrupts.
#[inline]
pub fn disable_interrupts() {
    // SAFETY: `cli` is always safe to execute in ring 0.
    unsafe { asm!("cli", options(nomem, nostack)) };
}

/// Halt the CPU until the next interrupt.
#[inline]
pub fn halt() {
    // SAFETY: `hlt` is a privileged no-op-with-wakeup for ring 0 code.
    unsafe { asm!("hlt", options(nomem, nostack)) };
}

/// Stop this CPU forever, keeping it in a low-power state.
pub fn park() -> ! {
    loop {
        halt();
    }
}

/// Human-readable name for the x86-64 exception vectors the kernel handles.
pub fn exception_name(vector: u64) -> &'static str {
    match vector {
        0 => "divide error",
        1 => "debug",
        2 => "non-maskable interrupt",
        3 => "breakpoint",
        4 => "overflow",
        5 => "bound range exceeded",
        6 => "invalid opcode",
        7 => "device not available",
        8 => "double fault",
        10 => "invalid TSS",
        11 => "segment not present",
        12 => "stack-segment fault",
        13 => "general protection fault",
        14 => "page fault",
        16 => "x87 floating-point exception",
        17 => "alignment check",
        18 => "machine check",
        19 => "SIMD floating-point exception",
        20 => "virtualisation exception",
        21 => "control protection exception",
        28 => "hypervisor injection exception",
        29 => "VMM communication exception",
        30 => "security exception",
        _ => "reserved/unknown exception",
    }
}
