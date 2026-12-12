use std::ffi::c_void;

use libhermes_sys::*;

use crate::convert::into_js_checked;
use crate::error::{Result, check_error};
use crate::value::{Value, impl_handle, raw_args};
use crate::{IntoJs, Runtime, handle_result};

/// A JavaScript array handle.
pub struct Array<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> Array<'rt> {
    /// Create a new JS array with the given length (elements are `undefined`).
    /// Fails with a `RangeError` for lengths the engine cannot represent.
    pub fn new(rt: &'rt Runtime, len: usize) -> Result<Self> {
        let pv = unsafe { hermes__Array__New(rt.raw, len) };
        Ok(Array {
            pv: handle_result(rt, pv, "Array::new")?,
            rt,
        })
    }

    /// Number of elements (JS `arr.length`).
    pub fn len(&self) -> Result<usize> {
        let mut out = 0;
        crate::error::check_ok(
            self.rt.raw,
            unsafe { hermes__Array__Size(self.rt.raw, self.pv, &mut out) },
            "len",
        )?;
        Ok(out)
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.len()? == 0)
    }

    /// Get the value at `index`.
    pub fn get(&self, index: usize) -> Result<Value<'rt>> {
        let raw = unsafe { hermes__Array__GetValueAtIndex(self.rt.raw, self.pv, index) };
        check_error(self.rt.raw)?;
        Ok(unsafe { Value::from_raw(self.rt, raw) })
    }

    /// Set the value at `index`. Accepts anything convertible with [`IntoJs`].
    pub fn set(&self, index: usize, val: impl IntoJs<'rt>) -> Result<()> {
        let v = into_js_checked(self.rt, val)?;
        let ok = unsafe { hermes__Array__SetValueAtIndex(self.rt.raw, self.pv, index, &v.raw) };
        crate::error::check_ok(self.rt.raw, ok, "set")?;
        Ok(())
    }

    /// Append values to the end of the array, like JS `arr.push(...)`.
    /// Returns the new length.
    pub fn push(&self, vals: &[Value<'rt>]) -> Result<usize> {
        let raw = raw_args(self.rt, vals)?;
        let mut len = 0;
        crate::error::check_ok(
            self.rt.raw,
            unsafe { hermes__Array__Push(self.rt.raw, self.pv, raw.as_ptr(), raw.len(), &mut len) },
            "push",
        )?;
        Ok(len)
    }

    /// Collect the elements into a `Vec`.
    pub fn to_vec(&self) -> Result<Vec<Value<'rt>>> {
        let len = self.len()?;
        (0..len).map(|i| self.get(i)).collect()
    }
}

impl_handle!(
    Array,
    "array",
    HermesValueKind_Object,
    hermes__Array__Release,
    into_array,
    strict_equals = hermes__Object__StrictEquals,
    unique_id = hermes__Object__GetUniqueID,
    debug = |this, f| {
        match this.len() {
            Ok(len) => write!(f, "Array(len={len})"),
            Err(_) => write!(f, "Array(<error>)"),
        }
    }
);
