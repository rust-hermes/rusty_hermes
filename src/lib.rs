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
mod callback;
mod code_coverage;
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
    tripwire: Option<Box<TripwireFn>>,
}

impl RuntimeConfig {
    /// Create a builder with the engine's defaults.
    pub fn builder() -> RuntimeConfigBuilder {
        let mut raw = std::mem::MaybeUninit::<HermesRuntimeConfig>::uninit();
        unsafe { hermes__RuntimeConfig__Default(raw.as_mut_ptr()) };
        RuntimeConfigBuilder(RuntimeConfig {
            raw: unsafe { raw.assume_init() },
            gc_name: None,
            tripwire: None,
        })
    }

    /// Hermes's hardened configuration (`hardenedHermesRuntimeConfig()`), a
    /// starting point for running untrusted JavaScript.
    ///
    /// The values come from the engine, so they follow upstream. At the
    /// pinned Hermes version it turns off `eval()` / `Function()` and
    /// `Proxy` / `Reflect`, cuts `HermesInternal` down to the few methods
    /// the engine itself needs, and turns on memory layout randomization.
    /// Re-enable what you need with [`into_builder`](Self::into_builder):
    ///
    /// ```rust,no_run
    /// use rusty_hermes::{Runtime, RuntimeConfig};
    ///
    /// let config = RuntimeConfig::hardened()
    ///     .into_builder()
    ///     .es6_proxy(true)
    ///     .max_heap_size(64 << 20)
    ///     .build();
    /// let rt = Runtime::with_config(config).unwrap();
    /// ```
    pub fn hardened() -> RuntimeConfig {
        let mut raw = std::mem::MaybeUninit::<HermesRuntimeConfig>::uninit();
        unsafe { hermes__RuntimeConfig__Hardened(raw.as_mut_ptr()) };
        RuntimeConfig {
            raw: unsafe { raw.assume_init() },
            gc_name: None,
            tripwire: None,
        }
    }

    /// Turn this configuration back into a builder to adjust it further.
    pub fn into_builder(self) -> RuntimeConfigBuilder {
        RuntimeConfigBuilder(self)
    }
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self::builder().build()
    }
}

/// How source code is compiled to bytecode (mirrors Hermes's
/// `CompilationMode`). See [`RuntimeConfigBuilder::compilation_mode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CompilationMode {
    /// Compile small sources eagerly and large ones lazily, function by
    /// function, as they are first called. The engine default.
    #[default]
    Smart,
    /// Compile everything up front.
    ForceEager,
    /// Compile every function lazily, whatever the size of the source.
    ForceLazy,
}

/// How aggressively the GC returns unused memory to the OS (mirrors Hermes's
/// `ReleaseUnused`). See [`RuntimeConfigBuilder::release_unused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReleaseUnused {
    /// Do not release unused memory.
    None,
    /// Release unused old-generation memory on full collections. The engine
    /// default.
    #[default]
    Old,
    /// Also release young-generation memory, on full collections only.
    YoungOnFull,
    /// Also release young-generation memory on young-generation collections.
    YoungAlways,
}

/// Passed to a GC tripwire callback when it fires. See
/// [`RuntimeConfigBuilder::gc_tripwire`].
pub struct TripwireContext<'a> {
    raw: *mut HermesGCTripwireContext,
    _marker: PhantomData<&'a mut ()>,
}

impl TripwireContext<'_> {
    /// Write a heap snapshot (Chrome `.heapsnapshot` format) to `path`.
    ///
    /// Fails unless the engine was built with memory instrumentation (the
    /// `memory-instrumentation` cargo feature). No collection is run first,
    /// but the tripwire fires just after one.
    pub fn create_snapshot_to_file(&self, path: &str) -> Result<()> {
        let code = unsafe {
            hermes__GCTripwireContext__CreateSnapshotToFile(
                self.raw,
                path.as_ptr().cast(),
                path.len(),
            )
        };
        if code == 0 {
            Ok(())
        } else {
            Err(Error::io(
                format_args!("failed to write a heap snapshot to {path}"),
                &std::io::Error::from_raw_os_error(code),
            ))
        }
    }
}

impl std::fmt::Debug for TripwireContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TripwireContext({:?})", self.raw)
    }
}

type TripwireFn = Box<dyn FnMut(&TripwireContext<'_>) + Send>;

unsafe extern "C" fn tripwire_trampoline(
    ctx: *mut HermesGCTripwireContext,
    user_data: *mut c_void,
) {
    let callback = unsafe { &mut *(user_data as *mut TripwireFn) };
    let ctx = TripwireContext {
        raw: ctx,
        _marker: PhantomData,
    };
    // This runs in the middle of a collection, where no JS error can be
    // raised, so a panic is contained and dropped instead of unwinding into
    // the engine.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(&ctx)));
}

unsafe extern "C" fn tripwire_finalizer(user_data: *mut c_void) {
    drop(unsafe { Box::from_raw(user_data as *mut TripwireFn) });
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

    /// Emit async break checks into code compiled from source. Default:
    /// `true`.
    ///
    /// Despite the upstream name (`AsyncBreakCheckInEval`), this covers all
    /// source the runtime compiles: [`Runtime::eval`],
    /// [`Runtime::prepare_javascript`] and JS `eval()` / `Function()`. The
    /// checks are the only points where [`Runtime::watch_time_limit`] and
    /// [`InterruptHandle::trigger_timeout`] can stop running code, so with
    /// `false` neither can interrupt code compiled from source (a
    /// `while (true) {}` then runs forever). Precompiled bytecode is not
    /// affected either way: it is interruptible only if it was compiled with
    /// the checks (`hermesc -emit-async-break-check`).
    ///
    /// On WASI the time limit is polled from the same checks, so the same
    /// coupling applies there.
    pub fn async_break_check_in_eval(mut self, v: bool) -> Self {
        self.0.raw.async_break_check_in_eval = v;
        self
    }

    /// Run the optimizer on code compiled by JS `eval()` and `Function()`.
    /// Default: `false`.
    pub fn optimized_eval(mut self, v: bool) -> Self {
        self.0.raw.optimized_eval = v;
        self
    }

    /// Verify the IR generated for JS `eval()` and `Function()`. A compiler
    /// debugging aid. Default: `false`.
    pub fn verify_eval_ir(mut self, v: bool) -> Self {
        self.0.raw.verify_eval_ir = v;
        self
    }

    /// Bytes of native stack that must remain free; below that the engine
    /// reports a stack overflow as a JS `RangeError`. Default: `65536`
    /// (64 KiB).
    ///
    /// Lowering it lets native code called near the limit (host functions
    /// included) run out of real stack and crash the process.
    pub fn native_stack_gap(mut self, bytes: u32) -> Self {
        self.0.raw.native_stack_gap = bytes;
        self
    }

    /// Register the runtime with the sampling profiler as it is created, as
    /// if by [`Runtime::register_for_profiling`]. Ignored where the engine
    /// has no sampling profiler, as on WebAssembly. Default: `false`.
    pub fn enable_sample_profiling(mut self, v: bool) -> Self {
        self.0.raw.enable_sample_profiling = v;
        self
    }

    /// Track which pages of bytecode files are read (signal-based, slows
    /// execution down). Default: `false`.
    ///
    /// Upstream only implements the tracker in builds with Meta's `sigmux`
    /// library, which the open-source engine built by this crate lacks, so
    /// here the flag is accepted but records nothing.
    pub fn track_io(mut self, v: bool) -> Self {
        self.0.raw.track_io = v;
        self
    }

    /// Raw VM experiment flags, a bit set from `hermes/VM/VMExperiments.h`
    /// (for example `1 << 7`, `VerifyBytecodeChecksum`). Default: `0`.
    ///
    /// The bits are engine internals and change between Hermes versions.
    /// The `IdleTimeGC` bit is controlled by
    /// [`idle_time_gc`](Self::idle_time_gc), which is combined with these
    /// flags.
    pub fn vm_experiment_flags(mut self, flags: u32) -> Self {
        self.0.raw.vm_experiment_flags = flags;
        self
    }

    /// How many times the JIT may recompile one function; `0` disables
    /// recompilation and values above 255 are treated as 255. Default: `2`.
    pub fn jit_max_recompiles(mut self, v: u32) -> Self {
        self.0.raw.jit_max_recompiles = v;
        self
    }

    /// Number of by-id property access declines in one JIT-compiled function
    /// body before a recompile is considered; `0` is treated as 1.
    /// Default: `64`.
    pub fn jit_recompile_threshold(mut self, v: u32) -> Self {
        self.0.raw.jit_recompile_threshold = v;
        self
    }

    /// Choose lazy or eager compilation of source code. Default:
    /// [`CompilationMode::Smart`].
    pub fn compilation_mode(mut self, mode: CompilationMode) -> Self {
        self.0.raw.compilation_mode = match mode {
            CompilationMode::Smart => HermesCompilationMode_Smart,
            CompilationMode::ForceEager => HermesCompilationMode_ForceEager,
            CompilationMode::ForceLazy => HermesCompilationMode_ForceLazy,
        };
        self
    }

    /// Increase compliance with test262 in code compiled by JS `eval()` and
    /// `Function()`, at the cost of extra checks at run time. Default:
    /// `false`.
    pub fn test262(mut self, v: bool) -> Self {
        self.0.raw.test262 = v;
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

    /// Record GC statistics, to be read with [`Runtime::recorded_gc_stats`].
    /// Default: `false`.
    pub fn record_gc_stats(mut self, v: bool) -> Self {
        self.0.raw.gc_should_record_stats = v;
        self
    }

    /// Heap sizing heuristic: the fraction of the heap the GC aims to have
    /// occupied by live data after a collection. Lower values trade memory
    /// for fewer collections. Default: `0.5`.
    ///
    /// The value is clamped to `0.01..=1.0`; NaN is ignored.
    pub fn occupancy_target(mut self, fraction: f64) -> Self {
        if !fraction.is_nan() {
            self.0.raw.gc_occupancy_target = fraction.clamp(0.01, 1.0);
        }
        self
    }

    /// How aggressively to return unused memory to the OS. Default:
    /// [`ReleaseUnused::Old`].
    ///
    /// This is a hint. The Hades collector built by this crate stores it
    /// but does not currently act on it.
    pub fn release_unused(mut self, v: ReleaseUnused) -> Self {
        self.0.raw.gc_should_release_unused = match v {
            ReleaseUnused::None => HermesReleaseUnused_None,
            ReleaseUnused::Old => HermesReleaseUnused_Old,
            ReleaseUnused::YoungOnFull => HermesReleaseUnused_YoungOnFull,
            ReleaseUnused::YoungAlways => HermesReleaseUnused_YoungAlways,
        };
        self
    }

    /// Allocate new objects in the young generation (`true`) or directly in
    /// the old generation (`false`), which suits a startup phase where
    /// nearly everything survives. Default: `true`.
    pub fn alloc_in_young(mut self, v: bool) -> Self {
        self.0.raw.gc_alloc_in_young = v;
        self
    }

    /// With [`alloc_in_young(false)`](Self::alloc_in_young), switch back to
    /// young-generation allocation when JavaScript reports time-to-interactive
    /// with `HermesInternal.ttiReached()`. Default: `false`.
    pub fn revert_to_yg_at_tti(mut self, v: bool) -> Self {
        self.0.raw.gc_revert_to_yg_at_tti = v;
        self
    }

    /// Overwrite the young generation with invalid data after each
    /// collection, to make use of dead objects fail fast. A debugging aid.
    /// Default: `false`.
    pub fn overwrite_dead_yg_objects(mut self, v: bool) -> Self {
        self.0.raw.gc_overwrite_dead_yg_objects = v;
        self
    }

    /// Install a heap-size tripwire: `callback` is called when a collection
    /// leaves at least `limit_bytes` of live data (JS heap plus external
    /// memory). Unlike [`max_heap_size`](Self::max_heap_size) nothing fails;
    /// it is a hook for reporting or capturing a heap that grew unexpectedly
    /// large. Default: no tripwire.
    ///
    /// The callback fires at most once per runtime. The size is only
    /// checked after a full (old generation) collection has completed, so it
    /// may fire some time after the limit was crossed, or never for a
    /// short-lived runtime.
    ///
    /// It runs on the runtime's thread in the middle of a collection, so it
    /// must not use the runtime or any JS value; capture what it needs
    /// instead. A panic inside it is caught and dropped. The callback is
    /// freed when the runtime is dropped, or with the configuration if no
    /// runtime is created from it.
    pub fn gc_tripwire(
        mut self,
        limit_bytes: usize,
        callback: impl FnMut(&TripwireContext<'_>) + Send + 'static,
    ) -> Self {
        self.0.raw.gc_tripwire_limit = limit_bytes;
        let callback: TripwireFn = Box::new(callback);
        self.0.tripwire = Some(Box::new(callback));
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
        let rt = Runtime {
            raw,
            _not_send_sync: PhantomData,
        };
        // Build the crate's JavaScript helpers before any user code can
        // replace the globals they use. Best effort: if this fails, they are
        // built on first use instead.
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

    /// Serialize this runtime's sampled stack traces in the format of the
    /// Chrome DevTools `Profiler.stop` result.
    ///
    /// Fails unless the runtime is registered for profiling (see
    /// [`register_for_profiling`](Self::register_for_profiling)), and where
    /// the engine was built without the sampling profiler, as on WebAssembly.
    pub fn sampled_trace_to_devtools_json(&self) -> Result<String> {
        string::read_utf8(self.raw, "sampled trace serialization", |len| unsafe {
            hermes__Runtime__SampledTraceToDevToolsJSONAlloc(self.raw, len)
        })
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
            return Err(Error::InvalidArgument(format!(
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
            .map_err(|_| Error::InvalidArgument("filename contains a NUL byte".into()))?;
        if unsafe { hermes__DumpSampledTraceToFile(c_str.as_ptr()) } {
            Ok(())
        } else {
            Err(Error::RuntimeError(format!(
                "failed to write the sampled trace to {filename}"
            )))
        }
    }

    /// Dump the sampled profiler trace of every registered runtime as a
    /// string, in the same Chrome trace format as
    /// [`dump_sampled_trace_to_file`](Self::dump_sampled_trace_to_file).
    ///
    /// Fails if the engine was built without the profiler, as on WebAssembly.
    pub fn dump_sampled_trace() -> Result<String> {
        let mut len = 0usize;
        let ptr = unsafe { hermes__DumpSampledTraceAlloc(&mut len) };
        if ptr.is_null() {
            return Err(Error::RuntimeError(
                "failed to dump the sampled trace".into(),
            ));
        }
        let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
        let trace = String::from_utf8_lossy(bytes).into_owned();
        unsafe { hermes__Free(ptr.cast()) };
        Ok(trace)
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

    /// The functions each live runtime has run while the code coverage
    /// profiler was enabled, keyed by the runtime's GC name
    /// ([`RuntimeConfigBuilder::gc_name`]).
    ///
    /// Each runtime lists every function it has run since it was created,
    /// in no particular order. Hermes's internal JavaScript (such as
    /// `Extensions.js`) is included, while this crate's own helper script
    /// is left out. Disabling the profiler stops the recording but keeps
    /// what was recorded; a runtime's record ends with the runtime.
    ///
    /// Runtimes that share a GC name share a key, and the engine then
    /// reports only one of them. Every runtime without a `gc_name` is named
    /// `""`. Give each runtime a distinct `gc_name` to tell them apart.
    ///
    /// ```
    /// use rusty_hermes::{Runtime, RuntimeConfig};
    ///
    /// Runtime::enable_code_coverage_profiler();
    /// let rt = Runtime::with_config(RuntimeConfig::builder().gc_name("docs").build())?;
    /// rt.eval_with_url("function f() {} f();", "main.js")?;
    /// Runtime::disable_code_coverage_profiler();
    ///
    /// let executed = Runtime::executed_functions()?;
    /// assert!(executed["docs"].iter().any(|f| f.source == "main.js"));
    /// # Ok::<(), rusty_hermes::Error>(())
    /// ```
    pub fn executed_functions() -> Result<HashMap<String, Vec<ExecutedFunction>>> {
        let mut len = 0usize;
        let ptr = unsafe { hermes__GetExecutedFunctionsAlloc(&mut len) };
        if ptr.is_null() {
            return Err(Error::RuntimeError(
                "failed to read the code coverage results".into(),
            ));
        }
        let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
        let executed = code_coverage::decode(bytes);
        unsafe { hermes__Free(ptr.cast()) };
        executed.ok_or_else(|| {
            Error::RuntimeError("malformed code coverage results from the engine".into())
        })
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
