use std::ffi::c_void;

use libhermes_sys::*;

use crate::error::Result;
use crate::value::impl_handle;
use crate::{JsString, Runtime, handle_result};

/// A JavaScript symbol handle.
pub struct Symbol<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> Symbol<'rt> {
    /// Get the string description of this symbol (`Symbol(desc)`).
    pub fn to_js_string(&self) -> Result<JsString<'rt>> {
        let pv = unsafe { hermes__Symbol__ToString(self.rt.raw, self.pv) };
        Ok(JsString {
            pv: handle_result(self.rt, pv, "Symbol::to_js_string")?,
            rt: self.rt,
        })
    }

    /// JS `===`. Symbols from different runtimes are never equal.
    pub fn strict_equals(&self, other: &Symbol<'rt>) -> bool {
        std::ptr::eq(self.rt.raw, other.rt.raw)
            && crate::error::clear_pending(self.rt.raw, unsafe {
                hermes__Symbol__StrictEquals(self.rt.raw, self.pv, other.pv)
            })
    }

    /// Get the unique ID for this symbol (Hermes-specific).
    pub fn unique_id(&self) -> u64 {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Symbol__GetUniqueID(self.rt.raw, self.pv)
        })
    }
}

impl_handle!(
    Symbol,
    "symbol",
    HermesValueKind_Symbol,
    hermes__Symbol__Release,
    into_symbol
);

impl std::fmt::Debug for Symbol<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Symbol({:?})", self.pv)
    }
}
