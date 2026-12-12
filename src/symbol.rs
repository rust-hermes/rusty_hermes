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
}

impl_handle!(
    Symbol,
    "symbol",
    HermesValueKind_Symbol,
    hermes__Symbol__Release,
    into_symbol,
    strict_equals = hermes__Symbol__StrictEquals,
    unique_id = hermes__Symbol__GetUniqueID,
    debug = pointer
);
