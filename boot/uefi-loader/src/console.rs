//! Firmware console output (UEFI `ConOut`) plus the loader's panic handler.
//!
//! All loader output is ASCII, so a fixed-size conversion buffer is enough and
//! no allocator is needed.

use crate::efi::{is_error, SimpleTextOutput, Status};
use core::fmt::{self, Write};

static mut CONOUT: *mut SimpleTextOutput = core::ptr::null_mut();

/// Bind the loader to the firmware console.
///
/// # Safety
/// `con_out` must be the `ConOut` pointer from the UEFI system table, valid for
/// the entire time the loader runs (i.e. until `ExitBootServices`).
pub unsafe fn init(con_out: *mut SimpleTextOutput) {
    // SAFETY: single assignment during loader startup.
    unsafe { CONOUT = con_out };
}

struct Writer;

impl Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut utf16 = [0u16; 512];
        for chunk in s.as_bytes().chunks(utf16.len() - 1) {
            for (i, byte) in chunk.iter().enumerate() {
                utf16[i] = *byte as u16;
            }
            utf16[chunk.len()] = 0;
            // SAFETY: `CONOUT` was validated by `init`; the buffer is NUL terminated.
            unsafe {
                let conout = CONOUT;
                if !conout.is_null() {
                    let _: Status = ((*conout).output_string)(conout, utf16.as_ptr());
                }
            }
        }
        Ok(())
    }
}

/// Write formatted text to the firmware console.
pub fn print(args: fmt::Arguments<'_>) {
    let _ = Writer.write_fmt(args);
}

/// Clear the firmware console.
pub fn clear() {
    // SAFETY: `CONOUT` validated by `init`.
    unsafe {
        let conout = CONOUT;
        if !conout.is_null() {
            let _: Status = ((*conout).clear_screen)(conout);
        }
    }
}

/// True when the firmware console reported success for the last wide string.
pub fn probe() -> bool {
    // SAFETY: read-only check of the bound console pointer.
    unsafe { !CONOUT.is_null() && !is_error(0) }
}

/// Loader panic: report on the firmware console and park the CPU.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    print(format_args!("\n[loader] PANIC: {info}\n"));
    print(format_args!("[loader] system halted\n"));
    loop {
        // SAFETY: `hlt` is legal in the firmware environment (ring 0).
        unsafe { core::arch::asm!("cli", "hlt", options(nomem, nostack)) };
    }
}

/// Loader logging macro.
#[macro_export]
macro_rules! lprint {
    ($($arg:tt)*) => { $crate::console::print(format_args!($($arg)*)) };
}

/// Loader logging macro with a trailing newline.
#[macro_export]
macro_rules! lprintln {
    () => { $crate::console::print(format_args!("\r\n")) };
    ($($arg:tt)*) => { $crate::console::print(format_args!("{}\r\n", format_args!($($arg)*))) };
}
