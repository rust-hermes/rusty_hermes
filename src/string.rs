use std::ffi::c_void;
use std::mem::ManuallyDrop;

use libhermes_sys::*;

use crate::error::{Error, Result, check_error};
use crate::value::Value;
use crate::{Runtime, expect_handle};

/// Read a JS string pointer value into a Rust `String` in a single pass.
pub(crate) fn pv_to_rust_string(rt: *mut HermesRt, pv: *const c_void) -> Result<String> {
    let mut len = 0usize;
    let ptr = unsafe { hermes__String__ToUtf8Alloc(rt, pv, &mut len) };
    if ptr.is_null() {
        check_error(rt)?;
        return Err(Error::RuntimeError("string conversion failed".into()));
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }.to_vec();
    unsafe { hermes__Free(ptr.cast()) };
    String::from_utf8(bytes).map_err(|e| Error::RuntimeError(e.to_string()))
}

/// Read a JS string pointer value into a Rust `String`, using lossy
/// conversion for invalid UTF-8 and swallowing engine errors.
pub(crate) fn pv_to_rust_string_lossy(rt: *mut HermesRt, pv: *const c_void) -> String {
    let mut len = 0usize;
    let ptr = unsafe { hermes__String__ToUtf8Alloc(rt, pv, &mut len) };
    if ptr.is_null() {
        unsafe { crate::error::discard_pending_error(rt) };
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    let s = String::from_utf8_lossy(bytes).into_owned();
    unsafe { hermes__Free(ptr.cast()) };
    s
}

/// A JavaScript string handle.
pub struct JsString<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> JsString<'rt> {
    /// Create a JS string from a Rust `&str`.
    pub fn new(rt: &'rt Runtime, s: &str) -> Self {
        let pv = unsafe { hermes__String__CreateFromUtf8(rt.raw, s.as_ptr(), s.len()) };
        JsString {
            pv: expect_handle(rt, pv, "JsString::new"),
            rt,
        }
    }

    /// Create a JS string from an ASCII `&str`.
    ///
    /// Slightly more efficient than [`new`](Self::new). Fails if the input is
    /// not pure ASCII.
    pub fn from_ascii(rt: &'rt Runtime, s: &str) -> Result<Self> {
        if !s.is_ascii() {
            return Err(Error::TypeError {
                expected: "ASCII string",
                got: "non-ASCII string",
            });
        }
        let pv = unsafe { hermes__String__CreateFromAscii(rt.raw, s.as_ptr().cast(), s.len()) };
        Ok(JsString {
            pv: crate::handle_result(rt, pv, "JsString::from_ascii")?,
            rt,
        })
    }

    /// The runtime this string belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    /// Create a second handle to the same string.
    pub fn duplicate(&self) -> JsString<'rt> {
        JsString {
            pv: crate::value::clone_pv(self.rt, HermesValueKind_String, self.pv),
            rt: self.rt,
        }
    }

    /// Extract the contents as a Rust `String`.
    pub fn to_rust_string(&self) -> Result<String> {
        pv_to_rust_string(self.rt.raw, self.pv)
    }

    /// Length in UTF-16 code units, the same as JS `str.length`. This is not
    /// the UTF-8 byte length.
    pub fn length(&self) -> Result<usize> {
        let mut len = 0;
        if !unsafe { hermes__String__Length(self.rt.raw, self.pv, &mut len) } {
            check_error(self.rt.raw)?;
        }
        Ok(len)
    }

    /// JS `===`. Strings from different runtimes are never equal.
    pub fn strict_equals(&self, other: &JsString<'rt>) -> bool {
        std::ptr::eq(self.rt.raw, other.rt.raw)
            && unsafe { hermes__String__StrictEquals(self.rt.raw, self.pv, other.pv) }
    }

    /// Get the unique ID for this string (Hermes-specific).
    pub fn unique_id(&self) -> u64 {
        unsafe { hermes__String__GetUniqueID(self.rt.raw, self.pv) }
    }
}

impl Drop for JsString<'_> {
    fn drop(&mut self) {
        unsafe { hermes__String__Release(self.pv) }
    }
}

// -- Into<Value> / TryFrom<Value> ---------------------------------------------

impl<'rt> From<JsString<'rt>> for Value<'rt> {
    fn from(s: JsString<'rt>) -> Value<'rt> {
        let s = ManuallyDrop::new(s);
        Value {
            raw: HermesValue {
                kind: HermesValueKind_String,
                data: HermesValueData { pointer: s.pv },
            },
            rt: s.rt,
        }
    }
}

impl<'rt> TryFrom<Value<'rt>> for JsString<'rt> {
    type Error = Error;
    fn try_from(val: Value<'rt>) -> Result<Self> {
        val.into_string()
    }
}

impl std::fmt::Debug for JsString<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.to_rust_string() {
            Ok(s) => write!(f, "JsString({s:?})"),
            Err(_) => write!(f, "JsString(<error>)"),
        }
    }
}
