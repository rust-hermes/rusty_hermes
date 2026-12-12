//! Hermes bytecode inspection.

use libhermes_sys::*;

use crate::Runtime;

impl Runtime {
    /// Check if bytecode is valid Hermes bytecode.
    pub fn is_hermes_bytecode(data: &[u8]) -> bool {
        unsafe { hermes__IsHermesBytecode(data.as_ptr(), data.len()) }
    }

    /// Get the Hermes bytecode version.
    pub fn bytecode_version() -> u32 {
        unsafe { hermes__GetBytecodeVersion() }
    }

    /// Perform a sanity check on Hermes bytecode.
    pub fn bytecode_sanity_check(data: &[u8]) -> bool {
        unsafe { hermes__HermesBytecodeSanityCheck(data.as_ptr(), data.len()) }
    }

    /// Perform a sanity check on Hermes bytecode, reporting why it failed.
    ///
    /// Like [`bytecode_sanity_check`](Self::bytecode_sanity_check), but the
    /// error carries the engine's explanation, such as a wrong bytecode
    /// version or a truncated buffer. Hermes only accepts a buffer aligned
    /// to 4 bytes and reports any other as misaligned.
    pub fn bytecode_sanity_check_detailed(data: &[u8]) -> std::result::Result<(), String> {
        let mut msg: *mut std::os::raw::c_char = std::ptr::null_mut();
        if unsafe { hermes__HermesBytecodeSanityCheckMsg(data.as_ptr(), data.len(), &mut msg) } {
            return Ok(());
        }
        let mut text = String::new();
        if !msg.is_null() {
            // SAFETY: a non-null `msg` is a NUL-terminated string allocated
            // by the binding, which this call owns and frees exactly once.
            unsafe {
                text = std::ffi::CStr::from_ptr(msg).to_string_lossy().into_owned();
                hermes__Free(msg.cast());
            }
        }
        if text.is_empty() {
            text = "bytecode failed the sanity check".into();
        }
        Err(text)
    }

    /// Prefetch Hermes bytecode into the page cache. Does nothing if `data`
    /// is not Hermes bytecode.
    pub fn prefetch_bytecode(data: &[u8]) {
        if !Self::is_hermes_bytecode(data) {
            return;
        }
        unsafe { hermes__PrefetchHermesBytecode(data.as_ptr(), data.len()) }
    }

    /// Get the bytecode epilogue from a Hermes bytecode blob.
    /// Returns `None` if `data` is not Hermes bytecode or has no epilogue.
    pub fn get_bytecode_epilogue(data: &[u8]) -> Option<&[u8]> {
        // The engine reads the file header without validating it.
        if !Self::is_hermes_bytecode(data) {
            return None;
        }
        let mut epilogue_len: usize = 0;
        let ptr =
            unsafe { hermes__GetBytecodeEpilogue(data.as_ptr(), data.len(), &mut epilogue_len) };
        if ptr.is_null() || epilogue_len == 0 {
            return None;
        }
        // Only trust an epilogue that lies inside `data`.
        let start = data.as_ptr() as usize;
        let begin = ptr as usize;
        let end = begin.checked_add(epilogue_len)?;
        if begin < start || end > start + data.len() {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts(ptr, epilogue_len) })
    }
}
