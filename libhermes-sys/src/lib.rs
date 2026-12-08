//! Stable C bindings for Hermes JavaScript engine (rusty_v8 style).
//!
//! This crate provides flat `extern "C"` functions wrapping the Hermes JSI
//! C++ API. Pointer types (String, Object, etc.) are represented as opaque
//! `*mut c_void` handles that must be explicitly released.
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
//!             url.as_ptr() as *const i8,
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

/// Standard JS error types, for `hermes__Runtime__CreateError`.
pub const HermesErrorKind_Error: i32 = 0;
pub const HermesErrorKind_EvalError: i32 = 1;
pub const HermesErrorKind_RangeError: i32 = 2;
pub const HermesErrorKind_ReferenceError: i32 = 3;
pub const HermesErrorKind_SyntaxError: i32 = 4;
pub const HermesErrorKind_TypeError: i32 = 5;
pub const HermesErrorKind_URIError: i32 = 6;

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
    pub pointer: *mut std::ffi::c_void,
}

/// Runtime configuration options.
#[repr(C)]
pub struct HermesRuntimeConfig {
    pub enable_eval: bool,
    pub es6_proxy: bool,
    pub intl: bool,
    pub microtask_queue: bool,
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
}

/// Fatal handler callback signature.
pub type HermesFatalHandler = unsafe extern "C" fn(msg: *const u8, len: usize);

/// Host function callback signature.
pub type HermesHostFunctionCallback = unsafe extern "C" fn(
    rt: *mut HermesRt,
    this_val: *const HermesValue,
    args: *const HermesValue,
    arg_count: usize,
    user_data: *mut std::ffi::c_void,
) -> HermesValue;

/// Called when a host function's closure is garbage collected.
pub type HermesHostFunctionFinalizer = unsafe extern "C" fn(user_data: *mut std::ffi::c_void);

/// HostObject get callback. `name` is a borrowed PropNameID.
pub type HermesHostObjectGetCallback = unsafe extern "C" fn(
    rt: *mut HermesRt,
    name: *const std::ffi::c_void,
    user_data: *mut std::ffi::c_void,
) -> HermesValue;

/// HostObject set callback. `name` and `value` are borrowed.
pub type HermesHostObjectSetCallback = unsafe extern "C" fn(
    rt: *mut HermesRt,
    name: *const std::ffi::c_void,
    value: *const HermesValue,
    user_data: *mut std::ffi::c_void,
);

/// HostObject getPropertyNames callback.
/// Returns a malloc'd array of owned PropNameID pointers.
/// Sets `*out_count` to the number of entries.
pub type HermesHostObjectGetPropertyNamesCallback =
    unsafe extern "C" fn(
        rt: *mut HermesRt,
        out_count: *mut usize,
        user_data: *mut std::ffi::c_void,
    ) -> *mut *mut std::ffi::c_void;

/// Called when a HostObject is garbage collected.
pub type HermesHostObjectFinalizer = unsafe extern "C" fn(user_data: *mut std::ffi::c_void);

/// Called when NativeState is released.
pub type HermesNativeStateFinalizer = unsafe extern "C" fn(data: *mut std::ffi::c_void);

/// Event loop control: schedule a task. Takes ownership of `task`, which must
/// eventually be run with `hermes__Task__Run` and/or freed with
/// `hermes__Task__Delete`. May be called from any thread.
pub type HermesScheduleTaskCallback =
    unsafe extern "C" fn(task: *mut HermesTask, user_data: *mut std::ffi::c_void);

/// Event loop control: register a task queue source and return its ID.
pub type HermesRegisterTaskQueueSourceCallback =
    unsafe extern "C" fn(user_data: *mut std::ffi::c_void) -> u64;

/// Event loop control: unregister a task queue source.
pub type HermesUnregisterTaskQueueSourceCallback =
    unsafe extern "C" fn(source_id: u64, user_data: *mut std::ffi::c_void);

/// Called when an event loop control is released.
pub type HermesEventLoopControlFinalizer = unsafe extern "C" fn(user_data: *mut std::ffi::c_void);

unsafe extern "C" {
    // -----------------------------------------------------------------------
    // Runtime lifecycle
    // -----------------------------------------------------------------------

    pub fn hermes__Runtime__New() -> *mut HermesRt;
    pub fn hermes__Runtime__NewWithConfig(cfg: *const HermesRuntimeConfig) -> *mut HermesRt;
    pub fn hermes__Runtime__Delete(rt: *mut HermesRt);

    pub fn hermes__Runtime__HasPendingError(rt: *const HermesRt) -> bool;
    pub fn hermes__Runtime__GetAndClearError(rt: *mut HermesRt) -> HermesValue;
    /// Returns a malloc'd C string the caller must free, or null.
    pub fn hermes__Runtime__GetAndClearErrorMessage(rt: *mut HermesRt) -> *const c_char;

    /// Set a pending error message on the runtime (for trampoline error propagation).
    pub fn hermes__Runtime__SetPendingErrorMessage(rt: *mut HermesRt, msg: *const u8, len: usize);

    pub fn hermes__Runtime__Global(rt: *mut HermesRt) -> *mut std::ffi::c_void;

    pub fn hermes__Runtime__Description(
        rt: *mut HermesRt,
        buf: *mut c_char,
        buf_len: usize,
    ) -> usize;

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

    pub fn hermes__Runtime__QueueMicrotask(
        rt: *mut HermesRt,
        func: *const std::ffi::c_void,
    ) -> bool;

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
    // Scope
    // -----------------------------------------------------------------------

    pub fn hermes__Scope__New(rt: *mut HermesRt) -> *mut std::ffi::c_void;
    pub fn hermes__Scope__Delete(scope: *mut std::ffi::c_void);

    // -----------------------------------------------------------------------
    // String
    // -----------------------------------------------------------------------

    pub fn hermes__String__CreateFromUtf8(
        rt: *mut HermesRt,
        utf8: *const u8,
        len: usize,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__String__CreateFromAscii(
        rt: *mut HermesRt,
        ascii: *const c_char,
        len: usize,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__String__ToUtf8(
        rt: *mut HermesRt,
        str: *const std::ffi::c_void,
        buf: *mut c_char,
        buf_len: usize,
    ) -> usize;

    pub fn hermes__String__StrictEquals(
        rt: *mut HermesRt,
        a: *const std::ffi::c_void,
        b: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__String__Release(pv: *mut std::ffi::c_void);

    // -----------------------------------------------------------------------
    // PropNameID
    // -----------------------------------------------------------------------

    pub fn hermes__PropNameID__ForAscii(
        rt: *mut HermesRt,
        str: *const c_char,
        len: usize,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__PropNameID__ForUtf8(
        rt: *mut HermesRt,
        utf8: *const u8,
        len: usize,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__PropNameID__ForString(
        rt: *mut HermesRt,
        str: *const std::ffi::c_void,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__PropNameID__ForSymbol(
        rt: *mut HermesRt,
        sym: *const std::ffi::c_void,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__PropNameID__ToUtf8(
        rt: *mut HermesRt,
        pni: *const std::ffi::c_void,
        buf: *mut c_char,
        buf_len: usize,
    ) -> usize;

    pub fn hermes__PropNameID__Equals(
        rt: *mut HermesRt,
        a: *const std::ffi::c_void,
        b: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__PropNameID__Release(pv: *mut std::ffi::c_void);

    // -----------------------------------------------------------------------
    // Object
    // -----------------------------------------------------------------------

    pub fn hermes__Object__New(rt: *mut HermesRt) -> *mut std::ffi::c_void;

    pub fn hermes__Object__GetProperty__String(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const std::ffi::c_void,
    ) -> HermesValue;

    pub fn hermes__Object__GetProperty__PropNameID(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const std::ffi::c_void,
    ) -> HermesValue;

    pub fn hermes__Object__SetProperty__String(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const std::ffi::c_void,
        val: *const HermesValue,
    ) -> bool;

    pub fn hermes__Object__SetProperty__PropNameID(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const std::ffi::c_void,
        val: *const HermesValue,
    ) -> bool;

    pub fn hermes__Object__HasProperty__String(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__Object__HasProperty__PropNameID(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__Object__GetPropertyNames(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__Object__IsArray(rt: *mut HermesRt, obj: *const std::ffi::c_void) -> bool;

    pub fn hermes__Object__IsFunction(rt: *mut HermesRt, obj: *const std::ffi::c_void) -> bool;

    pub fn hermes__Object__IsArrayBuffer(rt: *mut HermesRt, obj: *const std::ffi::c_void) -> bool;

    pub fn hermes__Object__StrictEquals(
        rt: *mut HermesRt,
        a: *const std::ffi::c_void,
        b: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__Object__InstanceOf(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        func: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__Object__SetExternalMemoryPressure(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        amount: usize,
    );

    pub fn hermes__Object__HasNativeState(rt: *mut HermesRt, obj: *const std::ffi::c_void) -> bool;

    pub fn hermes__Object__GetNativeState(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__Object__SetNativeState(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        data: *mut std::ffi::c_void,
        finalizer: HermesNativeStateFinalizer,
    );

    pub fn hermes__Object__CreateFromHostObject(
        rt: *mut HermesRt,
        get_cb: HermesHostObjectGetCallback,
        set_cb: HermesHostObjectSetCallback,
        get_names_cb: HermesHostObjectGetPropertyNamesCallback,
        user_data: *mut std::ffi::c_void,
        finalizer: HermesHostObjectFinalizer,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__Object__GetHostObject(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__Object__IsHostObject(rt: *mut HermesRt, obj: *const std::ffi::c_void) -> bool;

    // Delete property
    pub fn hermes__Object__DeleteProperty__String(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__Object__DeleteProperty__PropNameID(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__Object__DeleteProperty__Value(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const HermesValue,
    ) -> bool;

    // Computed property access (Value key)
    pub fn hermes__Object__GetProperty__Value(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const HermesValue,
    ) -> HermesValue;

    pub fn hermes__Object__SetProperty__Value(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const HermesValue,
        val: *const HermesValue,
    ) -> bool;

    pub fn hermes__Object__HasProperty__Value(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        name: *const HermesValue,
    ) -> bool;

    // Prototype operations
    pub fn hermes__Object__CreateWithPrototype(
        rt: *mut HermesRt,
        prototype: *const HermesValue,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__Object__SetPrototype(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
        prototype: *const HermesValue,
    ) -> bool;

    pub fn hermes__Object__GetPrototype(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
    ) -> HermesValue;

    pub fn hermes__Object__Release(pv: *mut std::ffi::c_void);

    // -----------------------------------------------------------------------
    // Array
    // -----------------------------------------------------------------------

    pub fn hermes__Array__New(rt: *mut HermesRt, length: usize) -> *mut std::ffi::c_void;

    pub fn hermes__Array__Size(rt: *mut HermesRt, arr: *const std::ffi::c_void) -> usize;

    pub fn hermes__Array__GetValueAtIndex(
        rt: *mut HermesRt,
        arr: *const std::ffi::c_void,
        index: usize,
    ) -> HermesValue;

    pub fn hermes__Array__SetValueAtIndex(
        rt: *mut HermesRt,
        arr: *const std::ffi::c_void,
        index: usize,
        val: *const HermesValue,
    ) -> bool;

    pub fn hermes__Array__Release(pv: *mut std::ffi::c_void);

    // -----------------------------------------------------------------------
    // ArrayBuffer
    // -----------------------------------------------------------------------

    pub fn hermes__ArrayBuffer__New(rt: *mut HermesRt, size: usize) -> *mut std::ffi::c_void;

    pub fn hermes__ArrayBuffer__Size(rt: *mut HermesRt, buf: *const std::ffi::c_void) -> usize;

    pub fn hermes__ArrayBuffer__Data(rt: *mut HermesRt, buf: *const std::ffi::c_void) -> *mut u8;

    // -----------------------------------------------------------------------
    // Function
    // -----------------------------------------------------------------------

    pub fn hermes__Function__Call(
        rt: *mut HermesRt,
        func: *const std::ffi::c_void,
        this_val: *const HermesValue,
        args: *const HermesValue,
        argc: usize,
    ) -> HermesValue;

    pub fn hermes__Function__CallAsConstructor(
        rt: *mut HermesRt,
        func: *const std::ffi::c_void,
        args: *const HermesValue,
        argc: usize,
    ) -> HermesValue;

    pub fn hermes__Function__CreateFromHostFunction(
        rt: *mut HermesRt,
        name: *const std::ffi::c_void,
        param_count: u32,
        callback: HermesHostFunctionCallback,
        user_data: *mut std::ffi::c_void,
        finalizer: HermesHostFunctionFinalizer,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__Function__IsHostFunction(
        rt: *mut HermesRt,
        func: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__Function__Release(pv: *mut std::ffi::c_void);

    // -----------------------------------------------------------------------
    // Value
    // -----------------------------------------------------------------------

    pub fn hermes__Value__Release(val: *mut HermesValue);

    pub fn hermes__Value__StrictEquals(
        rt: *mut HermesRt,
        a: *const HermesValue,
        b: *const HermesValue,
    ) -> bool;

    pub fn hermes__Value__ToString(
        rt: *mut HermesRt,
        val: *const HermesValue,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__Value__Clone(rt: *mut HermesRt, val: *const HermesValue) -> HermesValue;

    // -----------------------------------------------------------------------
    // Symbol
    // -----------------------------------------------------------------------

    pub fn hermes__Symbol__ToString(
        rt: *mut HermesRt,
        sym: *const std::ffi::c_void,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__Symbol__StrictEquals(
        rt: *mut HermesRt,
        a: *const std::ffi::c_void,
        b: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__Symbol__Release(pv: *mut std::ffi::c_void);

    // -----------------------------------------------------------------------
    // BigInt
    // -----------------------------------------------------------------------

    pub fn hermes__BigInt__FromInt64(rt: *mut HermesRt, val: i64) -> *mut std::ffi::c_void;

    pub fn hermes__BigInt__FromUint64(rt: *mut HermesRt, val: u64) -> *mut std::ffi::c_void;

    pub fn hermes__BigInt__IsInt64(rt: *mut HermesRt, bi: *const std::ffi::c_void) -> bool;

    pub fn hermes__BigInt__IsUint64(rt: *mut HermesRt, bi: *const std::ffi::c_void) -> bool;

    pub fn hermes__BigInt__Truncate(rt: *mut HermesRt, bi: *const std::ffi::c_void) -> u64;

    pub fn hermes__BigInt__GetInt64(rt: *mut HermesRt, bi: *const std::ffi::c_void) -> i64;

    pub fn hermes__BigInt__ToString(
        rt: *mut HermesRt,
        bi: *const std::ffi::c_void,
        radix: i32,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__BigInt__StrictEquals(
        rt: *mut HermesRt,
        a: *const std::ffi::c_void,
        b: *const std::ffi::c_void,
    ) -> bool;

    pub fn hermes__BigInt__Release(pv: *mut std::ffi::c_void);

    // -----------------------------------------------------------------------
    // WeakObject
    // -----------------------------------------------------------------------

    pub fn hermes__WeakObject__Create(
        rt: *mut HermesRt,
        obj: *const std::ffi::c_void,
    ) -> *mut std::ffi::c_void;

    pub fn hermes__WeakObject__Lock(rt: *mut HermesRt, wo: *const std::ffi::c_void) -> HermesValue;

    pub fn hermes__WeakObject__Release(pv: *mut std::ffi::c_void);

    // -----------------------------------------------------------------------
    // HermesRuntime-specific
    // -----------------------------------------------------------------------

    pub fn hermes__IsHermesBytecode(data: *const u8, len: usize) -> bool;
    pub fn hermes__GetBytecodeVersion() -> u32;
    pub fn hermes__PrefetchHermesBytecode(data: *const u8, len: usize);
    pub fn hermes__HermesBytecodeSanityCheck(data: *const u8, len: usize) -> bool;

    // Execution time limit
    pub fn hermes__Runtime__WatchTimeLimit(rt: *mut HermesRt, timeout_ms: u32);
    pub fn hermes__Runtime__UnwatchTimeLimit(rt: *mut HermesRt);
    pub fn hermes__Runtime__AsyncTriggerTimeout(rt: *mut HermesRt);

    // Sampling profiler
    pub fn hermes__EnableSamplingProfiler();
    pub fn hermes__DisableSamplingProfiler();
    pub fn hermes__DumpSampledTraceToFile(filename: *const c_char);

    // Fatal handler
    pub fn hermes__SetFatalHandler(handler: HermesFatalHandler);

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

    // Per-runtime profiling
    pub fn hermes__Runtime__RegisterForProfiling(rt: *mut HermesRt);
    pub fn hermes__Runtime__UnregisterForProfiling(rt: *mut HermesRt);

    // Load bytecode segment
    pub fn hermes__Runtime__LoadSegment(
        rt: *mut HermesRt,
        data: *const u8,
        len: usize,
        context: *const HermesValue,
    ) -> bool;

    // Unique IDs
    pub fn hermes__Object__GetUniqueID(rt: *mut HermesRt, obj: *const std::ffi::c_void) -> u64;

    pub fn hermes__String__GetUniqueID(rt: *mut HermesRt, str: *const std::ffi::c_void) -> u64;

    pub fn hermes__Symbol__GetUniqueID(rt: *mut HermesRt, sym: *const std::ffi::c_void) -> u64;

    pub fn hermes__BigInt__GetUniqueID(rt: *mut HermesRt, bi: *const std::ffi::c_void) -> u64;

    pub fn hermes__PropNameID__GetUniqueID(rt: *mut HermesRt, pni: *const std::ffi::c_void) -> u64;

    pub fn hermes__Value__GetUniqueID(rt: *mut HermesRt, val: *const HermesValue) -> u64;

    // Reset timezone cache
    pub fn hermes__Runtime__ResetTimezoneCache(rt: *mut HermesRt);

    // -----------------------------------------------------------------------
    // Errors
    // -----------------------------------------------------------------------

    /// Create an Error object of the given `HermesErrorKind_*` kind with the
    /// given message (a String). Returns an Object, or null on failure.
    pub fn hermes__Runtime__CreateError(
        rt: *mut HermesRt,
        kind: i32,
        message: *const std::ffi::c_void,
    ) -> *mut std::ffi::c_void;

    // -----------------------------------------------------------------------
    // String / Value / Array / ArrayBuffer additions
    // -----------------------------------------------------------------------

    /// Length of the string in UTF-16 code units (JS `str.length`).
    pub fn hermes__String__Length(
        rt: *mut HermesRt,
        str: *const std::ffi::c_void,
        out_len: *mut usize,
    ) -> bool;

    /// True iff `Number.isInteger(value)` would return true.
    pub fn hermes__Value__IsInteger(val: *const HermesValue) -> bool;

    /// Append values to the array (JS `arr.push(...)`). Writes the new length.
    pub fn hermes__Array__Push(
        rt: *mut HermesRt,
        arr: *const std::ffi::c_void,
        vals: *const HermesValue,
        count: usize,
        out_len: *mut usize,
    ) -> bool;

    pub fn hermes__ArrayBuffer__IsDetached(
        rt: *mut HermesRt,
        buf: *const std::ffi::c_void,
        out_detached: *mut bool,
    ) -> bool;

    /// Returns the MutableBuffer backing an external ArrayBuffer, or null.
    pub fn hermes__ArrayBuffer__TryGetMutableBuffer(
        rt: *mut HermesRt,
        buf: *const std::ffi::c_void,
    ) -> *mut HermesMutableBuffer;

    pub fn hermes__MutableBuffer__Size(buf: *const HermesMutableBuffer) -> usize;
    pub fn hermes__MutableBuffer__Data(buf: *mut HermesMutableBuffer) -> *mut u8;
    pub fn hermes__MutableBuffer__Delete(buf: *mut HermesMutableBuffer);

    // -----------------------------------------------------------------------
    // TypedArray / Uint8Array (both are Objects; release with Object release)
    // -----------------------------------------------------------------------

    pub fn hermes__Object__IsTypedArray(rt: *mut HermesRt, obj: *const std::ffi::c_void) -> bool;
    pub fn hermes__Object__IsUint8Array(rt: *mut HermesRt, obj: *const std::ffi::c_void) -> bool;

    /// Returns an ArrayBuffer, or null on failure.
    pub fn hermes__TypedArray__Buffer(
        rt: *mut HermesRt,
        ta: *const std::ffi::c_void,
    ) -> *mut std::ffi::c_void;
    pub fn hermes__TypedArray__ByteOffset(
        rt: *mut HermesRt,
        ta: *const std::ffi::c_void,
        out: *mut usize,
    ) -> bool;
    pub fn hermes__TypedArray__ByteLength(
        rt: *mut HermesRt,
        ta: *const std::ffi::c_void,
        out: *mut usize,
    ) -> bool;
    pub fn hermes__TypedArray__Length(
        rt: *mut HermesRt,
        ta: *const std::ffi::c_void,
        out: *mut usize,
    ) -> bool;

    pub fn hermes__Uint8Array__New(rt: *mut HermesRt, length: usize) -> *mut std::ffi::c_void;
    pub fn hermes__Uint8Array__NewWithBuffer(
        rt: *mut HermesRt,
        buf: *const std::ffi::c_void,
        offset: usize,
        length: usize,
    ) -> *mut std::ffi::c_void;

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
        user_data: *mut std::ffi::c_void,
        finalizer: Option<HermesEventLoopControlFinalizer>,
    ) -> bool;

    /// Remove the event loop control, if any.
    pub fn hermes__Runtime__ClearEventLoopControl(rt: *mut HermesRt);

    /// Run a scheduled task on the runtime that scheduled it. Does not free it.
    pub fn hermes__Task__Run(rt: *mut HermesRt, task: *mut HermesTask) -> bool;
    pub fn hermes__Task__Delete(task: *mut HermesTask);
}
