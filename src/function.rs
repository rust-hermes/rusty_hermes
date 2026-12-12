use std::ffi::c_void;
use std::ptr::NonNull;

use libhermes_sys::*;

use crate::convert::{FromJs, IntoJs};
use crate::error::{Error, Result, check_error};
use crate::value::{UNDEFINED, Value, impl_handle, raw_args};
use crate::{JsString, Runtime, handle_result, same_runtime};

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
    unsafe { crate::callback::call_host_function(rt, this, args, argc, f) }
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
        // Compiled once per runtime, with the intrinsics it uses captured
        // before any user code ran.
        let factory = crate::helpers::get(rt)?.constructor_factory(rt)?;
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

/// The `this` value of a `#[hermes_op]` call, converted to `T`.
///
/// Declare a parameter of type `This<T>` (for example `This<Value<'rt>>` or
/// `This<Object<'rt>>`) to receive the receiver of the call. It does not take
/// up a JavaScript argument position, may appear anywhere in the parameter
/// list, and converts with [`FromJs`] like any other argument: an op with a
/// `This<Object<'rt>>` parameter throws a `TypeError` when called without an
/// object receiver.
///
/// ```rust,no_run
/// use rusty_hermes::{Object, Result, Runtime, This, hermes_op};
///
/// #[hermes_op]
/// fn get_x<'rt>(this: This<Object<'rt>>) -> Result<f64> {
///     this.get("x")?.as_number().ok_or_else(|| rusty_hermes::Error::js_named("TypeError", "no x"))
/// }
///
/// let rt = Runtime::new().unwrap();
/// get_x::register(&rt).unwrap();
/// assert_eq!(rt.eval("({ x: 4, get_x }).get_x()").unwrap().as_number(), Some(4.0));
/// ```
#[derive(Debug)]
pub struct This<T>(pub T);

impl<T> This<T> {
    /// Unwrap the converted `this` value.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> std::ops::Deref for This<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> std::ops::DerefMut for This<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

/// The receiver and arguments of a `#[hermes_op]` call, read in parameter
/// order by [`FromJsArg`].
#[doc(hidden)]
pub struct OpArgs<'a, 'rt> {
    rt: &'rt Runtime,
    this: &'a Value<'rt>,
    args: &'a [Value<'rt>],
    next: usize,
}

impl<'a, 'rt> OpArgs<'a, 'rt> {
    pub fn new(rt: &'rt Runtime, this: &'a Value<'rt>, args: &'a [Value<'rt>]) -> Self {
        OpArgs {
            rt,
            this,
            args,
            next: 0,
        }
    }

    /// Convert the next JavaScript argument, `undefined` if it is missing.
    fn next_arg<T: FromJs<'rt>>(&mut self) -> Result<T> {
        let i = self.next;
        self.next += 1;
        match self.args.get(i) {
            Some(v) => T::from_js(self.rt, v),
            None => T::from_js(self.rt, &Value::undefined(self.rt)),
        }
    }
}

/// A type a `#[hermes_op]` parameter can have.
///
/// Implemented for every [`FromJs`] type (one JavaScript argument each, in
/// order), for `&Runtime` (the runtime the op is called on) and for
/// [`This<T>`] (the receiver). The latter two take no argument position.
///
/// Misuse is a compile error:
///
/// ```compile_fail
/// #[rusty_hermes::hermes_op]
/// fn borrowed(s: &str) -> usize { s.len() } // not `FromJs`: use `String`
/// ```
///
/// ```compile_fail
/// #[rusty_hermes::hermes_op]
/// fn exclusive(rt: &mut rusty_hermes::Runtime) {} // only `&Runtime`
/// ```
///
/// ```compile_fail
/// // Handles must use the runtime's lifetime, not `'static`.
/// #[rusty_hermes::hermes_op]
/// fn keep(o: rusty_hermes::Object<'static>) {}
/// ```
///
/// ```compile_fail
/// #[rusty_hermes::hermes_op]
/// fn file() -> std::fs::File { unimplemented!() } // not `IntoJs`
/// ```
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be a `#[hermes_op]` parameter",
    label = "not a `FromJs` type, `&Runtime` or `This<T>`",
    note = "op parameters must implement `FromJs`, or be `&Runtime` or `This<T>` with `T: FromJs`"
)]
pub trait FromJsArg<'rt>: Sized {
    /// How many JavaScript arguments the parameter consumes (0 or 1).
    const ARGS: u32;

    fn from_arg(args: &mut OpArgs<'_, 'rt>) -> Result<Self>;
}

impl<'rt, T: FromJs<'rt>> FromJsArg<'rt> for T {
    const ARGS: u32 = 1;

    fn from_arg(args: &mut OpArgs<'_, 'rt>) -> Result<Self> {
        args.next_arg()
    }
}

impl<'rt> FromJsArg<'rt> for &'rt Runtime {
    const ARGS: u32 = 0;

    fn from_arg(args: &mut OpArgs<'_, 'rt>) -> Result<Self> {
        Ok(args.rt)
    }
}

impl<'rt, T: FromJs<'rt>> FromJsArg<'rt> for This<T> {
    const ARGS: u32 = 0;

    fn from_arg(args: &mut OpArgs<'_, 'rt>) -> Result<Self> {
        T::from_js(args.rt, args.this).map(This)
    }
}

/// A type a `#[hermes_op]` function can return.
///
/// Implemented for every [`IntoJs`] type and for `Result<T, E>` where
/// `E: Into<Error>`.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be returned from a `#[hermes_op]`",
    note = "ops must return an `IntoJs` type, or a `Result<T, E>` with such a `T` and `E: Into<rusty_hermes::Error>`"
)]
pub trait IntoJsRet<'rt> {
    fn into_ret(self, rt: &'rt Runtime) -> Result<Value<'rt>>;
}

impl<'rt, T: IntoJs<'rt>> IntoJsRet<'rt> for T {
    fn into_ret(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        self.into_js(rt)
    }
}

impl<'rt, T: IntoJsRet<'rt>, E: Into<Error>> IntoJsRet<'rt> for std::result::Result<T, E> {
    fn into_ret(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        match self {
            Ok(v) => v.into_ret(rt),
            Err(e) => Err(e.into()),
        }
    }
}
