use std::mem::ManuallyDrop;
use std::ptr;

use libhermes_sys::*;

use crate::Runtime;
use crate::error::{Error, Result, check_error};
use crate::value::{Value, ValueKind, is_pointer_kind};

/// A handle to a JavaScript value that does not borrow its [`Runtime`].
///
/// Every other handle carries the runtime's lifetime, which rules out keeping
/// one in a struct that outlives the borrow: an event loop that holds a
/// promise's `resolve` function across turns, a cache of callbacks, a host
/// object that refers back to JavaScript. A `Persistent` owns its own
/// reference to the value instead, and hands out an ordinary handle again
/// through [`get`](Self::get) given the runtime.
///
/// It records which runtime the value belongs to and watches whether that
/// runtime still exists. [`get`](Self::get) fails for any other runtime, and
/// dropping a `Persistent` after its runtime is gone releases nothing, since
/// the runtime already freed the value. Like `Runtime`, it is neither `Send`
/// nor `Sync`.
///
/// ```rust,no_run
/// use rusty_hermes::{Persistent, Runtime, Value};
///
/// let rt = Runtime::new().unwrap();
/// let kept = Persistent::new(rt.eval("(x) => x * 2").unwrap());
/// // Later, with the runtime borrowed again:
/// let f = kept.get(&rt).unwrap().into_function().unwrap();
/// let out = f.call(&[Value::from_number(&rt, 21.0)]).unwrap();
/// assert_eq!(out.as_number(), Some(42.0));
/// ```
pub struct Persistent {
    raw: HermesValue,
    rt: *mut HermesRt,
    /// Null for primitives, which hold no reference to release.
    alive: *mut HermesRuntimeAlive,
}

impl Persistent {
    /// Take ownership of a handle, detaching it from the runtime borrow.
    pub fn new<'rt>(value: impl Into<Value<'rt>>) -> Persistent {
        let value: Value<'rt> = value.into();
        let rt = value.rt.raw;
        let raw = value.into_raw();
        let alive = if is_pointer_kind(raw.kind) {
            unsafe { hermes__Runtime__AliveHandle(rt) }
        } else {
            ptr::null_mut()
        };
        Persistent { raw, rt, alive }
    }

    /// The kind of the stored value.
    pub fn kind(&self) -> ValueKind {
        ValueKind::from_raw(self.raw.kind)
    }

    /// Whether the runtime this value belongs to still exists.
    pub fn is_alive(&self) -> bool {
        self.alive.is_null() || unsafe { hermes__RuntimeAlive__IsAlive(self.alive) }
    }

    /// Whether this value belongs to `rt`.
    pub fn belongs_to(&self, rt: &Runtime) -> bool {
        ptr::eq(self.rt, rt.raw) && self.is_alive()
    }

    fn check(&self, rt: &Runtime) -> Result<()> {
        if !ptr::eq(self.rt, rt.raw) {
            return Err(Error::RuntimeError(
                "value belongs to a different runtime".into(),
            ));
        }
        if !self.is_alive() {
            return Err(Error::RuntimeError(
                "the value's runtime no longer exists".into(),
            ));
        }
        Ok(())
    }

    /// Borrow the value again as an ordinary handle on `rt`.
    ///
    /// Fails if `rt` is not the runtime the value was taken from.
    pub fn get<'rt>(&self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        self.check(rt)?;
        if !is_pointer_kind(self.raw.kind) {
            return Ok(unsafe { Value::from_raw(rt, self.raw) });
        }
        let raw = unsafe { hermes__Value__Clone(rt.raw, &self.raw) };
        check_error(rt.raw)?;
        Ok(unsafe { Value::from_raw(rt, raw) })
    }

    /// Turn this back into an ordinary handle on `rt`, without cloning.
    ///
    /// Fails if `rt` is not the runtime the value was taken from; the value
    /// is released either way.
    pub fn into_value<'rt>(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        self.check(rt)?;
        let this = ManuallyDrop::new(self);
        if !this.alive.is_null() {
            unsafe { hermes__RuntimeAlive__Delete(this.alive) };
        }
        Ok(unsafe { Value::from_raw(rt, this.raw) })
    }
}

impl Clone for Persistent {
    /// A second owned reference to the same value. Once the runtime is gone
    /// the clone is as dead as the original.
    fn clone(&self) -> Persistent {
        if self.alive.is_null() {
            return Persistent {
                raw: self.raw,
                rt: self.rt,
                alive: ptr::null_mut(),
            };
        }
        let alive = unsafe { hermes__RuntimeAlive__Clone(self.alive) };
        let raw = if unsafe { hermes__RuntimeAlive__IsAlive(alive) } {
            let raw = unsafe { hermes__Value__Clone(self.rt, &self.raw) };
            if let Err(e) = check_error(self.rt) {
                panic!("rusty_hermes: failed to clone a JS handle: {e}");
            }
            raw
        } else {
            self.raw
        };
        Persistent {
            raw,
            rt: self.rt,
            alive,
        }
    }
}

impl Drop for Persistent {
    fn drop(&mut self) {
        if self.alive.is_null() {
            return;
        }
        if unsafe { hermes__RuntimeAlive__IsAlive(self.alive) } {
            unsafe { hermes__Value__Release(&mut self.raw) };
        }
        unsafe { hermes__RuntimeAlive__Delete(self.alive) };
    }
}

impl std::fmt::Debug for Persistent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = if self.is_alive() { "alive" } else { "dead" };
        write!(f, "Persistent({:?}, {state})", self.kind())
    }
}
