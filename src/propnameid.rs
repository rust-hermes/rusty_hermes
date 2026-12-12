use std::ffi::c_void;

use libhermes_sys::*;

use crate::error::Result;
use crate::string::{LossyDecoder, StringData, ensure_ascii, read_utf8, read_utf16, visit_data};
use crate::{JsString, Runtime, Symbol, handle_result};

/// A JavaScript property name identifier.
///
/// Can be created from a UTF-8 string, ASCII string, [`JsString`], or [`Symbol`].
pub struct PropNameId<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> PropNameId<'rt> {
    /// Create a property name from a UTF-8 string.
    ///
    /// Fails with a `RangeError` if the name is longer than the engine
    /// allows (about 2^28 code units).
    pub fn from_utf8(rt: &'rt Runtime, s: &str) -> Result<Self> {
        let pv = unsafe { hermes__PropNameID__ForUtf8(rt.raw, s.as_ptr(), s.len()) };
        Ok(PropNameId {
            pv: handle_result(rt, pv, "PropNameId::from_utf8")?,
            rt,
        })
    }

    /// Create a property name from an ASCII string. Fails if the input is not
    /// pure ASCII.
    pub fn from_ascii(rt: &'rt Runtime, s: &str) -> Result<Self> {
        ensure_ascii(s)?;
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

    /// Create a second handle to the same property name.
    ///
    /// The copy is independent of `self`: either can be dropped or consumed
    /// with [`into_raw`](Self::into_raw) without affecting the other. This
    /// avoids rebuilding a name from its string when the same name has to be
    /// handed to several consumers that take it by value.
    ///
    /// Fails only if the engine cannot allocate the handle.
    pub fn duplicate(&self) -> Result<PropNameId<'rt>> {
        let pv = unsafe { hermes__PropNameID__Clone(self.rt.raw, self.pv) };
        Ok(PropNameId {
            pv: handle_result(self.rt, pv, "PropNameId::duplicate")?,
            rt: self.rt,
        })
    }

    /// Get the UTF-8 string representation.
    pub fn to_rust_string(&self) -> Result<String> {
        read_utf8(self.rt.raw, "property name conversion", |len| unsafe {
            hermes__PropNameID__ToUtf8Alloc(self.rt.raw, self.pv, len)
        })
    }

    /// Create a property name from UTF-16 code units. Unpaired surrogates are
    /// kept as they are.
    ///
    /// Fails with a `RangeError` if the name is longer than the engine
    /// allows (about 2^28 code units).
    pub fn from_utf16(rt: &'rt Runtime, units: &[u16]) -> Result<Self> {
        let pv = unsafe { hermes__PropNameID__ForUtf16(rt.raw, units.as_ptr(), units.len()) };
        Ok(PropNameId {
            pv: handle_result(rt, pv, "PropNameId::from_utf16")?,
            rt,
        })
    }

    /// Get the name as a Rust `String`, replacing each unpaired surrogate
    /// with U+FFFD, like [`String::from_utf16_lossy`].
    pub fn to_rust_string_lossy(&self) -> Result<String> {
        let mut decoder = LossyDecoder::default();
        // SAFETY: the closure only appends to a Rust string.
        unsafe { self.with_data(|chunk| decoder.push(chunk)) }?;
        Ok(decoder.finish())
    }

    /// Copy the name out as UTF-16 code units, exactly as JS sees them.
    /// Unpaired surrogates are kept.
    pub fn to_utf16(&self) -> Result<Vec<u16>> {
        read_utf16(self.rt.raw, "property name conversion", |len| unsafe {
            hermes__PropNameID__ToUtf16Alloc(self.rt.raw, self.pv, len)
        })
    }

    /// Visit the name's characters in place, without copying or transcoding
    /// them. Works like [`JsString::with_data`], including what happens when
    /// `f` panics.
    ///
    /// # Safety
    /// `f` must not use the runtime in any way while it runs, see
    /// [`JsString::with_data`].
    pub unsafe fn with_data<F>(&self, f: F) -> Result<()>
    where
        F: FnMut(StringData<'_>),
    {
        unsafe {
            visit_data(self.rt.raw, "property name data access", f, |cb, ctx| {
                hermes__PropNameID__GetData(self.rt.raw, self.pv, cb, ctx)
            })
        }
    }

    /// Check if two property names are equal.
    pub fn equals(&self, other: &PropNameId<'rt>) -> bool {
        std::ptr::eq(self.rt.raw, other.rt.raw)
            && crate::error::clear_pending(self.rt.raw, unsafe {
                hermes__PropNameID__Equals(self.rt.raw, self.pv, other.pv)
            })
    }

    /// Get the unique ID for this property name (Hermes-specific).
    pub fn unique_id(&self) -> u64 {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__PropNameID__GetUniqueID(self.rt.raw, self.pv)
        })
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
