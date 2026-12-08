use std::ffi::c_void;
use std::mem::ManuallyDrop;

use libhermes_sys::*;

use crate::convert::{FromJs, IntoJs};
use crate::error::{Error, Result, check_error};
use crate::value::Value;
use crate::{Runtime, handle_result, same_runtime};

/// A JavaScript function handle.
pub struct Function<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

/// The signature of a Rust closure exposed to JavaScript through
/// [`Function::from_closure`]: `(runtime, this, args) -> Result<Value>`.
pub type HostFn = dyn for<'a> Fn(&'a Runtime, &Value<'a>, &[Value<'a>]) -> Result<Value<'a>>;

unsafe extern "C" fn closure_trampoline(
    rt: *mut HermesRt,
    this: *const HermesValue,
    args: *const HermesValue,
    argc: usize,
    user_data: *mut c_void,
) -> HermesValue {
    let f = unsafe { &**(user_data as *const Box<HostFn>) };
    let rt_ref = unsafe { Runtime::borrow_raw(rt) };
    let this_v = ManuallyDrop::new(Value {
        raw: unsafe { *this },
        rt: &rt_ref,
    });
    // Borrow the arguments without cloning: ManuallyDrop<Value> is
    // repr(transparent) over Value, and the C side owns the handles.
    let borrowed: Vec<ManuallyDrop<Value<'_>>> =
        unsafe { crate::__private::borrow_args(args, argc) }
            .iter()
            .map(|raw| {
                ManuallyDrop::new(Value {
                    raw: *raw,
                    rt: &rt_ref,
                })
            })
            .collect();
    let args_slice: &[Value<'_>] = unsafe {
        std::slice::from_raw_parts(borrowed.as_ptr() as *const Value<'_>, borrowed.len())
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        f(&rt_ref, &this_v, args_slice)
    })) {
        Ok(Ok(v)) => v.into_raw(),
        Ok(Err(e)) => unsafe { crate::__private::throw_error(rt, &e) },
        Err(p) => unsafe { crate::__private::throw_panic(rt, p) },
    }
}

unsafe extern "C" fn closure_finalizer(user_data: *mut c_void) {
    drop(unsafe { Box::from_raw(user_data as *mut Box<HostFn>) });
}

impl<'rt> Function<'rt> {
    /// Expose a Rust closure to JavaScript.
    ///
    /// `param_count` is the function's reported `length`. Errors returned by
    /// the closure are thrown into JavaScript; panics are caught and thrown as
    /// errors too. The closure is dropped when the JS function is garbage
    /// collected.
    ///
    /// ```rust,no_run
    /// use rusty_hermes::{Function, Runtime, Value};
    ///
    /// let rt = Runtime::new().unwrap();
    /// let counter = std::cell::Cell::new(0);
    /// let f = Function::from_closure(&rt, "count", 0, move |rt, _this, _args| {
    ///     counter.set(counter.get() + 1);
    ///     Ok(Value::from_number(rt, counter.get() as f64))
    /// }).unwrap();
    /// rt.global().set("count", f).unwrap();
    /// assert_eq!(rt.eval("count(); count()").unwrap().as_number(), Some(2.0));
    /// ```
    pub fn from_closure<F>(rt: &'rt Runtime, name: &str, param_count: u32, f: F) -> Result<Self>
    where
        F: for<'a> Fn(&'a Runtime, &Value<'a>, &[Value<'a>]) -> Result<Value<'a>> + 'static,
    {
        let boxed: Box<Box<HostFn>> = Box::new(Box::new(f));
        let user_data = Box::into_raw(boxed) as *mut c_void;
        // The binding owns `user_data` from here on and runs the finalizer
        // exactly once, also when creation fails.
        unsafe {
            Self::from_raw_callback(
                rt,
                name,
                param_count,
                closure_trampoline,
                user_data,
                Some(closure_finalizer),
            )
        }
    }

    /// Create a host function from a raw C callback.
    ///
    /// `finalizer` runs exactly once: when the function is garbage collected,
    /// or before this returns if creation fails.
    ///
    /// # Safety
    /// `callback` must follow the [`HermesHostFunctionCallback`] contract and
    /// `user_data` must stay valid until `finalizer` runs.
    pub unsafe fn from_raw_callback(
        rt: &'rt Runtime,
        name: &str,
        param_count: u32,
        callback: HermesHostFunctionCallback,
        user_data: *mut c_void,
        finalizer: Option<HermesHostFunctionFinalizer>,
    ) -> Result<Self> {
        let name_pv = unsafe { hermes__PropNameID__ForUtf8(rt.raw, name.as_ptr(), name.len()) };
        let name_pv = match handle_result(rt, name_pv, "create function name") {
            Ok(pv) => pv,
            Err(e) => {
                // The binding never saw `user_data`; honor the contract that
                // the finalizer always runs.
                if let Some(fin) = finalizer {
                    unsafe { fin(user_data) };
                }
                return Err(e);
            }
        };
        let pv = unsafe {
            hermes__Function__CreateFromHostFunction(
                rt.raw,
                name_pv,
                param_count,
                callback,
                user_data,
                finalizer,
            )
        };
        unsafe { hermes__PropNameID__Release(name_pv) };
        Ok(Function {
            pv: handle_result(rt, pv, "create host function")?,
            rt,
        })
    }

    /// The runtime this function belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    /// Create a second handle to the same function.
    pub fn duplicate(&self) -> Function<'rt> {
        Function {
            pv: crate::value::clone_pv(self.rt, HermesValueKind_Object, self.pv),
            rt: self.rt,
        }
    }

    fn raw_args(&self, args: &[Value<'rt>]) -> Result<Vec<HermesValue>> {
        args.iter()
            .map(|a| same_runtime(self.rt, a.rt).map(|_| a.raw))
            .collect()
    }

    /// Call this function with `undefined` as `this`.
    pub fn call(&self, args: &[Value<'rt>]) -> Result<Value<'rt>> {
        let c_args = self.raw_args(args)?;
        let this = HermesValue {
            kind: HermesValueKind_Undefined,
            data: HermesValueData { number: 0.0 },
        };
        let raw = unsafe {
            hermes__Function__Call(self.rt.raw, self.pv, &this, c_args.as_ptr(), c_args.len())
        };
        check_error(self.rt.raw)?;
        Ok(unsafe { Value::from_raw(self.rt, raw) })
    }

    /// Call as a constructor (`new Func(...args)`).
    pub fn call_as_constructor(&self, args: &[Value<'rt>]) -> Result<Value<'rt>> {
        let c_args = self.raw_args(args)?;
        let raw = unsafe {
            hermes__Function__CallAsConstructor(self.rt.raw, self.pv, c_args.as_ptr(), c_args.len())
        };
        check_error(self.rt.raw)?;
        Ok(unsafe { Value::from_raw(self.rt, raw) })
    }

    /// Call this function with a specific `this` value.
    ///
    /// JSI only supports object receivers; a primitive `this` is passed as
    /// `undefined`.
    pub fn call_with_this(&self, this: &Value<'rt>, args: &[Value<'rt>]) -> Result<Value<'rt>> {
        same_runtime(self.rt, this.rt)?;
        let c_args = self.raw_args(args)?;
        let raw = unsafe {
            hermes__Function__Call(
                self.rt.raw,
                self.pv,
                &this.raw,
                c_args.as_ptr(),
                c_args.len(),
            )
        };
        check_error(self.rt.raw)?;
        Ok(unsafe { Value::from_raw(self.rt, raw) })
    }

    pub fn is_host_function(&self) -> bool {
        unsafe { hermes__Function__IsHostFunction(self.rt.raw, self.pv) }
    }
}

impl Drop for Function<'_> {
    fn drop(&mut self) {
        unsafe { hermes__Function__Release(self.pv) }
    }
}

// -- Into<Value> / TryFrom<Value> ---------------------------------------------

impl<'rt> From<Function<'rt>> for Value<'rt> {
    fn from(f: Function<'rt>) -> Value<'rt> {
        let f = ManuallyDrop::new(f);
        Value {
            raw: HermesValue {
                kind: HermesValueKind_Object,
                data: HermesValueData { pointer: f.pv },
            },
            rt: f.rt,
        }
    }
}

impl<'rt> TryFrom<Value<'rt>> for Function<'rt> {
    type Error = Error;
    fn try_from(val: Value<'rt>) -> Result<Self> {
        val.into_function()
    }
}

impl std::fmt::Debug for Function<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Function({:?})", self.pv)
    }
}

// =============================================================================
// Trampoline support (used by #[hermes_op] generated code)
// =============================================================================

/// Extract a Rust value from a raw `HermesValue` arg during a host call.
///
/// Implemented for every type that implements [`FromJs`] for all runtimes,
/// which includes primitives, `String`, `Option<T>`, `Vec<T>`, maps, sets and
/// `#[derive(FromJs)]` types.
pub trait FromJsArg: Sized {
    /// # Safety
    /// `rt` must be a valid, non-null pointer to an active Hermes runtime and
    /// `raw` must belong to it.
    unsafe fn from_arg(rt: *mut HermesRt, raw: &HermesValue) -> Result<Self>;
}

impl<T: for<'rt> FromJs<'rt>> FromJsArg for T {
    unsafe fn from_arg(rt: *mut HermesRt, raw: &HermesValue) -> Result<Self> {
        let rt_ref = unsafe { Runtime::borrow_raw(rt) };
        let value = ManuallyDrop::new(Value {
            raw: *raw,
            rt: &rt_ref,
        });
        T::from_js(&rt_ref, &value)
    }
}

/// Convert a Rust return value into a raw `HermesValue`.
///
/// Implemented for every type that implements [`IntoJs`] for all runtimes,
/// and for `Result<T, E>` where `E: Into<Error>`.
pub trait IntoJsRet {
    /// # Safety
    /// `rt` must be a valid, non-null pointer to an active Hermes runtime.
    unsafe fn into_ret(self, rt: *mut HermesRt) -> Result<HermesValue>;
}

impl<T: for<'rt> IntoJs<'rt>> IntoJsRet for T {
    unsafe fn into_ret(self, rt: *mut HermesRt) -> Result<HermesValue> {
        let rt_ref = unsafe { Runtime::borrow_raw(rt) };
        let value = self.into_js(&rt_ref)?;
        Ok(value.into_raw())
    }
}

impl<T: IntoJsRet, E: Into<Error>> IntoJsRet for std::result::Result<T, E> {
    unsafe fn into_ret(self, rt: *mut HermesRt) -> Result<HermesValue> {
        match self {
            Ok(v) => unsafe { v.into_ret(rt) },
            Err(e) => Err(e.into()),
        }
    }
}
