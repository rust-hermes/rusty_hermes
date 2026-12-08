use std::ffi::c_void;
use std::mem::ManuallyDrop;

use libhermes_sys::*;

use crate::error::{Error, Result, check_error};
use crate::value::Value;
use crate::{IntoJs, Runtime, handle_result, same_runtime};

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

    /// The runtime this array belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    /// Create a second handle to the same array.
    pub fn duplicate(&self) -> Array<'rt> {
        Array {
            pv: crate::value::clone_pv(self.rt, HermesValueKind_Object, self.pv),
            rt: self.rt,
        }
    }

    /// Number of elements (JS `arr.length`).
    pub fn len(&self) -> Result<usize> {
        let mut out = 0;
        if !unsafe { hermes__Array__Size(self.rt.raw, self.pv, &mut out) } {
            check_error(self.rt.raw)?;
        }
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
        let v = val.into_js(self.rt)?;
        same_runtime(self.rt, v.rt)?;
        let ok = unsafe { hermes__Array__SetValueAtIndex(self.rt.raw, self.pv, index, &v.raw) };
        if !ok {
            check_error(self.rt.raw)?;
        }
        Ok(())
    }

    /// Append values to the end of the array, like JS `arr.push(...)`.
    /// Returns the new length.
    pub fn push(&self, vals: &[Value<'rt>]) -> Result<usize> {
        let raw: Vec<HermesValue> = vals
            .iter()
            .map(|v| same_runtime(self.rt, v.rt).map(|_| v.raw))
            .collect::<Result<_>>()?;
        let mut len = 0;
        if !unsafe { hermes__Array__Push(self.rt.raw, self.pv, raw.as_ptr(), raw.len(), &mut len) }
        {
            check_error(self.rt.raw)?;
        }
        Ok(len)
    }

    /// Collect the elements into a `Vec`.
    pub fn to_vec(&self) -> Result<Vec<Value<'rt>>> {
        let len = self.len()?;
        (0..len).map(|i| self.get(i)).collect()
    }
}

impl Drop for Array<'_> {
    fn drop(&mut self) {
        unsafe { hermes__Array__Release(self.pv) }
    }
}

// -- Into<Value> / TryFrom<Value> ---------------------------------------------

impl<'rt> From<Array<'rt>> for Value<'rt> {
    fn from(arr: Array<'rt>) -> Value<'rt> {
        let arr = ManuallyDrop::new(arr);
        Value {
            raw: HermesValue {
                kind: HermesValueKind_Object,
                data: HermesValueData { pointer: arr.pv },
            },
            rt: arr.rt,
        }
    }
}

impl<'rt> TryFrom<Value<'rt>> for Array<'rt> {
    type Error = Error;
    fn try_from(val: Value<'rt>) -> Result<Self> {
        val.into_array()
    }
}

impl std::fmt::Debug for Array<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.len() {
            Ok(len) => write!(f, "Array(len={len})"),
            Err(_) => write!(f, "Array(<error>)"),
        }
    }
}
