#![allow(non_upper_case_globals)]

//! High-level, safe Rust bindings for the Hermes JavaScript engine.
//!
//! Built on top of [`libhermes_sys`] (flat C FFI), this crate provides
//! ergonomic Rust types with lifetime-based safety: all JS values carry a
//! `'rt` lifetime tied to their [`Runtime`], preventing use-after-free at
//! compile time. Every handle also records which runtime it belongs to, so
//! mixing values between runtimes is reported as an error instead of
//! corrupting the engine.
//!
//! # Quick start
//!
//! ```rust,no_run
//! use rusty_hermes::{Runtime, hermes_op};
//!
//! #[hermes_op]
//! fn add(a: f64, b: f64) -> f64 { a + b }
//!
//! let rt = Runtime::new().unwrap();
//! add::register(&rt).unwrap();
//!
//! let result = rt.eval("add(10, 20)").unwrap();
//! assert_eq!(result.as_number(), Some(30.0));
//! ```
//!
//! # Errors
//!
//! Errors returned from host functions (including `#[hermes_op]` functions)
//! are thrown into JavaScript as real exceptions, so `try`/`catch` and
//! promise rejection work as expected. Errors thrown by JavaScript surface as
//! [`Error::JsException`] with the message, class name and stack; the thrown
//! value itself can be retrieved with [`Runtime::take_last_exception`].
//! Engine failures that throw no JavaScript value (such as heap exhaustion)
//! surface as [`Error::Native`].
//!
//! # Memory
//!
//! Each [`Runtime::eval`] compiles a new module. Hermes only collects those
//! during a JavaScript-heap GC, so an eval-per-request loop grows memory
//! until one happens. Prefer [`Runtime::prepare_javascript`] for code that
//! runs repeatedly, cap the heap with
//! [`RuntimeConfigBuilder::max_heap_size`], and use
//! [`Runtime::collect_garbage`] when you need to reclaim memory promptly.

mod array;
mod array_buffer;
mod bigint;
mod bytecode;
mod callback;
mod code_coverage;
#[cfg(feature = "compiler")]
mod compiler;
mod config;
mod convert;
mod deferred;
mod error;
mod event_loop;
mod function;
mod helpers;
mod instrumentation;
mod object;
mod persistent;
mod prepared_js;
mod profiler;
mod promise;
mod property_key;
mod propnameid;
mod runtime_data;
mod string;
mod symbol;
mod typed_array;
mod value;
mod weak_object;

pub use array::Array;
pub use array_buffer::{ArrayBuffer, MutableBuffer};
pub use bigint::BigInt;
pub use code_coverage::ExecutedFunction;
#[cfg(feature = "compiler")]
pub use compiler::{CompileError, CompileOptions, Diagnostic, DiagnosticKind, compile};
pub use config::{
    CompilationMode, ReleaseUnused, RuntimeConfig, RuntimeConfigBuilder, TripwireContext,
};
pub use convert::{FromJs, IntoJs};
pub use error::{Error, JsErrorKind, Result};
pub use event_loop::{EventLoopControl, Task};
pub use function::{Function, HostFn, This};
pub use instrumentation::{HeapSnapshotOptions, HeapStatsUpdate};
pub use object::{HostObject, Object};
pub use persistent::Persistent;
pub use prepared_js::PreparedJavaScript;
pub use promise::PromiseRejectionTracker;
pub use property_key::PropertyKey;
pub use propnameid::PropNameId;
pub use runtime_data::RuntimeDataKey;
pub use rusty_hermes_macros::{FromJs, IntoJs, hermes_op};
pub use string::{JsString, StringData};
pub use symbol::Symbol;
pub use typed_array::{TypedArray, Uint8Array};
pub use value::{Value, ValueKind};
pub use weak_object::WeakObject;
// Re-exported so users don't need libhermes_sys directly.
pub use libhermes_sys::HermesExternalBufferFinalizer;
pub use libhermes_sys::HermesFatalHandler;
pub use libhermes_sys::HermesNativeStateFinalizer;
pub use libhermes_sys::{
    HermesHostObjectFinalizer, HermesHostObjectGetCallback,
    HermesHostObjectGetPropertyNamesCallback, HermesHostObjectSetCallback,
};

use std::collections::HashMap;
use std::ffi::c_void;
use std::marker::PhantomData;

use libhermes_sys::*;

use crate::config::{tripwire_finalizer, tripwire_trampoline};
use crate::error::check_error;

// =============================================================================
// Internals used by generated code — not part of the public API.
// =============================================================================

#[doc(hidden)]
pub mod __private {
    use std::any::Any;

    pub use libhermes_sys::{HermesRt, HermesValue};

    pub use crate::function::{FromJsArg, IntoJsRet, OpArgs};
    use crate::{Error, Function, Result, Runtime, Value};
    use libhermes_sys::HermesHostFunctionCallback;

    /// Run an op's `invoke` function as a host function callback: the shared
    /// wrapper borrows `this` and the arguments, catches panics, throws
    /// errors into JavaScript and checks the returned value's runtime.
    ///
    /// # Safety
    /// The arguments must be those the binding passed to the op's
    /// [`HermesHostFunctionCallback`].
    pub unsafe fn call_op<F>(
        rt: *mut HermesRt,
        this: *const HermesValue,
        args: *const HermesValue,
        argc: usize,
        invoke: F,
    ) -> HermesValue
    where
        F: for<'a> FnOnce(&'a Runtime, &Value<'a>, &[Value<'a>]) -> Result<Value<'a>>,
    {
        unsafe { crate::callback::call_host_function(rt, this, args, argc, invoke) }
    }

    /// Borrow the argument array passed to a host function callback.
    ///
    /// # Safety
    /// `args` must point to `argc` valid values for the lifetime `'a`.
    pub unsafe fn borrow_args<'a>(args: *const HermesValue, argc: usize) -> &'a [HermesValue] {
        if argc == 0 || args.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(args, argc) }
        }
    }

    /// Record `err` as the pending exception on the runtime and return
    /// undefined. The binding throws it into JavaScript when the callback
    /// returns.
    ///
    /// # Safety
    /// `rt` must be the runtime the callback was invoked on.
    pub unsafe fn throw_error(rt: *mut HermesRt, err: &Error) -> HermesValue {
        crate::throw_error_raw(rt, err);
        crate::value::UNDEFINED
    }

    /// Convert a caught panic payload into a pending JS error.
    ///
    /// # Safety
    /// `rt` must be the runtime the callback was invoked on.
    pub unsafe fn throw_panic(rt: *mut HermesRt, payload: Box<dyn Any + Send>) -> HermesValue {
        let msg = if let Some(s) = payload.downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic".to_string()
        };
        let err = Error::RuntimeError(format!("panic in host function: {msg}"));
        unsafe { throw_error(rt, &err) }
    }

    /// Create a host function from a raw callback (used by `#[hermes_op]`).
    pub fn create_op<'a>(
        rt: &'a Runtime,
        name: &str,
        param_count: u32,
        callback: HermesHostFunctionCallback,
    ) -> Result<Function<'a>> {
        unsafe {
            Function::from_raw_callback(rt, name, param_count, callback, std::ptr::null_mut(), None)
        }
    }
}

/// Record `err` as the pending exception on `rt` (as a JS error object of the
/// matching class when possible, otherwise as a message). A stack carried by
/// an [`Error::JsException`] becomes the error object's `stack` property, and
/// a name that is not a built-in class becomes its `name` property.
///
/// A `JsException` that `check_error` reported for the runtime's current last
/// exception is rethrown as that very value, so JavaScript sees the object
/// (or primitive) it threw, with its identity, class and properties.
pub(crate) fn throw_error_raw(rt: *mut HermesRt, err: &Error) {
    let rt_ref = unsafe { Runtime::borrow_raw(rt) };
    if matches!(err, Error::JsException { .. })
        && error::is_last_thrown(rt, err)
        && let Some(original) = rt_ref.last_exception()
    {
        let mut raw = original.into_raw();
        unsafe { hermes__Runtime__SetPendingErrorValue(rt, &mut raw) };
        return;
    }

    let (kind, message) = err.js_class_and_message();
    let created = match err {
        Error::JsException {
            stack: Some(stack), ..
        } => rt_ref.create_error_with_stack(kind, &message, stack),
        _ => rt_ref.create_error(kind, &message),
    };
    let created = created.and_then(|obj| {
        if let Error::JsException {
            name: Some(name), ..
        } = err
            && JsErrorKind::from_name(name).is_none()
        {
            obj.set("name", name.as_str())?;
        }
        Ok(obj)
    });
    match created {
        Ok(obj) => {
            let mut raw = Value::from(obj).into_raw();
            unsafe { hermes__Runtime__SetPendingErrorValue(rt, &mut raw) };
        }
        Err(_) => unsafe {
            error::discard_pending_error(rt);
            hermes__Runtime__SetPendingErrorMessage(rt, message.as_ptr(), message.len());
        },
    }
}

/// Turn a null handle into a panic carrying the engine's error. Used for
/// operations that can only fail on out-of-memory.
pub(crate) fn expect_handle(rt: &Runtime, pv: *mut c_void, what: &str) -> *mut c_void {
    if pv.is_null() {
        let err = match check_error(rt.raw) {
            Err(e) => e.to_string(),
            Ok(()) => "unknown error".to_string(),
        };
        panic!("rusty_hermes: {what} failed: {err}");
    }
    pv
}

/// Turn a null handle into the pending error.
pub(crate) fn handle_result(rt: &Runtime, pv: *mut c_void, what: &str) -> Result<*mut c_void> {
    if pv.is_null() {
        return Err(match check_error(rt.raw) {
            Err(e) => e,
            Ok(()) => Error::RuntimeError(format!("{what} failed")),
        });
    }
    Ok(pv)
}

/// Fail if two runtimes are not the same engine instance.
pub(crate) fn same_runtime(a: &Runtime, b: &Runtime) -> Result<()> {
    if std::ptr::eq(a.raw, b.raw) {
        Ok(())
    } else {
        Err(Error::WrongRuntime)
    }
}

/// The Hermes JavaScript runtime.
///
/// Owns the underlying engine instance. All JS values produced by this runtime
/// borrow it via the `'rt` lifetime, ensuring they cannot outlive it.
///
/// **Not `Send` or `Sync`** — Hermes is single-threaded. To interrupt a script
/// from another thread, use an [`InterruptHandle`].
pub struct Runtime {
    pub(crate) raw: *mut HermesRt,
    _not_send_sync: PhantomData<*mut ()>,
}

impl Runtime {
    fn from_raw_owned(raw: *mut HermesRt) -> Result<Self> {
        if raw.is_null() {
            // Why the engine refused, from the C++ exception it threw.
            let mut len = 0;
            let reason = unsafe {
                crate::error::take_c_string(hermes__Runtime__TakeCreateError(&mut len), len)
            };
            return Err(Error::RuntimeError(match reason {
                Some(reason) => format!("failed to create Hermes runtime: {reason}"),
                None => "failed to create Hermes runtime".into(),
            }));
        }
        let rt = Runtime {
            raw,
            _not_send_sync: PhantomData,
        };
        // Capture the intrinsics the crate's JavaScript helpers use before
        // any user code can replace them; the helpers themselves are compiled
        // on first use. Best effort: if this fails, the intrinsics are
        // captured on first use instead.
        let _ = helpers::install(&rt);
        Ok(rt)
    }

    /// Create a new Hermes runtime with default configuration.
    pub fn new() -> Result<Self> {
        Self::from_raw_owned(unsafe { hermes__Runtime__New() })
    }

    /// Create a new Hermes runtime with custom configuration.
    pub fn with_config(config: RuntimeConfig) -> Result<Self> {
        let mut raw = config.raw;
        if let Some(name) = &config.gc_name {
            raw.gc_name = name.as_ptr().cast();
            raw.gc_name_len = name.len();
        }
        if let Some(tripwire) = config.tripwire {
            // The binding owns the callback from here on, even on failure.
            raw.gc_tripwire_callback = Some(tripwire_trampoline);
            raw.gc_tripwire_user_data = Box::into_raw(tripwire).cast();
            raw.gc_tripwire_finalizer = Some(tripwire_finalizer);
        }
        Self::from_raw_owned(unsafe { hermes__Runtime__NewWithConfig(&raw) })
    }

    /// The underlying FFI handle.
    pub fn as_raw(&self) -> *mut HermesRt {
        self.raw
    }

    /// Evaluate a JavaScript string. Source URL defaults to `"<eval>"`.
    #[cfg(feature = "compiler")]
    pub fn eval(&self, code: &str) -> Result<Value<'_>> {
        self.eval_bytes(code.as_bytes(), "<eval>")
    }

    /// Evaluate a JavaScript string with a custom source URL (for stack traces).
    #[cfg(feature = "compiler")]
    pub fn eval_with_url(&self, code: &str, url: &str) -> Result<Value<'_>> {
        self.eval_bytes(code.as_bytes(), url)
    }

    /// Evaluate JavaScript source or Hermes bytecode from raw bytes.
    ///
    /// Hermes detects bytecode automatically (see
    /// [`is_hermes_bytecode`](Self::is_hermes_bytecode)). Without the
    /// `compiler` feature only bytecode runs: source is an error.
    pub fn eval_bytes(&self, code: &[u8], url: &str) -> Result<Value<'_>> {
        let raw = unsafe {
            hermes__Runtime__EvaluateJavaScript(
                self.raw,
                code.as_ptr(),
                code.len(),
                url.as_ptr().cast(),
                url.len(),
            )
        };
        deferred::drain(self.raw);
        check_error(self.raw)?;
        Ok(unsafe { Value::from_raw(self, raw) })
    }

    /// Get the global object.
    pub fn global(&self) -> Object<'_> {
        let pv = unsafe { hermes__Runtime__Global(self.raw) };
        Object {
            pv: expect_handle(self, pv, "global object"),
            rt: self,
        }
    }

    /// Drain the microtask queue. Returns `true` if fully drained.
    pub fn drain_microtasks(&self) -> Result<bool> {
        self.drain_microtasks_with_hint(-1)
    }

    /// Drain the microtask queue, asking the engine to run at most `max`
    /// microtasks (JSI's `drainMicrotasks(maxMicrotasksHint)`).
    ///
    /// Returns `true` if the queue is fully drained and `false` if there is
    /// more work to do, so a host can loop on it to implement a bounded
    /// microtask checkpoint.
    ///
    /// `max` is only a hint, and **Hermes currently ignores it**: every call
    /// runs the queue until it is empty, including microtasks queued while
    /// draining, and then returns `true`. This method therefore behaves
    /// exactly like [`drain_microtasks`](Self::drain_microtasks) today; it
    /// exists for JSI parity and will start to bound execution if Hermes
    /// implements the hint. Do not rely on it to interrupt a microtask loop
    /// that never ends; use [`watch_time_limit`](Self::watch_time_limit) or an
    /// [`InterruptHandle`] for that.
    ///
    /// Draining stops early only when a microtask throws: the error is
    /// returned, the throwing microtask is discarded and the rest stay queued
    /// for the next call.
    ///
    /// Values above `i32::MAX` are clamped to `i32::MAX`, because the hint is
    /// a C `int` and negative values mean "unbounded".
    pub fn drain_microtasks_bounded(&self, max: u32) -> Result<bool> {
        self.drain_microtasks_with_hint(i32::try_from(max).unwrap_or(i32::MAX))
    }

    fn drain_microtasks_with_hint(&self, max_hint: i32) -> Result<bool> {
        let rc = unsafe { hermes__Runtime__DrainMicrotasks(self.raw, max_hint) };
        deferred::drain(self.raw);
        check_error(self.raw)?;
        Ok(rc == 1)
    }

    /// Parse a JSON string into a JS value.
    pub fn create_value_from_json(&self, json: &str) -> Result<Value<'_>> {
        let raw = unsafe {
            hermes__Runtime__CreateValueFromJsonUtf8(self.raw, json.as_ptr(), json.len())
        };
        check_error(self.raw)?;
        Ok(unsafe { Value::from_raw(self, raw) })
    }

    /// Evaluate JavaScript with an associated source map.
    #[cfg(feature = "compiler")]
    pub fn eval_with_source_map(
        &self,
        code: &str,
        source_map: &[u8],
        url: &str,
    ) -> Result<Value<'_>> {
        let raw = unsafe {
            hermes__Runtime__EvaluateJavaScriptWithSourceMap(
                self.raw,
                code.as_ptr(),
                code.len(),
                source_map.as_ptr(),
                source_map.len(),
                url.as_ptr().cast(),
                url.len(),
            )
        };
        deferred::drain(self.raw);
        check_error(self.raw)?;
        Ok(unsafe { Value::from_raw(self, raw) })
    }

    /// Pre-compile JavaScript for later evaluation.
    #[cfg(feature = "compiler")]
    pub fn prepare_javascript(&self, code: &str, url: &str) -> Result<PreparedJavaScript> {
        self.prepare_javascript_bytes(code.as_bytes(), url)
    }

    /// Prepare JavaScript source or Hermes bytecode from raw bytes for later
    /// evaluation.
    ///
    /// Hermes detects bytecode automatically (see
    /// [`is_hermes_bytecode`](Self::is_hermes_bytecode)). Source is compiled
    /// here (without the `compiler` feature, source is an error); bytecode is kept as is, after the same check as
    /// [`bytecode_sanity_check`](Self::bytecode_sanity_check), so a buffer of
    /// the wrong bytecode version or a truncated one is an error. That check
    /// covers the file header only: like [`eval_bytes`](Self::eval_bytes),
    /// this trusts the rest of a bytecode file, so only pass bytecode from a
    /// trusted compiler.
    ///
    /// `code` is copied, so it needs no particular alignment and does not
    /// have to outlive the call. The result can be evaluated any number of
    /// times, on this runtime or on another one.
    pub fn prepare_javascript_bytes(&self, code: &[u8], url: &str) -> Result<PreparedJavaScript> {
        let raw = unsafe {
            hermes__Runtime__PrepareJavaScript(
                self.raw,
                code.as_ptr(),
                code.len(),
                url.as_ptr().cast(),
                url.len(),
            )
        };
        check_error(self.raw)?;
        if raw.is_null() {
            return Err(Error::RuntimeError("failed to prepare JavaScript".into()));
        }
        Ok(PreparedJavaScript { raw })
    }

    /// Evaluate a previously prepared script.
    pub fn evaluate_prepared_javascript(&self, prepared: &PreparedJavaScript) -> Result<Value<'_>> {
        let raw = unsafe { hermes__Runtime__EvaluatePreparedJavaScript(self.raw, prepared.raw) };
        deferred::drain(self.raw);
        check_error(self.raw)?;
        Ok(unsafe { Value::from_raw(self, raw) })
    }

    /// Get a description of this runtime (e.g. "HermesRuntime").
    pub fn description(&self) -> String {
        string::read_utf8_lossy(self.raw, |len| unsafe {
            hermes__Runtime__DescriptionAlloc(self.raw, len)
        })
    }

    /// Check if this runtime supports debugging/inspection.
    pub fn is_inspectable(&self) -> bool {
        crate::error::clear_pending(self.raw, unsafe {
            hermes__Runtime__IsInspectable(self.raw)
        })
    }

    /// Set an execution time limit. After `timeout_ms` milliseconds,
    /// the runtime will throw a timeout error.
    ///
    /// On WASI there are no threads for the engine's monitor, so the limit is
    /// checked cooperatively while JavaScript runs, against the monotonic
    /// clock. One limit is active per process there: the runtime that called
    /// this method last owns it.
    pub fn watch_time_limit(&self, timeout_ms: u32) {
        unsafe { hermes__Runtime__WatchTimeLimit(self.raw, timeout_ms) }
        unsafe { error::discard_pending_error(self.raw) };
    }

    /// Remove the execution time limit.
    pub fn unwatch_time_limit(&self) {
        unsafe { hermes__Runtime__UnwatchTimeLimit(self.raw) }
        unsafe { error::discard_pending_error(self.raw) };
    }

    /// Create a thread-safe handle that can interrupt JavaScript running on
    /// this runtime from another thread.
    pub fn interrupt_handle(&self) -> InterruptHandle {
        InterruptHandle {
            raw: unsafe { hermes__Runtime__CreateInterruptHandle(self.raw) },
        }
    }

    /// Queue a microtask (function) for later execution via [`drain_microtasks`](Self::drain_microtasks).
    pub fn queue_microtask(&self, func: &Function<'_>) -> Result<()> {
        same_runtime(self, func.rt)?;
        let ok = unsafe { hermes__Runtime__QueueMicrotask(self.raw, func.pv) };
        crate::error::check_ok(self.raw, ok, "queue_microtask")?;
        Ok(())
    }

    /// Bytecode page-access ("IO tracking") information as a JSON array with
    /// one entry per tracked bytecode file.
    ///
    /// Tracking is requested with [`RuntimeConfigBuilder::track_io`], but
    /// the open-source engine built by this crate has no page-access
    /// tracker, so the array is always empty (`[]`).
    pub fn io_tracking_info_json(&self) -> Result<String> {
        string::read_utf8(self.raw, "IO tracking info", |len| unsafe {
            hermes__Runtime__GetIOTrackingInfoJSONAlloc(self.raw, len)
        })
    }

    /// Find the object that [`Object::unique_id`] returned `id` for.
    ///
    /// Returns `None` if no live object has that ID: it was never assigned,
    /// the object has been garbage collected, or it belongs to something
    /// that is not an object (a string, symbol or BigInt).
    ///
    /// This is much slower than `unique_id` and makes the engine keep a
    /// reverse map, so it is meant for tooling rather than hot paths.
    pub fn object_for_id(&self, id: u64) -> Option<Object<'_>> {
        let pv = unsafe { hermes__Runtime__GetObjectForID(self.raw, id) };
        if pv.is_null() {
            unsafe { error::discard_pending_error(self.raw) };
            return None;
        }
        Some(Object { pv, rt: self })
    }

    /// Load a bytecode segment (for split bundles).
    pub fn load_segment(&self, data: &[u8], context: &Value<'_>) -> Result<()> {
        same_runtime(self, context.rt)?;
        let ok = unsafe {
            hermes__Runtime__LoadSegment(self.raw, data.as_ptr(), data.len(), &context.raw)
        };
        crate::error::check_ok(self.raw, ok, "load_segment")?;
        Ok(())
    }

    /// Create an error object of the given kind, like `new TypeError(message)`.
    pub fn create_error(&self, kind: JsErrorKind, message: &str) -> Result<Object<'_>> {
        let msg = JsString::new(self, message)?;
        let pv = unsafe { hermes__Runtime__CreateError(self.raw, kind.to_raw(), msg.pv) };
        Ok(Object {
            pv: handle_result(self, pv, "create_error")?,
            rt: self,
        })
    }

    /// Create an error object of the given kind whose `stack` property is
    /// `stack` instead of a trace captured here, like JSI's
    /// `JSError(rt, message, stack)`. Use it to rethrow an error captured
    /// elsewhere (another runtime, a worker) with its original trace.
    pub fn create_error_with_stack(
        &self,
        kind: JsErrorKind,
        message: &str,
        stack: &str,
    ) -> Result<Object<'_>> {
        let err = self.create_error(kind, message)?;
        err.set("stack", stack)?;
        Ok(err)
    }

    /// Reset the timezone cache (e.g. after system timezone change).
    pub fn reset_timezone_cache(&self) {
        unsafe { hermes__Runtime__ResetTimezoneCache(self.raw) }
        unsafe { error::discard_pending_error(self.raw) };
    }

    // -- exceptions -------------------------------------------------------------

    /// Take the value most recently thrown by JavaScript (the one behind the
    /// last [`Error::JsException`]), if it has not been taken yet.
    pub fn take_last_exception(&self) -> Option<Value<'_>> {
        let mut raw = value::UNDEFINED;
        if unsafe { hermes__Runtime__TakeLastException(self.raw, &mut raw) } {
            Some(unsafe { Value::from_raw(self, raw) })
        } else {
            None
        }
    }

    /// Borrow a copy of the value most recently thrown by JavaScript, leaving
    /// it in place.
    pub fn last_exception(&self) -> Option<Value<'_>> {
        let value = self.take_last_exception()?;
        let copy = value.duplicate();
        let mut raw = value.into_raw();
        unsafe { hermes__Runtime__SetLastException(self.raw, &mut raw) };
        copy.ok()
    }

    // -- GC -----------------------------------------------------------------------

    /// Run a full garbage collection. `cause` is recorded in GC stats.
    pub fn collect_garbage(&self, cause: &str) -> Result<()> {
        let ok = unsafe {
            hermes__Runtime__CollectGarbage(self.raw, cause.as_ptr().cast(), cause.len())
        };
        // Drop what the collector's thread could not drop itself.
        deferred::drain(self.raw);
        crate::error::check_ok(self.raw, ok, "collect_garbage")?;
        Ok(())
    }

    /// Heap statistics such as `hermes_allocatedBytes` and `hermes_heapSize`.
    /// `include_expensive` adds statistics that require a heap walk.
    pub fn heap_info(&self, include_expensive: bool) -> Result<HashMap<String, i64>> {
        unsafe extern "C" fn collect(
            key: *const std::os::raw::c_char,
            key_len: usize,
            value: i64,
            user_data: *mut c_void,
        ) {
            // Must not unwind into the engine.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let map = unsafe { &mut *(user_data as *mut HashMap<String, i64>) };
                let bytes = unsafe { std::slice::from_raw_parts(key.cast::<u8>(), key_len) };
                map.insert(String::from_utf8_lossy(bytes).into_owned(), value);
            }));
        }
        let mut map = HashMap::new();
        let ok = unsafe {
            hermes__Runtime__GetHeapInfo(
                self.raw,
                include_expensive,
                collect,
                &mut map as *mut HashMap<String, i64> as *mut c_void,
            )
        };
        crate::error::check_ok(self.raw, ok, "heap_info")?;
        Ok(map)
    }

    /// Write a heap snapshot (Chrome `.heapsnapshot` format) to `path`.
    ///
    /// Requires the `memory-instrumentation` feature; fails without it. See
    /// also [`create_heap_snapshot_with_options`](Self::create_heap_snapshot_with_options)
    /// and [`write_heap_snapshot`](Self::write_heap_snapshot).
    pub fn create_heap_snapshot(&self, path: &str) -> Result<()> {
        self.create_heap_snapshot_with_options(path, HeapSnapshotOptions::default())
    }

    // -- static helpers -----------------------------------------------------------

    /// Set a global fatal error handler.
    ///
    /// # Safety
    /// The handler function pointer must remain valid for the lifetime of the process.
    pub unsafe fn set_fatal_handler(handler: HermesFatalHandler) {
        unsafe { hermes__SetFatalHandler(Some(handler)) }
    }

    /// Create a temporary non-owning reference to the runtime from a raw pointer.
    ///
    /// The returned `Runtime` is wrapped in `ManuallyDrop` so `Drop` is never
    /// called (avoiding a double-free of the underlying C++ object).
    ///
    /// # Safety
    /// `ptr` must be a valid `HermesRt` pointer that outlives the returned value.
    pub unsafe fn borrow_raw(ptr: *mut HermesRt) -> std::mem::ManuallyDrop<Runtime> {
        std::mem::ManuallyDrop::new(Runtime {
            raw: ptr,
            _not_send_sync: PhantomData,
        })
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { hermes__Runtime__Delete(self.raw) }
        // Every finalizer has run; drop what was left for this thread.
        deferred::retire(self.raw);
        error::forget_runtime(self.raw);
    }
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Runtime({:?})", self.raw)
    }
}

/// A thread-safe handle that can interrupt JavaScript running on a
/// [`Runtime`] from another thread. Triggering after the runtime was dropped
/// is a harmless no-op.
///
/// ```rust,no_run
/// use rusty_hermes::Runtime;
///
/// let rt = Runtime::new().unwrap();
/// let handle = rt.interrupt_handle();
/// std::thread::spawn(move || {
///     std::thread::sleep(std::time::Duration::from_millis(100));
///     handle.trigger_timeout();
/// });
/// assert!(rt.eval("while (true) {}").is_err());
/// ```
pub struct InterruptHandle {
    raw: *mut HermesInterruptHandle,
}

// The C side guards the runtime pointer with a mutex and clears it when the
// runtime is destroyed, so the handle is safe to use from any thread.
unsafe impl Send for InterruptHandle {}
unsafe impl Sync for InterruptHandle {}

impl InterruptHandle {
    /// Ask the runtime to throw a timeout error at the next safe point.
    /// Returns `false` if the runtime no longer exists.
    pub fn trigger_timeout(&self) -> bool {
        unsafe { hermes__InterruptHandle__TriggerTimeout(self.raw) }
    }
}

impl Drop for InterruptHandle {
    fn drop(&mut self) {
        unsafe { hermes__InterruptHandle__Delete(self.raw) }
    }
}

impl std::fmt::Debug for InterruptHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "InterruptHandle({:?})", self.raw)
    }
}
