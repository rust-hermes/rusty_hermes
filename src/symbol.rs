use std::ffi::c_void;
use std::mem::ManuallyDrop;

use libhermes_sys::*;

use crate::error::{Error, Result};
use crate::value::Value;
use crate::{JsString, Runtime, handle_result};

/// A JavaScript symbol handle.
pub struct Symbol<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> Symbol<'rt> {
    /// The runtime this symbol belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    /// Create a second handle to the same symbol.
    pub fn duplicate(&self) -> Symbol<'rt> {
        Symbol {
            pv: crate::value::clone_pv(self.rt, HermesValueKind_Symbol, self.pv),
            rt: self.rt,
        }
    }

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
            && unsafe { hermes__Symbol__StrictEquals(self.rt.raw, self.pv, other.pv) }
    }

    /// Get the unique ID for this symbol (Hermes-specific).
    pub fn unique_id(&self) -> u64 {
        unsafe { hermes__Symbol__GetUniqueID(self.rt.raw, self.pv) }
    }
}

impl Drop for Symbol<'_> {
    fn drop(&mut self) {
        unsafe { hermes__Symbol__Release(self.pv) }
    }
}

impl<'rt> From<Symbol<'rt>> for Value<'rt> {
    fn from(s: Symbol<'rt>) -> Value<'rt> {
        let s = ManuallyDrop::new(s);
        Value {
            raw: HermesValue {
                kind: HermesValueKind_Symbol,
                data: HermesValueData { pointer: s.pv },
            },
            rt: s.rt,
        }
    }
}

impl<'rt> TryFrom<Value<'rt>> for Symbol<'rt> {
    type Error = Error;
    fn try_from(val: Value<'rt>) -> Result<Self> {
        val.into_symbol()
    }
}

impl std::fmt::Debug for Symbol<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Symbol({:?})", self.pv)
    }
}
