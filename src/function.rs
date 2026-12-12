use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::ptr::NonNull;

use libhermes_sys::*;

use crate::convert::{FromJs, IntoJs};
use crate::error::{Error, Result, check_error};
use crate::value::{UNDEFINED, Value, impl_handle, raw_args};
use crate::{JsString, Runtime, handle_result, same_runtime};

/// Turns a host function into a constructor: an ordinary JavaScript
/// function, so `new`, `instanceof`, `.prototype` and `class ... extends`
/// all work, whose body runs the host function with the new object as
/// `this`. Named through a computed key so `.name` is right.
const CONSTRUCTOR_FACTORY: &str = r#"(function (name, length, init) {
  const C = { [name]: function () {
    if (new.target === undefined) {
      throw new TypeError("Constructor " + name + " requires 'new'");
    }
    const result = init.apply(this, arguments);
    return (typeof result === "object" && result !== null) || typeof result === "function"
      ? result
      : this;
  } }[name];
  Object.defineProperty(C, "length", { value: length, configurable: true });
  return C;
})"#;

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
    // May run on the collector's thread; the closure need not be `Send`.
    unsafe { crate::deferred::release::<Box<HostFn>>(user_data) };
}

impl<'rt> Function<'rt> {
    /// Expose a Rust closure to JavaScript.
    ///
    /// `param_count` is the function's reported `length`. Errors returned by
    /// the closure are thrown into JavaScript; panics are caught and thrown as
    /// errors too. The closure is dropped after the JS function is garbage
    /// collected, always on the runtime's thread: if the collector frees the
    /// function on its background thread, the drop waits until this thread
    /// next enters the runtime (see
    /// [`Object::set_native_state`](crate::Object::set_native_state)).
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
        let boxed: Box<HostFn> = Box::new(f);
        let user_data = crate::deferred::into_raw(rt.raw, boxed);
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

    /// Expose a Rust closure to JavaScript as a constructor.
    ///
    /// Host functions cannot be called with `new`, so this wraps one in an
    /// ordinary JavaScript function. `new C(...)` creates the object from
    /// `C.prototype`, or from the subclass's under `class D extends C`, then
    /// runs the closure with that object as `this` and the arguments. The
    /// closure initializes it and returns `undefined`, or returns another
    /// object to construct that instead, as a JavaScript constructor would.
    /// Calling the result without `new` throws a `TypeError`.
    ///
    /// ```rust,no_run
    /// use rusty_hermes::{Function, Runtime, Value};
    ///
    /// let rt = Runtime::new().unwrap();
    /// let point = Function::from_constructor(&rt, "Point", 2, |rt, this, args| {
    ///     let this = this.duplicate().into_object()?;
    ///     this.set("x", args[0].duplicate())?;
    ///     this.set("y", args[1].duplicate())?;
    ///     Ok(Value::undefined(rt))
    /// }).unwrap();
    /// rt.global().set("Point", point).unwrap();
    /// assert_eq!(rt.eval("new Point(1, 2).y").unwrap().as_number(), Some(2.0));
    /// ```
    pub fn from_constructor<F>(rt: &'rt Runtime, name: &str, param_count: u32, f: F) -> Result<Self>
    where
        F: for<'a> Fn(&'a Runtime, &Value<'a>, &[Value<'a>]) -> Result<Value<'a>> + 'static,
    {
        let init = Function::from_closure(rt, name, param_count, f)?;
        let factory = rt
            .eval_with_url(CONSTRUCTOR_FACTORY, "<rusty_hermes constructor>")?
            .into_function()?;
        factory
            .call(&[
                JsString::new(rt, name)?.into(),
                Value::from_number(rt, f64::from(param_count)),
                init.into(),
            ])?
            .into_function()
    }

    /// Create a host function from a raw C callback.
    ///
    /// `finalizer` runs exactly once: when the function is garbage collected,
    /// or before this returns if creation fails.
    ///
    /// # Safety
    /// `callback` must follow the [`HermesHostFunctionCallback`] contract and
    /// `user_data` must stay valid until `finalizer` runs. The garbage
    /// collector may call `finalizer` from its background thread, so it must
    /// be safe to run there, must not unwind and must not use the runtime.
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

    /// Call this function with `undefined` as `this`.
    pub fn call(&self, args: &[Value<'rt>]) -> Result<Value<'rt>> {
        let c_args = raw_args(self.rt, args)?;
        let this = UNDEFINED;
        let raw = unsafe {
            hermes__Function__Call(self.rt.raw, self.pv, &this, c_args.as_ptr(), c_args.len())
        };
        check_error(self.rt.raw)?;
        Ok(unsafe { Value::from_raw(self.rt, raw) })
    }

    /// Call as a constructor (`new Func(...args)`).
    pub fn call_as_constructor(&self, args: &[Value<'rt>]) -> Result<Value<'rt>> {
        let c_args = raw_args(self.rt, args)?;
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
        let c_args = raw_args(self.rt, args)?;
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
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Function__IsHostFunction(self.rt.raw, self.pv)
        })
    }

    /// Borrow the Rust closure behind this function, if it was created with
    /// [`from_closure`](Self::from_closure).
    ///
    /// Returns `None` for everything else: JavaScript functions, bound
    /// functions and proxies (also when they wrap a closure), `#[hermes_op]`
    /// functions, functions made with
    /// [`from_raw_callback`](Self::from_raw_callback), and the constructor
    /// returned by [`from_constructor`](Self::from_constructor), which is a
    /// JavaScript function wrapping the closure.
    ///
    /// Calling the returned closure runs it directly, without entering
    /// JavaScript: an `Err` is returned to the caller as is and a panic
    /// unwinds into the caller.
    ///
    /// ```rust,no_run
    /// use rusty_hermes::{Function, Runtime, Value};
    ///
    /// let rt = Runtime::new().unwrap();
    /// let f = Function::from_closure(&rt, "answer", 0, |rt, _this, _args| {
    ///     Ok(Value::from_number(rt, 42.0))
    /// }).unwrap();
    /// let host_fn = f.host_fn().unwrap();
    /// let v = host_fn(&rt, &Value::undefined(&rt), &[]).unwrap();
    /// assert_eq!(v.as_number(), Some(42.0));
    /// ```
    pub fn host_fn(&self) -> Option<&HostFn> {
        let data = crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Function__GetHostFunctionDataIf(self.rt.raw, self.pv, closure_trampoline)
        });
        if data.is_null() {
            return None;
        }
        // SAFETY: the binding only returns `data` for a host function it
        // created with `closure_trampoline`, which is private to this module
        // and only ever paired with the boxed `Box<HostFn>` leaked in
        // `from_closure`. The box is freed when the function object is
        // garbage collected, and this handle keeps that object alive for at
        // least as long as the `&self` borrow the result is tied to.
        Some(unsafe { &**(data as *const Box<HostFn>) })
    }

    /// The `user_data` pointer this host function was created with through
    /// [`from_raw_callback`](Self::from_raw_callback), or `None` if this is
    /// not such a function or its `user_data` is null, as for `#[hermes_op]`
    /// functions.
    ///
    /// The pointer stays valid until the function's finalizer runs, which
    /// cannot happen while this handle is alive. For a function made with
    /// [`from_closure`](Self::from_closure) it points at crate-internal
    /// state; use [`host_fn`](Self::host_fn) instead.
    pub fn host_function_data(&self) -> Option<NonNull<c_void>> {
        NonNull::new(crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Function__GetHostFunctionData(self.rt.raw, self.pv)
        }))
    }
}

impl_handle!(
    Function,
    "function",
    HermesValueKind_Object,
    hermes__Function__Release,
    into_function
);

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
