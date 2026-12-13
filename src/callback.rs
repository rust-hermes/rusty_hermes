//! The shared host-callback wrapper.
//!
//! Every Rust callback the engine invokes (closures, `#[hermes_op]`
//! functions and the host-object hooks) runs through [`guard`]: it catches
//! panics, turns an `Err` or a panic into the runtime's pending error, and
//! checks that what the callback returns belongs to the runtime it was
//! called on.

use std::ffi::c_void;
use std::mem::{ManuallyDrop, MaybeUninit};

use libhermes_sys::*;

use crate::error::{Error, Result};
use crate::propnameid::PropNameId;
use crate::value::{UNDEFINED, Value};
use crate::{Runtime, same_runtime};

/// What a host callback returns, and how it is handed back to the binding.
pub(crate) trait CallbackReturn<'rt> {
    /// The representation the binding expects.
    type Raw;

    /// Give up ownership as `Raw`, after checking that every handle belongs
    /// to `rt`. On error, `self` is released on its own runtime.
    fn into_raw_checked(self, rt: &'rt Runtime) -> Result<Self::Raw>;

    /// What to return to the binding when an error is pending.
    fn failed() -> Self::Raw;
}

impl<'rt> CallbackReturn<'rt> for Value<'rt> {
    type Raw = HermesValue;

    fn into_raw_checked(self, rt: &'rt Runtime) -> Result<HermesValue> {
        // A closure that captures a `&'static Runtime` can return one of its
        // values; `self` is then dropped (on its own runtime) here.
        same_runtime(rt, self.rt)?;
        Ok(self.into_raw())
    }

    fn failed() -> HermesValue {
        UNDEFINED
    }
}

impl CallbackReturn<'_> for () {
    type Raw = ();

    fn into_raw_checked(self, _rt: &Runtime) -> Result<()> {
        Ok(())
    }

    fn failed() {}
}

/// Property names, as an array allocated with `hermes__Alloc` and its length.
impl<'rt> CallbackReturn<'rt> for Vec<PropNameId<'rt>> {
    type Raw = (*mut *mut c_void, usize);

    fn into_raw_checked(self, rt: &'rt Runtime) -> Result<Self::Raw> {
        // Every name is released on its own runtime if one does not match.
        if let Some(err) = self.iter().find_map(|n| same_runtime(rt, n.rt).err()) {
            return Err(err);
        }
        if self.is_empty() {
            return Ok(Self::failed());
        }
        let array = unsafe { hermes__Alloc(self.len() * std::mem::size_of::<*mut c_void>()) }
            as *mut *mut c_void;
        if array.is_null() {
            return Err(Error::RuntimeError("out of memory".into()));
        }
        let count = self.len();
        for (i, name) in self.into_iter().enumerate() {
            unsafe { *array.add(i) = name.into_raw() };
        }
        Ok((array, count))
    }

    fn failed() -> Self::Raw {
        (std::ptr::null_mut(), 0)
    }
}

/// Run the body of a host callback invoked on `rt`.
///
/// A panic or an `Err` becomes the runtime's pending error, as does a
/// returned handle of another runtime; the binding then gets
/// [`CallbackReturn::failed`] and throws the error into JavaScript.
///
/// # Safety
/// `rt` must be the runtime the engine is invoking the callback on.
pub(crate) unsafe fn guard<'rt, R: CallbackReturn<'rt>>(
    rt: &'rt Runtime,
    body: impl FnOnce() -> Result<R>,
) -> R::Raw {
    let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
        Ok(result) => result.and_then(|v| v.into_raw_checked(rt)),
        Err(payload) => {
            unsafe { crate::__private::throw_panic(rt.raw, payload) };
            return R::failed();
        }
    };
    match result {
        Ok(raw) => raw,
        Err(e) => {
            unsafe { crate::__private::throw_error(rt.raw, &e) };
            R::failed()
        }
    }
}

/// Borrow a value the binding owns for the duration of a callback.
///
/// # Safety
/// `raw` must belong to `rt` and stay alive while the result is used.
pub(crate) unsafe fn borrow_value(rt: &Runtime, raw: HermesValue) -> ManuallyDrop<Value<'_>> {
    ManuallyDrop::new(Value { raw, rt })
}

/// Borrow a property name the binding owns for the duration of a callback.
///
/// # Safety
/// `pv` must be a property name of `rt` that stays alive while the result is
/// used.
pub(crate) unsafe fn borrow_prop_name(
    rt: &Runtime,
    pv: *const c_void,
) -> ManuallyDrop<PropNameId<'_>> {
    ManuallyDrop::new(PropNameId {
        pv: pv as *mut c_void,
        rt,
    })
}

/// Calls with up to this many arguments borrow them without allocating.
const INLINE_ARGS: usize = 8;

/// Run `f` on the argument array of a host function call, borrowed as
/// `Value`s without duplicating the handles.
///
/// # Safety
/// `args` must point to `argc` values of `rt` (or be null when `argc` is 0)
/// that stay alive during the call.
unsafe fn with_args<'rt, T>(
    rt: &'rt Runtime,
    args: *const HermesValue,
    argc: usize,
    f: impl FnOnce(&[Value<'rt>]) -> T,
) -> T {
    let raws = unsafe { crate::__private::borrow_args(args, argc) };
    let wrap = |raw: HermesValue| ManuallyDrop::new(Value { raw, rt });
    // `ManuallyDrop<Value>` is `repr(transparent)` over `Value`, so a slice of
    // one is a slice of the other; the binding keeps owning the handles.
    let as_values = |borrowed: &[ManuallyDrop<Value<'rt>>]| -> &[Value<'rt>] {
        unsafe { std::slice::from_raw_parts(borrowed.as_ptr().cast(), borrowed.len()) }
    };
    if raws.len() <= INLINE_ARGS {
        // Only the slots in use are written.
        let mut inline = [const { MaybeUninit::<ManuallyDrop<Value<'rt>>>::uninit() }; INLINE_ARGS];
        for (slot, &raw) in inline.iter_mut().zip(raws) {
            slot.write(wrap(raw));
        }
        // SAFETY: the first `raws.len()` slots were just initialized, and
        // `MaybeUninit<T>` has the layout of `T`.
        let used = unsafe {
            std::slice::from_raw_parts(
                inline.as_ptr().cast::<ManuallyDrop<Value<'rt>>>(),
                raws.len(),
            )
        };
        f(as_values(used))
    } else {
        let heap: Vec<ManuallyDrop<Value<'rt>>> = raws.iter().copied().map(wrap).collect();
        f(as_values(&heap))
    }
}

/// The whole host function protocol: borrow the runtime, `this` and the
/// arguments, then run `f` under [`guard`].
///
/// # Safety
/// The arguments must be those the binding passed to a
/// [`HermesHostFunctionCallback`].
pub(crate) unsafe fn call_host_function<F>(
    rt: *mut HermesRt,
    this: *const HermesValue,
    args: *const HermesValue,
    argc: usize,
    f: F,
) -> HermesValue
where
    F: for<'a> FnOnce(&'a Runtime, &Value<'a>, &[Value<'a>]) -> Result<Value<'a>>,
{
    let rt = unsafe { Runtime::borrow_raw(rt) };
    let this = unsafe { borrow_value(&rt, *this) };
    unsafe { with_args(&rt, args, argc, |args| guard(&rt, || f(&rt, &this, args))) }
}
