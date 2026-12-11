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
mod convert;
mod error;
mod event_loop;
mod function;
mod object;
mod persistent;
mod prepared_js;
mod promise;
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
pub use convert::{FromJs, IntoJs};
pub use error::{Error, JsErrorKind, Result};
pub use event_loop::{EventLoopControl, Task};
pub use function::{Function, HostFn};
pub use object::{HostObject, Object};
pub use persistent::Persistent;
pub use prepared_js::PreparedJavaScript;
pub use promise::PromiseRejectionTracker;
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

use crate::error::check_error;

// =============================================================================
// Internals used by generated code — not part of the public API.
// =============================================================================

#[doc(hidden)]
pub mod __private {
    use std::any::Any;

    pub use libhermes_sys::{HermesRt, HermesValue};

    pub use crate::function::{FromJsArg, IntoJsRet};
    use crate::{Error, Function, Result, Runtime};
    use libhermes_sys::HermesHostFunctionCallback;

    /// Return an undefined `HermesValue` (used as default for missing args).
    pub fn undefined_value() -> HermesValue {
        crate::value::UNDEFINED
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
        undefined_value()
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
/// an [`Error::JsException`] becomes the error object's `stack` property.
pub(crate) fn throw_error_raw(rt: *mut HermesRt, err: &Error) {
    let (kind, message) = err.js_class_and_message();
    let rt_ref = unsafe { Runtime::borrow_raw(rt) };
    let created = match err {
        Error::JsException {
            stack: Some(stack), ..
        } => rt_ref.create_error_with_stack(kind, &message, stack),
        _ => rt_ref.create_error(kind, &message),
    };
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
        Err(Error::RuntimeError(
            "value belongs to a different runtime".into(),
        ))
    }
}

/// Configuration options for creating a Hermes runtime.
///
/// Use the builder pattern to customize the runtime. Defaults are read from
/// the engine, so [`RuntimeConfig::default`] matches [`Runtime::new`].
///
/// ```rust,no_run
/// use rusty_hermes::{Runtime, RuntimeConfig};
///
/// let config = RuntimeConfig::builder()
///     .enable_eval(false)
///     .max_heap_size(64 << 20)
///     .build();
/// let rt = Runtime::with_config(config).unwrap();
/// ```
pub struct RuntimeConfig {
    raw: HermesRuntimeConfig,
    gc_name: Option<String>,
}

impl RuntimeConfig {
    /// Create a builder with the engine's defaults.
    pub fn builder() -> RuntimeConfigBuilder {
        let mut raw = std::mem::MaybeUninit::<HermesRuntimeConfig>::uninit();
        unsafe { hermes__RuntimeConfig__Default(raw.as_mut_ptr()) };
        RuntimeConfigBuilder(RuntimeConfig {
            raw: unsafe { raw.assume_init() },
            gc_name: None,
        })
    }
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self::builder().build()
    }
}

/// Builder for [`RuntimeConfig`].
pub struct RuntimeConfigBuilder(RuntimeConfig);

impl RuntimeConfigBuilder {
    /// Allow `eval()` and the `Function()` constructor. Default: `true`.
    pub fn enable_eval(mut self, v: bool) -> Self {
        self.0.raw.enable_eval = v;
        self
    }

    /// Enable ES6 Proxy support. Default: `true`.
    pub fn es6_proxy(mut self, v: bool) -> Self {
        self.0.raw.es6_proxy = v;
        self
    }

    /// Enable ECMA-402 Intl APIs. Default: `true`.
    ///
    /// Only effective when the engine was built with Intl support (the
    /// `intl` cargo feature, Apple platforms only); otherwise no `Intl`
    /// object exists regardless of this flag.
    pub fn intl(mut self, v: bool) -> Self {
        self.0.raw.intl = v;
        self
    }

    /// Enable generator support. Default: `true`.
    pub fn enable_generator(mut self, v: bool) -> Self {
        self.0.raw.enable_generator = v;
        self
    }

    /// Enable ES6 block scoping semantics. Default: `false`.
    pub fn enable_block_scoping(mut self, v: bool) -> Self {
        self.0.raw.enable_block_scoping = v;
        self
    }

    /// Enable the `HermesInternal` object. Default: `true`.
    pub fn enable_hermes_internal(mut self, v: bool) -> Self {
        self.0.raw.enable_hermes_internal = v;
        self
    }

    /// Enable HermesInternal test methods. Default: `false`.
    pub fn enable_hermes_internal_test_methods(mut self, v: bool) -> Self {
        self.0.raw.enable_hermes_internal_test_methods = v;
        self
    }

    /// Maximum number of registers. Default: `131072` (128K).
    pub fn max_num_registers(mut self, v: u32) -> Self {
        self.0.raw.max_num_registers = v;
        self
    }

    /// Enable JIT compilation. Default: `false`.
    pub fn enable_jit(mut self, v: bool) -> Self {
        self.0.raw.enable_jit = v;
        self
    }

    /// Force JIT compilation on all functions. Default: `false`.
    pub fn force_jit(mut self, v: bool) -> Self {
        self.0.raw.force_jit = v;
        self
    }

    /// JIT compilation threshold (number of calls before JIT'ing). Default: `32`.
    pub fn jit_threshold(mut self, v: u32) -> Self {
        self.0.raw.jit_threshold = v;
        self
    }

    /// JIT memory limit in bytes. Default: `33554432` (32 MiB).
    pub fn jit_memory_limit(mut self, v: u32) -> Self {
        self.0.raw.jit_memory_limit = v;
        self
    }

    /// Enable async generators in eval. Default: `false`.
    pub fn enable_async_generators(mut self, v: bool) -> Self {
        self.0.raw.enable_async_generators = v;
        self
    }

    /// Eagerly read bytecode into page cache (0-100). Default: `0`.
    pub fn bytecode_warmup_percent(mut self, v: u32) -> Self {
        self.0.raw.bytecode_warmup_percent = v;
        self
    }

    /// Randomize stack placement, etc. Default: `false`.
    pub fn randomize_memory_layout(mut self, v: bool) -> Self {
        self.0.raw.randomize_memory_layout = v;
        self
    }

    /// Schedule garbage collection for idle time through the runtime's
    /// [`EventLoopControl`]. Has no effect until one is installed with
    /// [`Runtime::set_event_loop_control`]. Default: `false`.
    pub fn idle_time_gc(mut self, v: bool) -> Self {
        self.0.raw.idle_time_gc = v;
        self
    }

    /// Initial JS heap size in bytes. Default: the engine default (32 MiB).
    pub fn init_heap_size(mut self, bytes: usize) -> Self {
        self.0.raw.gc_init_heap_size = bytes;
        self
    }

    /// Maximum JS heap size in bytes. Allocation beyond it fails with an
    /// out-of-memory error. Default: the engine default (3 GiB).
    pub fn max_heap_size(mut self, bytes: usize) -> Self {
        self.0.raw.gc_max_heap_size = bytes;
        self
    }

    /// A name for the GC, used in heap snapshots and stats.
    pub fn gc_name(mut self, name: &str) -> Self {
        self.0.gc_name = Some(name.to_string());
        self
    }

    /// Record GC statistics (see [`Runtime::heap_info`]). Default: `false`.
    pub fn record_gc_stats(mut self, v: bool) -> Self {
        self.0.raw.gc_should_record_stats = v;
        self
    }

    /// Build the configuration.
    pub fn build(self) -> RuntimeConfig {
        self.0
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
            return Err(Error::RuntimeError(
                "failed to create Hermes runtime".into(),
            ));
        }
        Ok(Runtime {
            raw,
            _not_send_sync: PhantomData,
        })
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
        Self::from_raw_owned(unsafe { hermes__Runtime__NewWithConfig(&raw) })
    }

    /// The underlying FFI handle.
    pub fn as_raw(&self) -> *mut HermesRt {
        self.raw
    }

    /// Evaluate a JavaScript string. Source URL defaults to `"<eval>"`.
    pub fn eval(&self, code: &str) -> Result<Value<'_>> {
        self.eval_bytes(code.as_bytes(), "<eval>")
    }

    /// Evaluate a JavaScript string with a custom source URL (for stack traces).
    pub fn eval_with_url(&self, code: &str, url: &str) -> Result<Value<'_>> {
        self.eval_bytes(code.as_bytes(), url)
    }

    /// Evaluate JavaScript source or Hermes bytecode from raw bytes.
    ///
    /// Hermes detects bytecode automatically (see
    /// [`is_hermes_bytecode`](Self::is_hermes_bytecode)).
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
        check_error(self.raw)?;
        Ok(unsafe { Value::from_raw(self, raw) })
    }

    /// Pre-compile JavaScript for later evaluation.
    pub fn prepare_javascript(&self, code: &str, url: &str) -> Result<PreparedJavaScript> {
        self.prepare_javascript_bytes(code.as_bytes(), url)
    }

    /// Prepare JavaScript source or Hermes bytecode from raw bytes for later
    /// evaluation.
    ///
    /// Hermes detects bytecode automatically (see
    /// [`is_hermes_bytecode`](Self::is_hermes_bytecode)). Source is compiled
    /// here; bytecode is kept as is, after the same check as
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
        unsafe { hermes__Runtime__IsInspectable(self.raw) }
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
        if !ok {
            check_error(self.raw)?;
        }
        Ok(())
    }

    /// Register this runtime for sampling profiler data collection.
    pub fn register_for_profiling(&self) {
        unsafe { hermes__Runtime__RegisterForProfiling(self.raw) }
        unsafe { error::discard_pending_error(self.raw) };
    }

    /// Unregister this runtime from sampling profiler data collection.
    pub fn unregister_for_profiling(&self) {
        unsafe { hermes__Runtime__UnregisterForProfiling(self.raw) }
        unsafe { error::discard_pending_error(self.raw) };
    }

    /// Load a bytecode segment (for split bundles).
    pub fn load_segment(&self, data: &[u8], context: &Value<'_>) -> Result<()> {
        same_runtime(self, context.rt)?;
        let ok = unsafe {
            hermes__Runtime__LoadSegment(self.raw, data.as_ptr(), data.len(), &context.raw)
        };
        if !ok {
            check_error(self.raw)?;
        }
        Ok(())
    }

    /// Create an error object of the given kind, like `new TypeError(message)`.
    pub fn create_error(&self, kind: JsErrorKind, message: &str) -> Result<Object<'_>> {
        let msg = JsString::new(self, message);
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
        Some(copy)
    }

    // -- GC -----------------------------------------------------------------------

    /// Run a full garbage collection. `cause` is recorded in GC stats.
    pub fn collect_garbage(&self, cause: &str) -> Result<()> {
        let ok = unsafe {
            hermes__Runtime__CollectGarbage(self.raw, cause.as_ptr().cast(), cause.len())
        };
        if !ok {
            check_error(self.raw)?;
        }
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
            let map = unsafe { &mut *(user_data as *mut HashMap<String, i64>) };
            let bytes = unsafe { std::slice::from_raw_parts(key.cast::<u8>(), key_len) };
            map.insert(String::from_utf8_lossy(bytes).into_owned(), value);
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
        if !ok {
            check_error(self.raw)?;
        }
        Ok(map)
    }

    /// Write a heap snapshot (Chrome `.heapsnapshot` format) to `path`.
    pub fn create_heap_snapshot(&self, path: &str) -> Result<()> {
        let ok = unsafe {
            hermes__Runtime__CreateSnapshotToFile(self.raw, path.as_ptr().cast(), path.len())
        };
        if !ok {
            check_error(self.raw)?;
        }
        Ok(())
    }

    // -- static helpers -----------------------------------------------------------

    /// Check if bytecode is valid Hermes bytecode.
    pub fn is_hermes_bytecode(data: &[u8]) -> bool {
        unsafe { hermes__IsHermesBytecode(data.as_ptr(), data.len()) }
    }

    /// Get the Hermes bytecode version.
    pub fn bytecode_version() -> u32 {
        unsafe { hermes__GetBytecodeVersion() }
    }

    /// Perform a sanity check on Hermes bytecode.
    pub fn bytecode_sanity_check(data: &[u8]) -> bool {
        unsafe { hermes__HermesBytecodeSanityCheck(data.as_ptr(), data.len()) }
    }

    /// Perform a sanity check on Hermes bytecode, reporting why it failed.
    ///
    /// Like [`bytecode_sanity_check`](Self::bytecode_sanity_check), but the
    /// error carries the engine's explanation, such as a wrong bytecode
    /// version or a truncated buffer. Hermes only accepts a buffer aligned
    /// to 4 bytes and reports any other as misaligned.
    pub fn bytecode_sanity_check_detailed(data: &[u8]) -> std::result::Result<(), String> {
        let mut msg: *mut std::os::raw::c_char = std::ptr::null_mut();
        if unsafe { hermes__HermesBytecodeSanityCheckMsg(data.as_ptr(), data.len(), &mut msg) } {
            return Ok(());
        }
        let mut text = String::new();
        if !msg.is_null() {
            // SAFETY: a non-null `msg` is a NUL-terminated string allocated
            // by the binding, which this call owns and frees exactly once.
            unsafe {
                text = std::ffi::CStr::from_ptr(msg).to_string_lossy().into_owned();
                hermes__Free(msg.cast());
            }
        }
        if text.is_empty() {
            text = "bytecode failed the sanity check".into();
        }
        Err(text)
    }

    /// Prefetch Hermes bytecode into the page cache. Does nothing if `data`
    /// is not Hermes bytecode.
    pub fn prefetch_bytecode(data: &[u8]) {
        if !Self::is_hermes_bytecode(data) {
            return;
        }
        unsafe { hermes__PrefetchHermesBytecode(data.as_ptr(), data.len()) }
    }

    /// Enable the sampling profiler globally.
    ///
    /// Fails if the engine was built without the profiler, as on WebAssembly.
    pub fn enable_sampling_profiler() -> Result<()> {
        Self::enable_sampling_profiler_with_rate(100.0)
    }

    /// Enable the sampling profiler globally, sampling at a mean of `hz`
    /// samples per second.
    ///
    /// [`enable_sampling_profiler`](Self::enable_sampling_profiler) uses
    /// 100 Hz. The call is ignored, and still succeeds, while the profiler
    /// is already enabled: disable it first to change the rate. The
    /// achievable rate is bounded by the platform's timer resolution.
    ///
    /// Fails if `hz` is not a finite positive number whose period `1 / hz`
    /// is also finite, because Hermes does not validate the rate, or if the
    /// engine was built without the profiler, as on WebAssembly.
    pub fn enable_sampling_profiler_with_rate(hz: f64) -> Result<()> {
        if !(hz.is_finite() && hz > 0.0 && (1.0 / hz).is_finite()) {
            return Err(Error::RuntimeError(format!(
                "sampling profiler rate must be finite and positive, got {hz}"
            )));
        }
        if unsafe { hermes__EnableSamplingProfilerHz(hz) } {
            Ok(())
        } else {
            Err(Error::RuntimeError(
                "Hermes was built without the sampling profiler".into(),
            ))
        }
    }

    /// Disable the sampling profiler globally.
    pub fn disable_sampling_profiler() {
        unsafe { hermes__DisableSamplingProfiler() }
    }

    /// Dump the sampled profiler trace to a file.
    pub fn dump_sampled_trace_to_file(filename: &str) -> Result<()> {
        let c_str = std::ffi::CString::new(filename)
            .map_err(|_| Error::RuntimeError("filename contains a NUL byte".into()))?;
        if unsafe { hermes__DumpSampledTraceToFile(c_str.as_ptr()) } {
            Ok(())
        } else {
            Err(Error::RuntimeError(format!(
                "failed to write the sampled trace to {filename}"
            )))
        }
    }

    /// Set a global fatal error handler.
    ///
    /// # Safety
    /// The handler function pointer must remain valid for the lifetime of the process.
    pub unsafe fn set_fatal_handler(handler: HermesFatalHandler) {
        unsafe { hermes__SetFatalHandler(Some(handler)) }
    }

    /// Get the bytecode epilogue from a Hermes bytecode blob.
    /// Returns `None` if `data` is not Hermes bytecode or has no epilogue.
    pub fn get_bytecode_epilogue(data: &[u8]) -> Option<&[u8]> {
        // The engine reads the file header without validating it.
        if !Self::is_hermes_bytecode(data) {
            return None;
        }
        let mut epilogue_len: usize = 0;
        let ptr =
            unsafe { hermes__GetBytecodeEpilogue(data.as_ptr(), data.len(), &mut epilogue_len) };
        if ptr.is_null() || epilogue_len == 0 {
            return None;
        }
        // Only trust an epilogue that lies inside `data`.
        let start = data.as_ptr() as usize;
        let begin = ptr as usize;
        let end = begin.checked_add(epilogue_len)?;
        if begin < start || end > start + data.len() {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts(ptr, epilogue_len) })
    }

    /// Check if the code coverage profiler is enabled.
    pub fn is_code_coverage_profiler_enabled() -> bool {
        unsafe { hermes__IsCodeCoverageProfilerEnabled() }
    }

    /// Enable the code coverage profiler.
    pub fn enable_code_coverage_profiler() {
        unsafe { hermes__EnableCodeCoverageProfiler() }
    }

    /// Disable the code coverage profiler.
    pub fn disable_code_coverage_profiler() {
        unsafe { hermes__DisableCodeCoverageProfiler() }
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
