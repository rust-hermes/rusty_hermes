use std::ffi::c_void;

use libhermes_sys::*;

use crate::error::{Error, Result, check_error};
use crate::{JsString, Runtime, Symbol, expect_handle, handle_result};

/// A JavaScript property name identifier.
///
/// Can be created from a UTF-8 string, ASCII string, [`JsString`], or [`Symbol`].
pub struct PropNameId<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> PropNameId<'rt> {
    /// Create a property name from a UTF-8 string.
    pub fn from_utf8(rt: &'rt Runtime, s: &str) -> Self {
        let pv = unsafe { hermes__PropNameID__ForUtf8(rt.raw, s.as_ptr(), s.len()) };
        PropNameId {
            pv: expect_handle(rt, pv, "PropNameId::from_utf8"),
            rt,
        }
    }

    /// Create a property name from an ASCII string. Fails if the input is not
    /// pure ASCII.
    pub fn from_ascii(rt: &'rt Runtime, s: &str) -> Result<Self> {
        if !s.is_ascii() {
            return Err(Error::TypeError {
                expected: "ASCII string",
                got: "non-ASCII string",
            });
        }
        let pv = unsafe { hermes__PropNameID__ForAscii(rt.raw, s.as_ptr().cast(), s.len()) };
        Ok(PropNameId {
            pv: handle_result(rt, pv, "PropNameId::from_ascii")?,
            rt,
        })
    }

    /// Create a property name from a [`JsString`].
    pub fn from_string(rt: &'rt Runtime, s: &JsString<'rt>) -> Result<Self> {
        crate::same_runtime(rt, s.rt)?;
        let pv = unsafe { hermes__PropNameID__ForString(rt.raw, s.pv) };
        Ok(PropNameId {
            pv: handle_result(rt, pv, "PropNameId::from_string")?,
            rt,
        })
    }

    /// Create a property name from a [`Symbol`].
    pub fn from_symbol(rt: &'rt Runtime, sym: &Symbol<'rt>) -> Result<Self> {
        crate::same_runtime(rt, sym.rt)?;
        let pv = unsafe { hermes__PropNameID__ForSymbol(rt.raw, sym.pv) };
        Ok(PropNameId {
            pv: handle_result(rt, pv, "PropNameId::from_symbol")?,
            rt,
        })
    }

    /// The runtime this name belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    /// Get the UTF-8 string representation.
    pub fn to_rust_string(&self) -> Result<String> {
        let mut len = 0usize;
        let ptr = unsafe { hermes__PropNameID__ToUtf8Alloc(self.rt.raw, self.pv, &mut len) };
        if ptr.is_null() {
            check_error(self.rt.raw)?;
            return Err(Error::RuntimeError(
                "property name conversion failed".into(),
            ));
        }
        let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }.to_vec();
        unsafe { hermes__Free(ptr.cast()) };
        String::from_utf8(bytes).map_err(|e| Error::RuntimeError(e.to_string()))
    }

    /// Check if two property names are equal.
    pub fn equals(&self, other: &PropNameId<'rt>) -> bool {
        std::ptr::eq(self.rt.raw, other.rt.raw)
            && unsafe { hermes__PropNameID__Equals(self.rt.raw, self.pv, other.pv) }
    }

    /// Get the unique ID for this property name (Hermes-specific).
    pub fn unique_id(&self) -> u64 {
        unsafe { hermes__PropNameID__GetUniqueID(self.rt.raw, self.pv) }
    }

    /// Consume the handle and return the raw pointer (ownership transfers to
    /// the caller).
    pub fn into_raw(self) -> *mut c_void {
        let this = std::mem::ManuallyDrop::new(self);
        this.pv
    }
}

impl Drop for PropNameId<'_> {
    fn drop(&mut self) {
        unsafe { hermes__PropNameID__Release(self.pv) }
    }
}

impl std::fmt::Debug for PropNameId<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.to_rust_string() {
            Ok(s) => write!(f, "PropNameId({s:?})"),
            Err(_) => write!(f, "PropNameId(<error>)"),
        }
    }
}
