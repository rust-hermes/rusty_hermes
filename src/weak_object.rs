use std::ffi::c_void;

use libhermes_sys::*;

use crate::error::{Result, check_error};
use crate::value::Value;
use crate::{Object, Runtime, handle_result};

/// A weak reference to a JavaScript object.
///
/// The referenced object may be garbage collected. Use [`lock`](Self::lock) to
/// attempt to obtain a strong reference.
pub struct WeakObject<'rt> {
    pv: *mut c_void,
    rt: &'rt Runtime,
}

impl<'rt> WeakObject<'rt> {
    /// Create a weak reference to `obj`.
    pub fn new(rt: &'rt Runtime, obj: &Object<'rt>) -> Result<Self> {
        crate::same_runtime(rt, obj.rt)?;
        let pv = unsafe { hermes__WeakObject__Create(rt.raw, obj.pv) };
        Ok(WeakObject {
            pv: handle_result(rt, pv, "WeakObject::new")?,
            rt,
        })
    }

    /// Attempt to lock the weak reference. Returns `None` if the object has
    /// been garbage collected, or `Some(value)` if it's still alive.
    pub fn lock(&self) -> Result<Option<Value<'rt>>> {
        let raw = unsafe { hermes__WeakObject__Lock(self.rt.raw, self.pv) };
        check_error(self.rt.raw)?;
        if raw.kind == HermesValueKind_Undefined {
            Ok(None)
        } else {
            Ok(Some(unsafe { Value::from_raw(self.rt, raw) }))
        }
    }
}

impl Drop for WeakObject<'_> {
    fn drop(&mut self) {
        unsafe { hermes__WeakObject__Release(self.pv) }
    }
}

impl std::fmt::Debug for WeakObject<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WeakObject({:?})", self.pv)
    }
}
