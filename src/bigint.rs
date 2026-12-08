use std::ffi::c_void;
use std::mem::ManuallyDrop;

use libhermes_sys::*;

use crate::error::{Error, Result};
use crate::value::Value;
use crate::{JsString, Runtime, expect_handle, handle_result};

/// A JavaScript BigInt handle.
pub struct BigInt<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> BigInt<'rt> {
    pub fn from_i64(rt: &'rt Runtime, val: i64) -> Self {
        let pv = unsafe { hermes__BigInt__FromInt64(rt.raw, val) };
        BigInt {
            pv: expect_handle(rt, pv, "BigInt::from_i64"),
            rt,
        }
    }

    pub fn from_u64(rt: &'rt Runtime, val: u64) -> Self {
        let pv = unsafe { hermes__BigInt__FromUint64(rt.raw, val) };
        BigInt {
            pv: expect_handle(rt, pv, "BigInt::from_u64"),
            rt,
        }
    }

    /// The runtime this BigInt belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    /// Create a second handle to the same BigInt.
    pub fn duplicate(&self) -> BigInt<'rt> {
        BigInt {
            pv: crate::value::clone_pv(self.rt, HermesValueKind_BigInt, self.pv),
            rt: self.rt,
        }
    }

    pub fn is_i64(&self) -> bool {
        unsafe { hermes__BigInt__IsInt64(self.rt.raw, self.pv) }
    }

    pub fn is_u64(&self) -> bool {
        unsafe { hermes__BigInt__IsUint64(self.rt.raw, self.pv) }
    }

    /// Truncate to a `u64`. Use [`is_u64`](Self::is_u64) to check lossless-ness.
    pub fn truncate_to_u64(&self) -> u64 {
        unsafe { hermes__BigInt__Truncate(self.rt.raw, self.pv) }
    }

    /// Get the `i64` value. Use [`is_i64`](Self::is_i64) to check lossless-ness.
    pub fn truncate_to_i64(&self) -> i64 {
        unsafe { hermes__BigInt__GetInt64(self.rt.raw, self.pv) }
    }

    /// Convert to a JS string with the given radix (2-36).
    pub fn to_js_string(&self, radix: u32) -> Result<JsString<'rt>> {
        if !(2..=36).contains(&radix) {
            return Err(Error::js_named(
                "RangeError",
                format!("radix must be between 2 and 36, got {radix}"),
            ));
        }
        let pv = unsafe { hermes__BigInt__ToString(self.rt.raw, self.pv, radix as i32) };
        Ok(JsString {
            pv: handle_result(self.rt, pv, "BigInt::to_js_string")?,
            rt: self.rt,
        })
    }

    /// Check strict equality with another BigInt. BigInts from different
    /// runtimes are never equal.
    pub fn strict_equals(&self, other: &BigInt<'rt>) -> bool {
        std::ptr::eq(self.rt.raw, other.rt.raw)
            && unsafe { hermes__BigInt__StrictEquals(self.rt.raw, self.pv, other.pv) }
    }

    /// Get the unique ID for this BigInt (Hermes-specific).
    pub fn unique_id(&self) -> u64 {
        unsafe { hermes__BigInt__GetUniqueID(self.rt.raw, self.pv) }
    }
}

impl Drop for BigInt<'_> {
    fn drop(&mut self) {
        unsafe { hermes__BigInt__Release(self.pv) }
    }
}

impl<'rt> From<BigInt<'rt>> for Value<'rt> {
    fn from(bi: BigInt<'rt>) -> Value<'rt> {
        let bi = ManuallyDrop::new(bi);
        Value {
            raw: HermesValue {
                kind: HermesValueKind_BigInt,
                data: HermesValueData { pointer: bi.pv },
            },
            rt: bi.rt,
        }
    }
}

impl<'rt> TryFrom<Value<'rt>> for BigInt<'rt> {
    type Error = Error;
    fn try_from(val: Value<'rt>) -> Result<Self> {
        val.into_bigint()
    }
}

impl std::fmt::Debug for BigInt<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BigInt({:?})", self.pv)
    }
}
