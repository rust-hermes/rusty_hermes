use std::ffi::c_void;

use libhermes_sys::*;

use crate::error::{Error, Result};
use crate::value::impl_handle;
use crate::{JsString, Runtime, handle_result};

/// A JavaScript BigInt handle.
pub struct BigInt<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> BigInt<'rt> {
    /// Create a BigInt from an `i64`.
    ///
    /// Fails only if the engine cannot allocate the value.
    pub fn from_i64(rt: &'rt Runtime, val: i64) -> Result<Self> {
        let pv = unsafe { hermes__BigInt__FromInt64(rt.raw, val) };
        Ok(BigInt {
            pv: handle_result(rt, pv, "BigInt::from_i64")?,
            rt,
        })
    }

    /// Create a BigInt from a `u64`.
    ///
    /// Fails only if the engine cannot allocate the value.
    pub fn from_u64(rt: &'rt Runtime, val: u64) -> Result<Self> {
        let pv = unsafe { hermes__BigInt__FromUint64(rt.raw, val) };
        Ok(BigInt {
            pv: handle_result(rt, pv, "BigInt::from_u64")?,
            rt,
        })
    }

    pub fn is_i64(&self) -> bool {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__BigInt__IsInt64(self.rt.raw, self.pv)
        })
    }

    pub fn is_u64(&self) -> bool {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__BigInt__IsUint64(self.rt.raw, self.pv)
        })
    }

    /// Truncate to a `u64`. Use [`is_u64`](Self::is_u64) to check lossless-ness.
    pub fn truncate_to_u64(&self) -> u64 {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__BigInt__Truncate(self.rt.raw, self.pv)
        })
    }

    /// Get the `i64` value. Use [`is_i64`](Self::is_i64) to check lossless-ness.
    pub fn truncate_to_i64(&self) -> i64 {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__BigInt__GetInt64(self.rt.raw, self.pv)
        })
    }

    /// Get the value as a `u64`, failing with a `RangeError` if it does not
    /// fit (negative, or above `u64::MAX`).
    pub fn as_u64(&self) -> Result<u64> {
        if !self.is_u64() {
            return Err(Error::js_named(
                "RangeError",
                "Lossy truncation in BigInt::as_u64",
            ));
        }
        Ok(self.truncate_to_u64())
    }

    /// Get the value as an `i64`, failing with a `RangeError` if it does not
    /// fit (below `i64::MIN` or above `i64::MAX`).
    pub fn as_i64(&self) -> Result<i64> {
        if !self.is_i64() {
            return Err(Error::js_named(
                "RangeError",
                "Lossy truncation in BigInt::as_i64",
            ));
        }
        Ok(self.truncate_to_i64())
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
}

impl_handle!(
    BigInt,
    "BigInt",
    HermesValueKind_BigInt,
    hermes__BigInt__Release,
    into_bigint,
    strict_equals = hermes__BigInt__StrictEquals,
    unique_id = hermes__BigInt__GetUniqueID,
    debug = pointer
);
