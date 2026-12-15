//! UEFI Simple File System access: open the volume the loader booted from and
//! read the kernel image into a caller-provided buffer.

use crate::efi::*;
use core::ffi::c_void;

/// Wrapper around the firmware file system volume that holds the kernel.
pub struct Volume {
    root: *mut FileProtocol,
}

impl Volume {
    /// Open the root directory of the volume exposed by `handle`.
    ///
    /// # Safety
    /// `handle` must support the Simple File System protocol and `bs` must be
    /// the live boot services table.
    pub unsafe fn open(bs: *mut BootServices, handle: Handle) -> Option<Self> {
        let mut iface: *mut c_void = core::ptr::null_mut();
        // SAFETY: protocol lookup on a handle supplied by the firmware.
        let status = unsafe {
            ((*bs).handle_protocol)(handle, &SIMPLE_FILE_SYSTEM_GUID, &mut iface)
        };
        if is_error(status) || iface.is_null() {
            return None;
        }
        let sfs = iface as *mut SimpleFileSystem;
        let mut root: *mut FileProtocol = core::ptr::null_mut();
        // SAFETY: `sfs` is a valid SimpleFileSystem instance.
        let status = unsafe { ((*sfs).open_volume)(sfs, &mut root) };
        if is_error(status) || root.is_null() {
            return None;
        }
        Some(Self { root })
    }

    /// Read an entire file into `buffer`, returning the number of bytes read.
    ///
    /// # Safety
    /// `path` must be a NUL-terminated UCS-2 path relative to the volume root.
    pub unsafe fn read_file(&mut self, path: &[u16], buffer: &mut [u8]) -> Option<usize> {
        let mut file: *mut FileProtocol = core::ptr::null_mut();
        // SAFETY: `self.root` is a live EFI_FILE_PROTOCOL; `path` is NUL terminated by contract.
        let status = unsafe { ((*self.root).open)(self.root, &mut file, path.as_ptr(), FILE_MODE_READ, 0) };
        if is_error(status) || file.is_null() {
            return None;
        }
        let mut total = 0usize;
        loop {
            if total >= buffer.len() {
                // File too large for the static staging buffer: refuse rather
                // than silently truncating a kernel image.
                // SAFETY: closing the file handle we opened.
                unsafe { ((*file).close)(file) };
                return None;
            }
            let mut chunk = buffer.len() - total;
            // SAFETY: destination is within `buffer`; `chunk` is the exact free space.
            let status = unsafe { ((*file).read)(file, &mut chunk, buffer.as_mut_ptr().add(total)) };
            if is_error(status) {
                // SAFETY: closing the file handle we opened.
                unsafe { ((*file).close)(file) };
                return None;
            }
            if chunk == 0 {
                break;
            }
            total += chunk;
        }
        // SAFETY: closing the file handle we opened.
        unsafe { ((*file).close)(file) };
        Some(total)
    }
}

/// Encode an ASCII path as a NUL-terminated UCS-2 buffer.
pub fn path_u16<'a>(text: &str, out: &'a mut [u16; 128]) -> &'a [u16] {
    let bytes = text.as_bytes();
    let len = bytes.len().min(out.len() - 1);
    for i in 0..len {
        out[i] = bytes[i] as u16;
    }
    out[len] = 0;
    &out[..len + 1]
}
