//! Stable C bindings for Hermes JavaScript engine (rusty_v8 style).
//!
//! This crate provides flat `extern "C"` functions wrapping the Hermes JSI
//! C++ API. Pointer types (String, Object, etc.) are represented as opaque
//! `*mut c_void` handles that must be explicitly released.
//!
//! # Error model
//!
//! No C++ exception ever crosses the boundary. A function that can fail
//! records the failure on the runtime and returns a sentinel (`undefined`,
//! null, `false`, or `0`). After any fallible call, check
//! [`hermes__Runtime__HasPendingError`] and drain the error with
//! [`hermes__Runtime__GetAndClearError`],
//! [`hermes__Runtime__GetAndClearErrorMessage`] and
//! [`hermes__Runtime__GetAndClearErrorStack`].
//!
//! # Example
//!
//! ```rust,no_run
//! use libhermes_sys::*;
//!
//! fn main() {
//!     unsafe {
//!         let rt = hermes__Runtime__New();
//!
//!         let script = b"1 + 2";
//!         let url = b"test.js";
//!
//!         let result = hermes__Runtime__EvaluateJavaScript(
//!             rt,
//!             script.as_ptr(),
//!             script.len(),
//!             url.as_ptr().cast(),
//!             url.len(),
//!         );
//!
//!         assert_eq!(result.kind, HermesValueKind_Number);
//!         assert_eq!(result.data.number, 3.0);
//!
//!         hermes__Runtime__Delete(rt);
//!     }
//! }
//! ```

#![allow(non_upper_case_globals)]

use std::ffi::c_void;
use std::os::raw::c_char;

/// Opaque runtime handle.
#[repr(C)]
pub struct HermesRt {
    _private: [u8; 0],
}

/// Opaque PreparedJavaScript handle.
#[repr(C)]
pub struct HermesPreparedJs {
    _private: [u8; 0],
}

/// Opaque runtime liveness handle (see `hermes__Runtime__AliveHandle`).
#[repr(C)]
pub struct HermesRuntimeAlive {
    _private: [u8; 0],
}

/// Opaque handle to a `jsi::MutableBuffer` shared with an ArrayBuffer.
#[repr(C)]
pub struct HermesMutableBuffer {
    _private: [u8; 0],
}

/// Opaque handle to a task scheduled by the runtime via the event loop control.
#[repr(C)]
pub struct HermesTask {
    _private: [u8; 0],
}

/// Opaque, thread-safe handle used to interrupt a running runtime.
#[repr(C)]
pub struct HermesInterruptHandle {
    _private: [u8; 0],
}

/// Opaque handle to the context passed to a GC tripwire callback.
#[repr(C)]
pub struct HermesGCTripwireContext {
    _private: [u8; 0],
}

/// Compilation modes, for `HermesRuntimeConfig::compilation_mode`.
pub const HermesCompilationMode_Smart: i32 = 0;
pub const HermesCompilationMode_ForceEager: i32 = 1;
pub const HermesCompilationMode_ForceLazy: i32 = 2;

/// How aggressively to return unused memory to the OS, for
/// `HermesRuntimeConfig::gc_should_release_unused`.
pub const HermesReleaseUnused_None: i32 = 0;
pub const HermesReleaseUnused_Old: i32 = 1;
pub const HermesReleaseUnused_YoungOnFull: i32 = 2;
pub const HermesReleaseUnused_YoungAlways: i32 = 3;

/// Standard JS error types, for `hermes__Runtime__CreateError`.
pub const HermesErrorKind_Error: i32 = 0;
pub const HermesErrorKind_EvalError: i32 = 1;
pub const HermesErrorKind_RangeError: i32 = 2;
pub const HermesErrorKind_ReferenceError: i32 = 3;
pub const HermesErrorKind_SyntaxError: i32 = 4;
pub const HermesErrorKind_TypeError: i32 = 5;
pub const HermesErrorKind_URIError: i32 = 6;

/// Severity of a compiler diagnostic, for [`HermesCompileDiagnosticCallback`].
pub const HermesDiagnosticKind_Error: i32 = 0;
pub const HermesDiagnosticKind_Warning: i32 = 1;
pub const HermesDiagnosticKind_Note: i32 = 2;

/// Options for [`hermes__CompileJS`] (mirror `hermes::CompileJSOptions`).
/// Obtain the compiler's defaults with [`hermes__CompileOptions__Default`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HermesCompileOptions {
    /// Run the full optimization pipeline, as `hermesc -O`.
    pub optimize: bool,
    /// Maximum number of instructions (beyond parameter handling) of a small
    /// function the optimizer inlines.
    pub inline_max_size: u32,
    /// Emit the checks that let a runtime interrupt the code, as for time
    /// limits.
    pub emit_async_break_check: bool,
    /// As `hermesc -Xes6-block-scoping`.
    pub enable_es6_block_scoping: bool,
    /// As `hermesc -Xasync-generators`.
    pub enable_async_generators: bool,
}

/// Receives one diagnostic of a compilation: `line` and `column` are 1-based,
/// or 0 when the diagnostic has no location. `message` (UTF-8, not
/// NUL-terminated) is only valid during the call. The callback must not
/// unwind.
pub type HermesCompileDiagnosticCallback = unsafe extern "C" fn(
    kind: i32,
    line: i32,
    column: i32,
    message: *const c_char,
    message_len: usize,
    user_data: *mut c_void,
);

/// Value kind tags, matching jsi::Value::ValueKind.
pub const HermesValueKind_Undefined: i32 = 0;
pub const HermesValueKind_Null: i32 = 1;
pub const HermesValueKind_Boolean: i32 = 2;
pub const HermesValueKind_Number: i32 = 3;
pub const HermesValueKind_Symbol: i32 = 4;
pub const HermesValueKind_BigInt: i32 = 5;
pub const HermesValueKind_String: i32 = 6;
pub const HermesValueKind_Object: i32 = 7;

/// C-compatible tagged union mirroring jsi::Value.
/// For pointer kinds (Symbol, BigInt, String, Object), `data.pointer` holds
/// a `PointerValue*` that must be released via the appropriate `Release` fn
/// or `hermes__Value__Release`.
#[derive(Copy, Clone)]
#[repr(C)]
pub struct HermesValue {
    pub kind: i32,
    pub data: HermesValueData,
}

#[derive(Copy, Clone)]
#[repr(C)]
pub union HermesValueData {
    pub boolean: bool,
    pub number: f64,
    pub pointer: *mut c_void,
}

/// Runtime configuration options. Obtain the engine defaults with
/// [`hermes__RuntimeConfig__Default`] and override what you need.
#[repr(C)]
pub struct HermesRuntimeConfig {
    pub enable_eval: bool,
    pub es6_proxy: bool,
    pub intl: bool,
    pub enable_generator: bool,
    pub enable_block_scoping: bool,
    pub enable_hermes_internal: bool,
    pub enable_hermes_internal_test_methods: bool,
    pub max_num_registers: u32,
    pub enable_jit: bool,
    pub force_jit: bool,
    pub jit_threshold: u32,
    pub jit_memory_limit: u32,
    pub enable_async_generators: bool,
    pub bytecode_warmup_percent: u32,
    pub randomize_memory_layout: bool,
    pub idle_time_gc: bool,
    pub async_break_check_in_eval: bool,
    pub optimized_eval: bool,
    pub verify_eval_ir: bool,
    pub native_stack_gap: u32,
    pub enable_sample_profiling: bool,
    pub track_io: bool,
    /// `hermes::vm::experiments` bits. `idle_time_gc` is OR-ed in on top.
    pub vm_experiment_flags: u32,
    pub jit_max_recompiles: u32,
    pub jit_recompile_threshold: u32,
    /// One of the `HermesCompilationMode_*` constants.
    pub compilation_mode: i32,
    pub test262: bool,
    /// Initial GC heap size in bytes; 0 means the Hermes default.
    pub gc_init_heap_size: usize,
    /// Maximum GC heap size in bytes; 0 means the Hermes default.
    pub gc_max_heap_size: usize,
    /// Optional GC name (borrowed for the duration of the call), or null.
    pub gc_name: *const c_char,
    pub gc_name_len: usize,
    pub gc_should_record_stats: bool,
    pub gc_occupancy_target: f64,
    /// One of the `HermesReleaseUnused_*` constants.
    pub gc_should_release_unused: i32,
    pub gc_alloc_in_young: bool,
    pub gc_revert_to_yg_at_tti: bool,
    pub gc_overwrite_dead_yg_objects: bool,
    /// Live heap size in bytes at which the tripwire fires.
    pub gc_tripwire_limit: usize,
    /// Tripwire callback, or `None` for no tripwire.
    pub gc_tripwire_callback: Option<HermesGCTripwireCallback>,
    /// Passed to the tripwire callback. `hermes__Runtime__NewWithConfig`
    /// takes ownership of it whether or not it succeeds.
    pub gc_tripwire_user_data: *mut c_void,
    /// Called on `gc_tripwire_user_data` once the runtime is gone.
    pub gc_tripwire_finalizer: Option<HermesGCTripwireFinalizer>,
}

/// GC tripwire callback. Runs on the runtime's thread in the middle of a
/// collection, at most once per runtime. It must not call into the runtime
/// and must not unwind. `ctx` is only valid for the duration of the call.
pub type HermesGCTripwireCallback =
    unsafe extern "C" fn(ctx: *mut HermesGCTripwireContext, user_data: *mut c_void);

/// Called when the tripwire state is released.
pub type HermesGCTripwireFinalizer = unsafe extern "C" fn(user_data: *mut c_void);

/// Fatal handler callback signature.
pub type HermesFatalHandler = unsafe extern "C" fn(msg: *const u8, len: usize);

/// Host function callback signature. Returns an owned `HermesValue`. To raise
/// a JS exception, set a pending error on the runtime and return undefined.
pub type HermesHostFunctionCallback = unsafe extern "C" fn(
    rt: *mut HermesRt,
    this_val: *const HermesValue,
    args: *const HermesValue,
    arg_count: usize,
    user_data: *mut c_void,
) -> HermesValue;

/// Called when a host function's closure is garbage collected. The binding
/// owns `user_data` from the moment `hermes__Function__CreateFromHostFunction`
/// is called: on failure the finalizer has already run when null is returned.
pub type HermesHostFunctionFinalizer = unsafe extern "C" fn(user_data: *mut c_void);

/// HostObject get callback. `name` is a borrowed PropNameID.
pub type HermesHostObjectGetCallback = unsafe extern "C" fn(
    rt: *mut HermesRt,
    name: *const c_void,
    user_data: *mut c_void,
) -> HermesValue;

/// HostObject set callback. `name` and `value` are borrowed.
pub type HermesHostObjectSetCallback = unsafe extern "C" fn(
    rt: *mut HermesRt,
    name: *const c_void,
    value: *const HermesValue,
    user_data: *mut c_void,
);

/// HostObject getPropertyNames callback.
/// Returns an array of owned PropNameID pointers allocated with
/// [`hermes__Alloc`] (or null when `*out_count` is 0). The binding frees it.
pub type HermesHostObjectGetPropertyNamesCallback = unsafe extern "C" fn(
    rt: *mut HermesRt,
    out_count: *mut usize,
    user_data: *mut c_void,
) -> *mut *mut c_void;

/// Called when a HostObject is garbage collected. Same ownership rule as
/// [`HermesHostFunctionFinalizer`].
pub type HermesHostObjectFinalizer = unsafe extern "C" fn(user_data: *mut c_void);

/// Receives one run of a string's characters from `hermes__String__GetData`
/// or `hermes__PropNameID__GetData`. When `ascii` is true `data` points to
/// `num` 7-bit characters (one byte each), otherwise to `num` UTF-16 code
/// units. The pointer is only valid during the call, and the callback must not
/// use the runtime or unwind.
pub type HermesStringDataCallback =
    unsafe extern "C" fn(ctx: *mut c_void, ascii: bool, data: *const c_void, num: usize);

/// Called when NativeState is released.
pub type HermesNativeStateFinalizer = unsafe extern "C" fn(data: *mut c_void);

/// Called when the engine lets go of the memory given to
/// `hermes__ArrayBuffer__NewExternal`. The binding owns `user_data` from the
/// moment that function is called: on failure the finalizer has already run
/// when null is returned. It runs exactly once, on whichever thread drops the
/// last reference: the garbage collector's (which may be a background
/// thread), the one destroying the runtime, or the one deleting the last
/// [`HermesMutableBuffer`].
pub type HermesExternalBufferFinalizer = unsafe extern "C" fn(user_data: *mut c_void);

/// Called when runtime data is released: when its entry is overwritten or the
/// runtime is deleted.
pub type HermesRuntimeDataDeleter = unsafe extern "C" fn(data: *mut c_void);

/// Event loop control: schedule a task. Takes ownership of `task`, which must
/// eventually be run with `hermes__Task__Run` and/or freed with
/// `hermes__Task__Delete`. May be called from any thread.
pub type HermesScheduleTaskCallback =
    unsafe extern "C" fn(task: *mut HermesTask, user_data: *mut c_void);

/// Event loop control: register a task queue source and return its ID.
pub type HermesRegisterTaskQueueSourceCallback =
    unsafe extern "C" fn(user_data: *mut c_void) -> u64;

/// Event loop control: unregister a task queue source.
pub type HermesUnregisterTaskQueueSourceCallback =
    unsafe extern "C" fn(source_id: u64, user_data: *mut c_void);

/// Called when an event loop control is released.
pub type HermesEventLoopControlFinalizer = unsafe extern "C" fn(user_data: *mut c_void);

/// Heap info callback: invoked once per `(key, value)` entry.
pub type HermesHeapInfoCallback =
    unsafe extern "C" fn(key: *const c_char, key_len: usize, value: i64, user_data: *mut c_void);

/// Output sink for the instrumentation calls that write to a `std::ostream`.
/// Invoked zero or more times with consecutive chunks of the output. Returns
/// `false` to report a failure: the callback is not invoked again and the
/// call it was passed to fails.
pub type HermesWriteCallback =
    unsafe extern "C" fn(data: *const c_char, len: usize, user_data: *mut c_void) -> bool;

/// One entry of a heap object tracking update (jsi `HeapStatsUpdate`): the
/// index of a fragment (all objects allocated within one time slice), the
/// number of objects in it and the number of bytes they use.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HermesHeapStatsUpdate {
    pub fragment_index: u64,
    pub num_objects: u64,
    pub num_bytes: u64,
}

/// Heap object tracking callback: invoked on the runtime's thread, while the
/// engine is in the middle of an allocation, so it must not call back into
/// the runtime. `stats` is borrowed for the duration of the call. Returns
/// `false` to report a failure: the callback is not invoked again and
/// [`hermes__Runtime__StopTrackingHeapObjectStackTraces`] fails.
pub type HermesHeapFragmentCallback = unsafe extern "C" fn(
    last_seen_object_id: u64,
    timestamp_us: u64,
    stats: *const HermesHeapStatsUpdate,
    stats_len: usize,
    user_data: *mut c_void,
) -> bool;

/// Same ownership rule as [`HermesHostFunctionFinalizer`]: runs exactly once,
/// when tracking stops, when the runtime is destroyed, or when starting fails.
pub type HermesHeapFragmentFinalizer = unsafe extern "C" fn(user_data: *mut c_void);

unsafe extern "C" {
    // -----------------------------------------------------------------------
    // Memory helpers
    // -----------------------------------------------------------------------

    /// Allocate a buffer the binding will free (for `GetPropertyNames`).
    pub fn hermes__Alloc(size: usize) -> *mut c_void;
    /// Free a buffer returned by this library.
    pub fn hermes__Free(ptr: *mut c_void);

    // -----------------------------------------------------------------------
    // Runtime configuration
    // -----------------------------------------------------------------------

    /// Fill `out` with the engine's default configuration.
    pub fn hermes__RuntimeConfig__Default(out: *mut HermesRuntimeConfig);

    /// Fill `out` with `hardenedHermesRuntimeConfig()`, Hermes's starting
    /// point for running untrusted JavaScript.
    pub fn hermes__RuntimeConfig__Hardened(out: *mut HermesRuntimeConfig);

    /// Write a heap snapshot to `path` from inside a tripwire callback.
    /// Returns 0 on success and an errno value otherwise.
    pub fn hermes__GCTripwireContext__CreateSnapshotToFile(
        ctx: *mut HermesGCTripwireContext,
        path: *const c_char,
        path_len: usize,
    ) -> i32;

    // -----------------------------------------------------------------------
    // Runtime lifecycle
    // -----------------------------------------------------------------------

    /// Returns null if the runtime could not be created.
    pub fn hermes__Runtime__New() -> *mut HermesRt;
    /// Returns null if the runtime could not be created.
    pub fn hermes__Runtime__NewWithConfig(cfg: *const HermesRuntimeConfig) -> *mut HermesRt;
    /// Why the last runtime creation on this thread returned null: the
    /// message of the C++ exception it caught, in a buffer to free with
    /// `hermes__Free`. Null if that creation succeeded or the reason was
    /// already taken.
    pub fn hermes__Runtime__TakeCreateError(out_len: *mut usize) -> *mut c_char;
    pub fn hermes__Runtime__Delete(rt: *mut HermesRt);

    /// A handle that reports whether `rt` still exists; it stays valid after
    /// `rt` is deleted and must be freed with `hermes__RuntimeAlive__Delete`.
    pub fn hermes__Runtime__AliveHandle(rt: *mut HermesRt) -> *mut HermesRuntimeAlive;
    pub fn hermes__RuntimeAlive__Clone(
        handle: *const HermesRuntimeAlive,
    ) -> *mut HermesRuntimeAlive;
    pub fn hermes__RuntimeAlive__IsAlive(handle: *const HermesRuntimeAlive) -> bool;
    pub fn hermes__RuntimeAlive__Delete(handle: *mut HermesRuntimeAlive);

    /// Store `data` in the runtime under the UUID `hi:lo`, replacing any
    /// entry already there. Always takes ownership of `data`: on failure
    /// (returns false with a pending error) `deleter` has already run.
    pub fn hermes__Runtime__SetData(
        rt: *mut HermesRt,
        hi: u64,
        lo: u64,
        data: *mut c_void,
        deleter: HermesRuntimeDataDeleter,
    ) -> bool;
    /// Returns the data pointer, or null if nothing is stored under the key.
    pub fn hermes__Runtime__GetData(rt: *mut HermesRt, hi: u64, lo: u64) -> *mut c_void;
    /// Returns the data pointer only if it was stored with exactly
    /// `expected_deleter`.
    pub fn hermes__Runtime__GetDataIf(
        rt: *mut HermesRt,
        hi: u64,
        lo: u64,
        expected_deleter: HermesRuntimeDataDeleter,
    ) -> *mut c_void;

    pub fn hermes__Runtime__HasPendingError(rt: *const HermesRt) -> bool;
    /// True if the pending error carries a thrown JS value, false if there is
    /// none or it is a native failure with only a message.
    pub fn hermes__Runtime__HasPendingErrorValue(rt: *const HermesRt) -> bool;
    /// Returns the pending thrown JS value (owned), or undefined.
    pub fn hermes__Runtime__GetAndClearError(rt: *mut HermesRt) -> HermesValue;
    /// Returns an allocated buffer the caller must `hermes__Free`, or null.
    /// The buffer is NUL-terminated but may contain NULs; its length in bytes
    /// is written to `out_len` when that is non-null (0 if there is none).
    pub fn hermes__Runtime__GetAndClearErrorMessage(
        rt: *mut HermesRt,
        out_len: *mut usize,
    ) -> *mut c_char;
    /// Returns an allocated buffer the caller must `hermes__Free`, or null.
    /// Its length is written to `out_len` as for the message.
    pub fn hermes__Runtime__GetAndClearErrorStack(
        rt: *mut HermesRt,
        out_len: *mut usize,
    ) -> *mut c_char;

    /// Set a pending error message on the runtime (copied).
    pub fn hermes__Runtime__SetPendingErrorMessage(rt: *mut HermesRt, msg: *const u8, len: usize);
    /// Set a pending thrown JS value. Takes ownership of `val`.
    pub fn hermes__Runtime__SetPendingErrorValue(rt: *mut HermesRt, val: *mut HermesValue);

    /// Retain `val` (ownership transferred) as the last thrown exception.
    pub fn hermes__Runtime__SetLastException(rt: *mut HermesRt, val: *mut HermesValue);
    /// Take the last thrown exception (owned). Returns false if none.
    pub fn hermes__Runtime__TakeLastException(rt: *mut HermesRt, out: *mut HermesValue) -> bool;

    /// Returns null on failure.
    pub fn hermes__Runtime__Global(rt: *mut HermesRt) -> *mut c_void;

    /// Allocated description (free with `hermes__Free`), or null.
    pub fn hermes__Runtime__DescriptionAlloc(rt: *mut HermesRt, out_len: *mut usize)
    -> *mut c_char;

    pub fn hermes__Runtime__IsInspectable(rt: *mut HermesRt) -> bool;

    // -----------------------------------------------------------------------
    // Evaluate
    // -----------------------------------------------------------------------

    pub fn hermes__Runtime__EvaluateJavaScript(
        rt: *mut HermesRt,
        data: *const u8,
        len: usize,
        source_url: *const c_char,
        source_url_len: usize,
    ) -> HermesValue;

    /// Returns: 1 = drained, 0 = more work, -1 = error.
    pub fn hermes__Runtime__DrainMicrotasks(rt: *mut HermesRt, max_hint: i32) -> i32;

    pub fn hermes__Runtime__QueueMicrotask(rt: *mut HermesRt, func: *const c_void) -> bool;

    pub fn hermes__Runtime__CreateValueFromJsonUtf8(
        rt: *mut HermesRt,
        json: *const u8,
        len: usize,
    ) -> HermesValue;

    pub fn hermes__Runtime__EvaluateJavaScriptWithSourceMap(
        rt: *mut HermesRt,
        data: *const u8,
        len: usize,
        source_map: *const u8,
        source_map_len: usize,
        source_url: *const c_char,
        source_url_len: usize,
    ) -> HermesValue;

    // -----------------------------------------------------------------------
    // PreparedJavaScript
    // -----------------------------------------------------------------------

    pub fn hermes__Runtime__PrepareJavaScript(
        rt: *mut HermesRt,
        data: *const u8,
        len: usize,
        source_url: *const c_char,
        source_url_len: usize,
    ) -> *mut HermesPreparedJs;

    pub fn hermes__Runtime__EvaluatePreparedJavaScript(
        rt: *mut HermesRt,
        prepared: *const HermesPreparedJs,
    ) -> HermesValue;

    pub fn hermes__PreparedJavaScript__Delete(prepared: *mut HermesPreparedJs);

    // -----------------------------------------------------------------------
    // String
    // -----------------------------------------------------------------------

    pub fn hermes__String__CreateFromUtf8(
        rt: *mut HermesRt,
        utf8: *const u8,
        len: usize,
    ) -> *mut c_void;

    pub fn hermes__String__CreateFromAscii(
        rt: *mut HermesRt,
        ascii: *const c_char,
        len: usize,
    ) -> *mut c_void;

    /// Single-pass conversion. Returns an allocated buffer (free with
    /// `hermes__Free`) and writes its length, or null on failure.
    pub fn hermes__String__ToUtf8Alloc(
        rt: *mut HermesRt,
        str: *const c_void,
        out_len: *mut usize,
    ) -> *mut c_char;

    /// Unpaired surrogates are kept as they are.
    pub fn hermes__String__CreateFromUtf16(
        rt: *mut HermesRt,
        utf16: *const u16,
        len: usize,
    ) -> *mut c_void;

    /// Returns an allocated buffer of UTF-16 code units (free with
    /// `hermes__Free`) and writes its length in code units, or null on
    /// failure.
    pub fn hermes__String__ToUtf16Alloc(
        rt: *mut HermesRt,
        str: *const c_void,
        out_len: *mut usize,
    ) -> *mut u16;

    /// Calls `cb` with the string's characters without copying them, possibly
    /// in several runs. Returns false on failure.
    pub fn hermes__String__GetData(
        rt: *mut HermesRt,
        str: *const c_void,
        cb: HermesStringDataCallback,
        ctx: *mut c_void,
    ) -> bool;

    pub fn hermes__String__StrictEquals(
        rt: *mut HermesRt,
        a: *const c_void,
        b: *const c_void,
    ) -> bool;

    pub fn hermes__String__Release(pv: *mut c_void);

    // -----------------------------------------------------------------------
    // PropNameID
    // -----------------------------------------------------------------------

    pub fn hermes__PropNameID__ForAscii(
        rt: *mut HermesRt,
        str: *const c_char,
        len: usize,
    ) -> *mut c_void;

    pub fn hermes__PropNameID__ForUtf8(
        rt: *mut HermesRt,
        utf8: *const u8,
        len: usize,
    ) -> *mut c_void;

    pub fn hermes__PropNameID__ForString(rt: *mut HermesRt, str: *const c_void) -> *mut c_void;

    pub fn hermes__PropNameID__ForSymbol(rt: *mut HermesRt, sym: *const c_void) -> *mut c_void;

    /// Returns a new owned PropNameID naming the same property as the
    /// borrowed `pni`. Release it with `hermes__PropNameID__Release`.
    pub fn hermes__PropNameID__Clone(rt: *mut HermesRt, pni: *const c_void) -> *mut c_void;

    pub fn hermes__PropNameID__ToUtf8Alloc(
        rt: *mut HermesRt,
        pni: *const c_void,
        out_len: *mut usize,
    ) -> *mut c_char;

    /// UTF-16 twins of the String functions above.
    pub fn hermes__PropNameID__ForUtf16(
        rt: *mut HermesRt,
        utf16: *const u16,
        len: usize,
    ) -> *mut c_void;

    pub fn hermes__PropNameID__ToUtf16Alloc(
        rt: *mut HermesRt,
        pni: *const c_void,
        out_len: *mut usize,
    ) -> *mut u16;

    pub fn hermes__PropNameID__GetData(
        rt: *mut HermesRt,
        pni: *const c_void,
        cb: HermesStringDataCallback,
        ctx: *mut c_void,
    ) -> bool;

    pub fn hermes__PropNameID__Equals(
        rt: *mut HermesRt,
        a: *const c_void,
        b: *const c_void,
    ) -> bool;

    pub fn hermes__PropNameID__Release(pv: *mut c_void);

    // -----------------------------------------------------------------------
    // Object
    // -----------------------------------------------------------------------

    pub fn hermes__Object__New(rt: *mut HermesRt) -> *mut c_void;

    pub fn hermes__Object__GetProperty__String(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const c_void,
    ) -> HermesValue;

    pub fn hermes__Object__GetProperty__PropNameID(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const c_void,
    ) -> HermesValue;

    pub fn hermes__Object__SetProperty__String(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const c_void,
        val: *const HermesValue,
    ) -> bool;

    pub fn hermes__Object__SetProperty__PropNameID(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const c_void,
        val: *const HermesValue,
    ) -> bool;

    /// Writes the answer to `out`; returns false on error.
    pub fn hermes__Object__HasProperty__String(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const c_void,
        out: *mut bool,
    ) -> bool;

    /// Writes the answer to `out`; returns false on error.
    pub fn hermes__Object__HasProperty__PropNameID(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const c_void,
        out: *mut bool,
    ) -> bool;

    pub fn hermes__Object__GetPropertyNames(rt: *mut HermesRt, obj: *const c_void) -> *mut c_void;
    /// Own enumerable string-keyed property names, like `Object.keys`.
    pub fn hermes__Object__GetOwnKeys(rt: *mut HermesRt, obj: *const c_void) -> *mut c_void;

    pub fn hermes__Object__IsArray(rt: *mut HermesRt, obj: *const c_void) -> bool;

    pub fn hermes__Object__IsFunction(rt: *mut HermesRt, obj: *const c_void) -> bool;

    pub fn hermes__Object__IsArrayBuffer(rt: *mut HermesRt, obj: *const c_void) -> bool;

    pub fn hermes__Object__StrictEquals(
        rt: *mut HermesRt,
        a: *const c_void,
        b: *const c_void,
    ) -> bool;

    /// Writes the answer to `out`; returns false on error.
    pub fn hermes__Object__InstanceOf(
        rt: *mut HermesRt,
        obj: *const c_void,
        func: *const c_void,
        out: *mut bool,
    ) -> bool;

    pub fn hermes__Object__SetExternalMemoryPressure(
        rt: *mut HermesRt,
        obj: *const c_void,
        amount: usize,
    ) -> bool;

    pub fn hermes__Object__HasNativeState(rt: *mut HermesRt, obj: *const c_void) -> bool;

    /// Returns the data pointer, or null if the object has no native state.
    pub fn hermes__Object__GetNativeState(rt: *mut HermesRt, obj: *const c_void) -> *mut c_void;

    pub fn hermes__Object__SetNativeState(
        rt: *mut HermesRt,
        obj: *const c_void,
        data: *mut c_void,
        finalizer: HermesNativeStateFinalizer,
    ) -> bool;

    /// `set_cb` and `get_names_cb` may be `None`, in which case the JSI
    /// defaults apply.
    pub fn hermes__Object__CreateFromHostObject(
        rt: *mut HermesRt,
        get_cb: HermesHostObjectGetCallback,
        set_cb: Option<HermesHostObjectSetCallback>,
        get_names_cb: Option<HermesHostObjectGetPropertyNamesCallback>,
        user_data: *mut c_void,
        finalizer: Option<HermesHostObjectFinalizer>,
    ) -> *mut c_void;

    /// Returns the user_data pointer, or null if `obj` is not a host object
    /// created through this binding.
    pub fn hermes__Object__GetHostObject(rt: *mut HermesRt, obj: *const c_void) -> *mut c_void;

    pub fn hermes__Object__IsHostObject(rt: *mut HermesRt, obj: *const c_void) -> bool;

    /// Returns the user_data pointer only if `obj` is a host object whose get
    /// callback is exactly `expected_get_cb`; otherwise null.
    pub fn hermes__Object__GetHostObjectIf(
        rt: *mut HermesRt,
        obj: *const c_void,
        expected_get_cb: HermesHostObjectGetCallback,
    ) -> *mut c_void;

    /// Returns the native state data pointer only if it was attached with
    /// exactly `expected_finalizer`; otherwise null.
    pub fn hermes__Object__GetNativeStateIf(
        rt: *mut HermesRt,
        obj: *const c_void,
        expected_finalizer: HermesNativeStateFinalizer,
    ) -> *mut c_void;

    // Delete property
    pub fn hermes__Object__DeleteProperty__String(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const c_void,
    ) -> bool;

    pub fn hermes__Object__DeleteProperty__PropNameID(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const c_void,
    ) -> bool;

    pub fn hermes__Object__DeleteProperty__Value(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const HermesValue,
    ) -> bool;

    // Computed property access (Value key)
    pub fn hermes__Object__GetProperty__Value(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const HermesValue,
    ) -> HermesValue;

    pub fn hermes__Object__SetProperty__Value(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const HermesValue,
        val: *const HermesValue,
    ) -> bool;

    /// Writes the answer to `out`; returns false on error.
    pub fn hermes__Object__HasProperty__Value(
        rt: *mut HermesRt,
        obj: *const c_void,
        name: *const HermesValue,
        out: *mut bool,
    ) -> bool;

    // Prototype operations
    pub fn hermes__Object__CreateWithPrototype(
        rt: *mut HermesRt,
        prototype: *const HermesValue,
    ) -> *mut c_void;

    pub fn hermes__Object__SetPrototype(
        rt: *mut HermesRt,
        obj: *const c_void,
        prototype: *const HermesValue,
    ) -> bool;

    pub fn hermes__Object__GetPrototype(rt: *mut HermesRt, obj: *const c_void) -> HermesValue;

    pub fn hermes__Object__Release(pv: *mut c_void);

    // -----------------------------------------------------------------------
    // Array
    // -----------------------------------------------------------------------

    pub fn hermes__Array__New(rt: *mut HermesRt, length: usize) -> *mut c_void;

    /// Writes the length to `out`; returns false on error.
    pub fn hermes__Array__Size(rt: *mut HermesRt, arr: *const c_void, out: *mut usize) -> bool;

    pub fn hermes__Array__GetValueAtIndex(
        rt: *mut HermesRt,
        arr: *const c_void,
        index: usize,
    ) -> HermesValue;

    pub fn hermes__Array__SetValueAtIndex(
        rt: *mut HermesRt,
        arr: *const c_void,
        index: usize,
        val: *const HermesValue,
    ) -> bool;

    pub fn hermes__Array__Release(pv: *mut c_void);

    // -----------------------------------------------------------------------
    // ArrayBuffer
    // -----------------------------------------------------------------------

    pub fn hermes__ArrayBuffer__New(rt: *mut HermesRt, size: usize) -> *mut c_void;

    /// Wraps `len` bytes at `data` without copying them. The memory must stay
    /// valid until `finalizer` is called with `user_data`. `data` may be null
    /// only if `len` is 0. Returns null on failure, with the finalizer
    /// already run.
    pub fn hermes__ArrayBuffer__NewExternal(
        rt: *mut HermesRt,
        data: *mut u8,
        len: usize,
        finalizer: Option<HermesExternalBufferFinalizer>,
        user_data: *mut c_void,
    ) -> *mut c_void;

    pub fn hermes__ArrayBuffer__Size(rt: *mut HermesRt, buf: *const c_void) -> usize;

    pub fn hermes__ArrayBuffer__Data(rt: *mut HermesRt, buf: *const c_void) -> *mut u8;

    // -----------------------------------------------------------------------
    // Function
    // -----------------------------------------------------------------------

    pub fn hermes__Function__Call(
        rt: *mut HermesRt,
        func: *const c_void,
        this_val: *const HermesValue,
        args: *const HermesValue,
        argc: usize,
    ) -> HermesValue;

    pub fn hermes__Function__CallAsConstructor(
        rt: *mut HermesRt,
        func: *const c_void,
        args: *const HermesValue,
        argc: usize,
    ) -> HermesValue;

    pub fn hermes__Function__CreateFromHostFunction(
        rt: *mut HermesRt,
        name: *const c_void,
        param_count: u32,
        callback: HermesHostFunctionCallback,
        user_data: *mut c_void,
        finalizer: Option<HermesHostFunctionFinalizer>,
    ) -> *mut c_void;

    pub fn hermes__Function__IsHostFunction(rt: *mut HermesRt, func: *const c_void) -> bool;

    /// Returns the user_data pointer, or null if `func` is not a host function
    /// created by `hermes__Function__CreateFromHostFunction` (or its user_data
    /// is null). Valid for as long as the function object is alive.
    pub fn hermes__Function__GetHostFunctionData(
        rt: *mut HermesRt,
        func: *const c_void,
    ) -> *mut c_void;

    /// Returns the user_data pointer only if `func` is a host function created
    /// by `hermes__Function__CreateFromHostFunction` with `expected_callback`.
    pub fn hermes__Function__GetHostFunctionDataIf(
        rt: *mut HermesRt,
        func: *const c_void,
        expected_callback: HermesHostFunctionCallback,
    ) -> *mut c_void;

    pub fn hermes__Function__Release(pv: *mut c_void);

    // -----------------------------------------------------------------------
    // Value
    // -----------------------------------------------------------------------

    pub fn hermes__Value__Release(val: *mut HermesValue);

    pub fn hermes__Value__StrictEquals(
        rt: *mut HermesRt,
        a: *const HermesValue,
        b: *const HermesValue,
    ) -> bool;

    pub fn hermes__Value__ToString(rt: *mut HermesRt, val: *const HermesValue) -> *mut c_void;

    pub fn hermes__Value__Clone(rt: *mut HermesRt, val: *const HermesValue) -> HermesValue;

    // -----------------------------------------------------------------------
    // Symbol
    // -----------------------------------------------------------------------

    pub fn hermes__Symbol__ToString(rt: *mut HermesRt, sym: *const c_void) -> *mut c_void;

    pub fn hermes__Symbol__StrictEquals(
        rt: *mut HermesRt,
        a: *const c_void,
        b: *const c_void,
    ) -> bool;

    pub fn hermes__Symbol__Release(pv: *mut c_void);

    // -----------------------------------------------------------------------
    // BigInt
    // -----------------------------------------------------------------------

    pub fn hermes__BigInt__FromInt64(rt: *mut HermesRt, val: i64) -> *mut c_void;

    pub fn hermes__BigInt__FromUint64(rt: *mut HermesRt, val: u64) -> *mut c_void;

    pub fn hermes__BigInt__IsInt64(rt: *mut HermesRt, bi: *const c_void) -> bool;

    pub fn hermes__BigInt__IsUint64(rt: *mut HermesRt, bi: *const c_void) -> bool;

    pub fn hermes__BigInt__Truncate(rt: *mut HermesRt, bi: *const c_void) -> u64;

    pub fn hermes__BigInt__GetInt64(rt: *mut HermesRt, bi: *const c_void) -> i64;

    pub fn hermes__BigInt__ToString(
        rt: *mut HermesRt,
        bi: *const c_void,
        radix: i32,
    ) -> *mut c_void;

    pub fn hermes__BigInt__StrictEquals(
        rt: *mut HermesRt,
        a: *const c_void,
        b: *const c_void,
    ) -> bool;

    pub fn hermes__BigInt__Release(pv: *mut c_void);

    // -----------------------------------------------------------------------
    // WeakObject
    // -----------------------------------------------------------------------

    pub fn hermes__WeakObject__Create(rt: *mut HermesRt, obj: *const c_void) -> *mut c_void;

    pub fn hermes__WeakObject__Lock(rt: *mut HermesRt, wo: *const c_void) -> HermesValue;

    pub fn hermes__WeakObject__Release(pv: *mut c_void);

    // -----------------------------------------------------------------------
    // HermesRuntime-specific
    // -----------------------------------------------------------------------

    pub fn hermes__IsHermesBytecode(data: *const u8, len: usize) -> bool;
    pub fn hermes__GetBytecodeVersion() -> u32;
    pub fn hermes__PrefetchHermesBytecode(data: *const u8, len: usize);
    pub fn hermes__HermesBytecodeSanityCheck(data: *const u8, len: usize) -> bool;
    /// Like `hermes__HermesBytecodeSanityCheck`, but also reports why the
    /// check failed. `*out_msg` is set to a NUL-terminated message (free with
    /// `hermes__Free`) when the check fails, and to null when it passes or
    /// when the message could not be allocated.
    pub fn hermes__HermesBytecodeSanityCheckMsg(
        data: *const u8,
        len: usize,
        out_msg: *mut *mut c_char,
    ) -> bool;

    // -----------------------------------------------------------------------
    // Compiler: JavaScript to Hermes bytecode, without a runtime
    // -----------------------------------------------------------------------

    /// Fill `out` with the compiler's default options.
    pub fn hermes__CompileOptions__Default(out: *mut HermesCompileOptions);
    /// Compile the UTF-8 JavaScript `source` to Hermes bytecode.
    /// `source_url` names the source in diagnostics and stack traces;
    /// `source_map` (may be null) is a JSON source map of `source`;
    /// `options` may be null for the defaults. Every diagnostic, including
    /// warnings, goes to `on_diagnostic`. Thread-safe: needs no runtime.
    ///
    /// Returns the bytecode (free with [`hermes__Free`]) and writes its
    /// length to `out_len`, or returns null (and writes 0) when compilation
    /// fails; the errors went to `on_diagnostic`.
    pub fn hermes__CompileJS(
        source: *const c_char,
        source_len: usize,
        source_url: *const c_char,
        source_url_len: usize,
        source_map: *const c_char,
        source_map_len: usize,
        options: *const HermesCompileOptions,
        on_diagnostic: Option<HermesCompileDiagnosticCallback>,
        user_data: *mut c_void,
        out_len: *mut usize,
    ) -> *mut u8;

    // Execution time limit
    pub fn hermes__Runtime__WatchTimeLimit(rt: *mut HermesRt, timeout_ms: u32);
    pub fn hermes__Runtime__UnwatchTimeLimit(rt: *mut HermesRt);

    /// Thread-safe interrupt handle. Triggering after the runtime was deleted
    /// is a no-op that returns false.
    pub fn hermes__Runtime__CreateInterruptHandle(rt: *mut HermesRt) -> *mut HermesInterruptHandle;
    pub fn hermes__InterruptHandle__TriggerTimeout(handle: *mut HermesInterruptHandle) -> bool;
    pub fn hermes__InterruptHandle__Delete(handle: *mut HermesInterruptHandle);

    // Sampling profiler
    pub fn hermes__EnableSamplingProfiler() -> bool;
    /// Like `hermes__EnableSamplingProfiler`, but samples at a mean of
    /// `mean_hz_freq` Hz instead of the default 100. The rate must be finite
    /// and positive; Hermes does not validate it.
    pub fn hermes__EnableSamplingProfilerHz(mean_hz_freq: f64) -> bool;
    pub fn hermes__DisableSamplingProfiler();
    /// Returns false if the trace could not be written.
    pub fn hermes__DumpSampledTraceToFile(filename: *const c_char) -> bool;
    /// Returns the sampled trace of every registered runtime as an allocated
    /// string (free with `hermes__Free`), or null on failure.
    pub fn hermes__DumpSampledTraceAlloc(out_len: *mut usize) -> *mut c_char;

    // Fatal handler
    pub fn hermes__SetFatalHandler(handler: Option<HermesFatalHandler>);

    // Bytecode epilogue
    pub fn hermes__GetBytecodeEpilogue(
        data: *const u8,
        len: usize,
        out_epilogue_len: *mut usize,
    ) -> *const u8;

    // Code coverage profiler
    pub fn hermes__IsCodeCoverageProfilerEnabled() -> bool;
    pub fn hermes__EnableCodeCoverageProfiler();
    pub fn hermes__DisableCodeCoverageProfiler();
    /// Returns what the code coverage profiler recorded, for every live
    /// runtime, as an allocated buffer (free with `hermes__Free`), or null on
    /// failure. See `binding.hpp` for the encoding.
    pub fn hermes__GetExecutedFunctionsAlloc(out_len: *mut usize) -> *mut c_char;

    // Per-runtime profiling
    pub fn hermes__Runtime__RegisterForProfiling(rt: *mut HermesRt);
    pub fn hermes__Runtime__UnregisterForProfiling(rt: *mut HermesRt);
    /// Returns this runtime's sampled trace in the format of DevTools'
    /// `Profiler.stop` as an allocated string (free with `hermes__Free`), or
    /// null on failure.
    pub fn hermes__Runtime__SampledTraceToDevToolsJSONAlloc(
        rt: *mut HermesRt,
        out_len: *mut usize,
    ) -> *mut c_char;

    // Load bytecode segment
    pub fn hermes__Runtime__LoadSegment(
        rt: *mut HermesRt,
        data: *const u8,
        len: usize,
        context: *const HermesValue,
    ) -> bool;

    // Unique IDs
    pub fn hermes__Object__GetUniqueID(rt: *mut HermesRt, obj: *const c_void) -> u64;
    pub fn hermes__String__GetUniqueID(rt: *mut HermesRt, str: *const c_void) -> u64;
    pub fn hermes__Symbol__GetUniqueID(rt: *mut HermesRt, sym: *const c_void) -> u64;
    pub fn hermes__BigInt__GetUniqueID(rt: *mut HermesRt, bi: *const c_void) -> u64;
    pub fn hermes__PropNameID__GetUniqueID(rt: *mut HermesRt, pni: *const c_void) -> u64;
    pub fn hermes__Value__GetUniqueID(rt: *mut HermesRt, val: *const HermesValue) -> u64;
    /// Inverse of `GetUniqueID`. Returns an Object pointer value, or null if
    /// `id` does not name a live object, or on failure.
    pub fn hermes__Runtime__GetObjectForID(rt: *mut HermesRt, id: u64) -> *mut c_void;

    /// Bytecode page-access tracking info as an allocated JSON string (free
    /// with `hermes__Free`), or null on failure.
    pub fn hermes__Runtime__GetIOTrackingInfoJSONAlloc(
        rt: *mut HermesRt,
        out_len: *mut usize,
    ) -> *mut c_char;

    // Reset timezone cache
    pub fn hermes__Runtime__ResetTimezoneCache(rt: *mut HermesRt);

    // -----------------------------------------------------------------------
    // GC instrumentation
    // -----------------------------------------------------------------------

    pub fn hermes__Runtime__CollectGarbage(
        rt: *mut HermesRt,
        cause: *const c_char,
        cause_len: usize,
    ) -> bool;

    pub fn hermes__Runtime__GetHeapInfo(
        rt: *mut HermesRt,
        include_expensive: bool,
        cb: HermesHeapInfoCallback,
        user_data: *mut c_void,
    ) -> bool;

    /// `capture_numeric_value` is jsi `HeapSnapshotOptions::captureNumericValue`.
    pub fn hermes__Runtime__CreateSnapshotToFile(
        rt: *mut HermesRt,
        path: *const c_char,
        path_len: usize,
        capture_numeric_value: bool,
    ) -> bool;

    /// The statistics recorded when the runtime was configured with
    /// `gc_should_record_stats`, allocated (free with `hermes__Free`); empty
    /// when it was not. Null on failure.
    pub fn hermes__Runtime__GetRecordedGCStatsAlloc(
        rt: *mut HermesRt,
        out_len: *mut usize,
    ) -> *mut c_char;

    /// Like `hermes__Runtime__CreateSnapshotToFile`, streaming the snapshot
    /// to `cb`.
    pub fn hermes__Runtime__CreateSnapshotToStream(
        rt: *mut HermesRt,
        capture_numeric_value: bool,
        cb: HermesWriteCallback,
        user_data: *mut c_void,
    ) -> bool;

    /// Start heap sampling. Fails while sampling or heap object tracking is
    /// active.
    pub fn hermes__Runtime__StartHeapSampling(rt: *mut HermesRt, sampling_interval: usize) -> bool;
    /// Stop heap sampling and write the profile (JSON) to `cb`. Fails unless
    /// sampling is active.
    pub fn hermes__Runtime__StopHeapSampling(
        rt: *mut HermesRt,
        cb: HermesWriteCallback,
        user_data: *mut c_void,
    ) -> bool;

    /// Start heap object stack-trace tracking. The binding owns `user_data`
    /// from the moment this is called and runs `finalizer` exactly once.
    /// Fails while tracking or heap sampling is active.
    pub fn hermes__Runtime__StartTrackingHeapObjectStackTraces(
        rt: *mut HermesRt,
        cb: Option<HermesHeapFragmentCallback>,
        user_data: *mut c_void,
        finalizer: Option<HermesHeapFragmentFinalizer>,
    ) -> bool;
    /// Stop heap object stack-trace tracking. Fails unless tracking is
    /// active, or if the callback reported a failure (tracking is stopped
    /// regardless).
    pub fn hermes__Runtime__StopTrackingHeapObjectStackTraces(rt: *mut HermesRt) -> bool;

    /// The name of the bridge traffic trace file, allocated (free with
    /// `hermes__Free`), or null on failure. A plain Hermes runtime always
    /// fails.
    pub fn hermes__Runtime__FlushAndDisableBridgeTrafficTraceAlloc(
        rt: *mut HermesRt,
        out_len: *mut usize,
    ) -> *mut c_char;

    /// Fails unless Hermes was built with `HERMESVM_PROFILER_BB`.
    pub fn hermes__Runtime__WriteBasicBlockProfileTraceToFile(
        rt: *mut HermesRt,
        path: *const c_char,
        path_len: usize,
    ) -> bool;

    /// Fails unless Hermes was built with `HERMESVM_PROFILER_OPCODE`.
    pub fn hermes__Runtime__DumpOpcodeStats(
        rt: *mut HermesRt,
        cb: HermesWriteCallback,
        user_data: *mut c_void,
    ) -> bool;

    /// Always fails: Hermes no longer has an external profiler.
    pub fn hermes__Runtime__DumpProfilerSymbolsToFile(
        rt: *mut HermesRt,
        path: *const c_char,
        path_len: usize,
    ) -> bool;

    // -----------------------------------------------------------------------
    // Errors
    // -----------------------------------------------------------------------

    /// Create an Error object of the given `HermesErrorKind_*` kind with the
    /// given message (a String). Returns an Object, or null on failure.
    pub fn hermes__Runtime__CreateError(
        rt: *mut HermesRt,
        kind: i32,
        message: *const c_void,
    ) -> *mut c_void;

    // -----------------------------------------------------------------------
    // String / Value / Array / ArrayBuffer additions
    // -----------------------------------------------------------------------

    /// Length of the string in UTF-16 code units (JS `str.length`).
    pub fn hermes__String__Length(
        rt: *mut HermesRt,
        str: *const c_void,
        out_len: *mut usize,
    ) -> bool;

    /// True iff `Number.isInteger(value)` would return true.
    pub fn hermes__Value__IsInteger(val: *const HermesValue) -> bool;

    /// Append values to the array (JS `arr.push(...)`). Writes the new length.
    pub fn hermes__Array__Push(
        rt: *mut HermesRt,
        arr: *const c_void,
        vals: *const HermesValue,
        count: usize,
        out_len: *mut usize,
    ) -> bool;

    pub fn hermes__ArrayBuffer__IsDetached(
        rt: *mut HermesRt,
        buf: *const c_void,
        out_detached: *mut bool,
    ) -> bool;

    /// Returns the MutableBuffer backing an external ArrayBuffer, or null.
    pub fn hermes__ArrayBuffer__TryGetMutableBuffer(
        rt: *mut HermesRt,
        buf: *const c_void,
    ) -> *mut HermesMutableBuffer;

    pub fn hermes__MutableBuffer__Size(buf: *const HermesMutableBuffer) -> usize;
    pub fn hermes__MutableBuffer__Data(buf: *mut HermesMutableBuffer) -> *mut u8;
    pub fn hermes__MutableBuffer__Delete(buf: *mut HermesMutableBuffer);

    // -----------------------------------------------------------------------
    // TypedArray / Uint8Array (both are Objects; release with Object release)
    // -----------------------------------------------------------------------

    pub fn hermes__Object__IsTypedArray(rt: *mut HermesRt, obj: *const c_void) -> bool;
    pub fn hermes__Object__IsUint8Array(rt: *mut HermesRt, obj: *const c_void) -> bool;

    /// Returns an ArrayBuffer, or null on failure.
    pub fn hermes__TypedArray__Buffer(rt: *mut HermesRt, ta: *const c_void) -> *mut c_void;
    pub fn hermes__TypedArray__ByteOffset(
        rt: *mut HermesRt,
        ta: *const c_void,
        out: *mut usize,
    ) -> bool;
    pub fn hermes__TypedArray__ByteLength(
        rt: *mut HermesRt,
        ta: *const c_void,
        out: *mut usize,
    ) -> bool;
    pub fn hermes__TypedArray__Length(
        rt: *mut HermesRt,
        ta: *const c_void,
        out: *mut usize,
    ) -> bool;

    pub fn hermes__Uint8Array__New(rt: *mut HermesRt, length: usize) -> *mut c_void;
    pub fn hermes__Uint8Array__NewWithBuffer(
        rt: *mut HermesRt,
        buf: *const c_void,
        offset: usize,
        length: usize,
    ) -> *mut c_void;

    // -----------------------------------------------------------------------
    // Event loop control
    // -----------------------------------------------------------------------

    /// Install an event loop control, replacing any previous one. The runtime
    /// uses it to schedule work such as idle-time GC.
    pub fn hermes__Runtime__SetEventLoopControl(
        rt: *mut HermesRt,
        schedule_cb: HermesScheduleTaskCallback,
        register_cb: Option<HermesRegisterTaskQueueSourceCallback>,
        unregister_cb: Option<HermesUnregisterTaskQueueSourceCallback>,
        user_data: *mut c_void,
        finalizer: Option<HermesEventLoopControlFinalizer>,
    ) -> bool;

    /// Remove the event loop control, if any.
    pub fn hermes__Runtime__ClearEventLoopControl(rt: *mut HermesRt);

    /// Returns the user data of the event loop control the runtime currently
    /// uses and writes the finalizer it was installed with, or returns null
    /// (and writes `None`) if there is none.
    pub fn hermes__Runtime__GetEventLoopControl(
        rt: *mut HermesRt,
        out_finalizer: *mut Option<HermesEventLoopControlFinalizer>,
    ) -> *mut c_void;

    /// Run a scheduled task on the runtime that scheduled it. Does not free it.
    pub fn hermes__Task__Run(rt: *mut HermesRt, task: *mut HermesTask) -> bool;
    pub fn hermes__Task__Delete(task: *mut HermesTask);
}
