// Stable C bindings for Hermes JavaScript engine (rusty_v8 style).
// This header declares a flat extern "C" API wrapping the JSI C++ interface.
//
// Error model: every function that can fail records the failure on the
// runtime (a pending JS value and/or a pending message plus optional stack)
// and returns a sentinel (undefined / NULL / false). Callers must check
// hermes__Runtime__HasPendingError after any fallible call and drain it with
// the GetAndClear* functions. No C++ exception ever crosses this boundary.

#ifndef HERMES_BINDING_HPP
#define HERMES_BINDING_HPP

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Opaque runtime handle. Wraps HermesRuntime + exception state.
typedef struct HermesRt HermesRt;

// Value kind enum, mirrors jsi::Value::ValueKind.
enum HermesValueKind {
  HermesValueKind_Undefined = 0,
  HermesValueKind_Null = 1,
  HermesValueKind_Boolean = 2,
  HermesValueKind_Number = 3,
  HermesValueKind_Symbol = 4,
  HermesValueKind_BigInt = 5,
  HermesValueKind_String = 6,
  HermesValueKind_Object = 7,
};

// C-compatible tagged union mirroring jsi::Value.
// Pointer kinds hold a PointerValue* that must be released.
struct HermesValue {
  enum HermesValueKind kind;
  union {
    bool boolean;
    double number;
    void* pointer; // jsi::Runtime::PointerValue*, needs explicit release
  } data;
};

// HostFunction callback signature.
// Returns an OWNED HermesValue. To raise a JS exception, set a pending error
// on the runtime (hermes__Runtime__SetPendingErrorValue or
// hermes__Runtime__SetPendingErrorMessage) and return undefined; the binding
// converts it into a thrown JS exception.
typedef struct HermesValue (*HermesHostFunctionCallback)(
    HermesRt* rt,
    const struct HermesValue* this_val,
    const struct HermesValue* args,
    size_t arg_count,
    void* user_data);

// Called when the host function is garbage collected. The binding owns
// user_data from the moment CreateFromHostFunction is called: on failure the
// finalizer has already run by the time NULL is returned.
typedef void (*HermesHostFunctionFinalizer)(void* user_data);

// HostObject callback signatures. The same pending-error convention applies.
typedef struct HermesValue (*HermesHostObjectGetCallback)(
    HermesRt* rt,
    const void* name,  // borrowed PropNameID
    void* user_data);

typedef void (*HermesHostObjectSetCallback)(
    HermesRt* rt,
    const void* name,  // borrowed PropNameID
    const struct HermesValue* value,
    void* user_data);

// Returns an array of owned PropNameID pointers allocated with
// hermes__Alloc (or NULL when *out_count is 0). The binding frees it.
typedef void** (*HermesHostObjectGetPropertyNamesCallback)(
    HermesRt* rt,
    size_t* out_count,
    void* user_data);

// Same ownership rule as HermesHostFunctionFinalizer.
typedef void (*HermesHostObjectFinalizer)(void* user_data);

// NativeState finalizer.
typedef void (*HermesNativeStateFinalizer)(void* data);

// Opaque PreparedJavaScript handle.
typedef struct HermesPreparedJs HermesPreparedJs;

// Opaque handle to a jsi::MutableBuffer shared with an ArrayBuffer.
typedef struct HermesMutableBuffer HermesMutableBuffer;

// Opaque handle to a task scheduled by the runtime via the event loop control.
typedef struct HermesTask HermesTask;

// Opaque, thread-safe handle used to interrupt a running runtime.
typedef struct HermesInterruptHandle HermesInterruptHandle;

// Event loop control callbacks (mirror jsi IEventLoopControl).
// The schedule callback takes ownership of the task: it must eventually run
// it with hermes__Task__Run and/or free it with hermes__Task__Delete.
typedef void (*HermesScheduleTaskCallback)(HermesTask* task, void* user_data);
typedef uint64_t (*HermesRegisterTaskQueueSourceCallback)(void* user_data);
typedef void (*HermesUnregisterTaskQueueSourceCallback)(
    uint64_t source_id,
    void* user_data);
typedef void (*HermesEventLoopControlFinalizer)(void* user_data);

// Heap info callback: invoked once per (key, value) entry.
typedef void (*HermesHeapInfoCallback)(
    const char* key,
    size_t key_len,
    int64_t value,
    void* user_data);

// Output sink for the instrumentation calls that write to a std::ostream.
// Invoked zero or more times with consecutive chunks of the output. Returns
// false to report a failure: the callback is not invoked again and the call
// it was passed to fails.
typedef bool (*HermesWriteCallback)(
    const char* data,
    size_t len,
    void* user_data);

// One entry of a heap object tracking update (jsi HeapStatsUpdate): the
// index of a fragment (all objects allocated within one time slice), the
// number of objects in it and the number of bytes they use.
struct HermesHeapStatsUpdate {
  uint64_t fragment_index;
  uint64_t num_objects;
  uint64_t num_bytes;
};

// Heap object tracking callback: invoked on the runtime's thread, while the
// engine is in the middle of an allocation, so it must not call back into
// the runtime. `stats` is borrowed for the duration of the call. Returns
// false to report a failure: the callback is not invoked again and
// hermes__Runtime__StopTrackingHeapObjectStackTraces fails.
typedef bool (*HermesHeapFragmentCallback)(
    uint64_t last_seen_object_id,
    uint64_t timestamp_us,
    const struct HermesHeapStatsUpdate* stats,
    size_t stats_len,
    void* user_data);

// Same ownership rule as HermesHostFunctionFinalizer: runs exactly once, when
// tracking stops, when the runtime is destroyed, or when starting fails.
typedef void (*HermesHeapFragmentFinalizer)(void* user_data);

// Standard JS error types, for hermes__Runtime__CreateError.
enum HermesErrorKind {
  HermesErrorKind_Error = 0,
  HermesErrorKind_EvalError = 1,
  HermesErrorKind_RangeError = 2,
  HermesErrorKind_ReferenceError = 3,
  HermesErrorKind_SyntaxError = 4,
  HermesErrorKind_TypeError = 5,
  HermesErrorKind_URIError = 6,
};

// ---------------------------------------------------------------------------
// Runtime configuration
// ---------------------------------------------------------------------------

struct HermesRuntimeConfig {
  bool enable_eval;
  bool es6_proxy;
  bool intl;
  bool enable_generator;
  bool enable_block_scoping;
  bool enable_hermes_internal;
  bool enable_hermes_internal_test_methods;
  unsigned max_num_registers;
  bool enable_jit;
  bool force_jit;
  unsigned jit_threshold;
  unsigned jit_memory_limit;
  bool enable_async_generators;
  unsigned bytecode_warmup_percent;
  bool randomize_memory_layout;
  bool idle_time_gc;
  // GC configuration. A size of 0 means "Hermes default".
  size_t gc_init_heap_size;
  size_t gc_max_heap_size;
  const char* gc_name; // may be NULL; borrowed for the duration of the call
  size_t gc_name_len;
  bool gc_should_record_stats;
};

// Fill `out` with the engine's default configuration.
void hermes__RuntimeConfig__Default(struct HermesRuntimeConfig* out);

// Fatal handler callback signature.
typedef void (*HermesFatalHandler)(const char* msg, size_t len);

// ---------------------------------------------------------------------------
// Memory helpers (pair every buffer returned by this library with
// hermes__Free; pass buffers into it allocated with hermes__Alloc).
// ---------------------------------------------------------------------------

void* hermes__Alloc(size_t size);
void hermes__Free(void* ptr);

// ---------------------------------------------------------------------------
// Runtime lifecycle
// ---------------------------------------------------------------------------

HermesRt* hermes__Runtime__New(void);
HermesRt* hermes__Runtime__NewWithConfig(const struct HermesRuntimeConfig* cfg);
void hermes__Runtime__Delete(HermesRt* rt);

// Liveness of a runtime, for handles that outlive a borrow of it. A liveness
// handle reports false once the runtime has been deleted, and stays valid
// until it is deleted itself.
typedef struct HermesRuntimeAlive HermesRuntimeAlive;
HermesRuntimeAlive* hermes__Runtime__AliveHandle(HermesRt* rt);
HermesRuntimeAlive* hermes__RuntimeAlive__Clone(const HermesRuntimeAlive* handle);
bool hermes__RuntimeAlive__IsAlive(const HermesRuntimeAlive* handle);
void hermes__RuntimeAlive__Delete(HermesRuntimeAlive* handle);

// Exception state
bool hermes__Runtime__HasPendingError(const HermesRt* rt);
// Returns the pending thrown JS value (owned), or undefined if none.
struct HermesValue hermes__Runtime__GetAndClearError(HermesRt* rt);
// Returns the pending message (allocated, free with hermes__Free), or NULL.
char* hermes__Runtime__GetAndClearErrorMessage(HermesRt* rt);
// Returns the pending JS stack (allocated, free with hermes__Free), or NULL.
char* hermes__Runtime__GetAndClearErrorStack(HermesRt* rt);
// Set a pending native error message (copied).
void hermes__Runtime__SetPendingErrorMessage(
    HermesRt* rt,
    const char* msg,
    size_t len);
// Set a pending thrown JS value. Takes ownership of `val`.
void hermes__Runtime__SetPendingErrorValue(
    HermesRt* rt,
    struct HermesValue* val);

// Last exception: the most recently drained thrown value, retained so the
// embedder can inspect it after an error was reported.
void hermes__Runtime__SetLastException(HermesRt* rt, struct HermesValue* val);
bool hermes__Runtime__TakeLastException(HermesRt* rt, struct HermesValue* out);

// Global object (returns Object PointerValue*, or NULL on failure).
void* hermes__Runtime__Global(HermesRt* rt);

// Runtime info. The description is allocated (free with hermes__Free); NULL
// on failure.
char* hermes__Runtime__DescriptionAlloc(HermesRt* rt, size_t* out_len);
bool hermes__Runtime__IsInspectable(HermesRt* rt);

// ---------------------------------------------------------------------------
// Evaluate
// ---------------------------------------------------------------------------

struct HermesValue hermes__Runtime__EvaluateJavaScript(
    HermesRt* rt,
    const uint8_t* data,
    size_t len,
    const char* source_url,
    size_t source_url_len);

// Returns: 1 = drained, 0 = more work, -1 = error (check pending error)
int hermes__Runtime__DrainMicrotasks(HermesRt* rt, int max_hint);

// Queue a microtask (function) for later execution.
bool hermes__Runtime__QueueMicrotask(HermesRt* rt, const void* func);

// Parse JSON into a JS value.
struct HermesValue hermes__Runtime__CreateValueFromJsonUtf8(
    HermesRt* rt,
    const uint8_t* json,
    size_t len);

// Evaluate JS with an associated source map for stack traces.
struct HermesValue hermes__Runtime__EvaluateJavaScriptWithSourceMap(
    HermesRt* rt,
    const uint8_t* data,
    size_t len,
    const uint8_t* source_map,
    size_t source_map_len,
    const char* source_url,
    size_t source_url_len);

// ---------------------------------------------------------------------------
// PreparedJavaScript
// ---------------------------------------------------------------------------

HermesPreparedJs* hermes__Runtime__PrepareJavaScript(
    HermesRt* rt,
    const uint8_t* data,
    size_t len,
    const char* source_url,
    size_t source_url_len);

struct HermesValue hermes__Runtime__EvaluatePreparedJavaScript(
    HermesRt* rt,
    const HermesPreparedJs* prepared);

void hermes__PreparedJavaScript__Delete(HermesPreparedJs* prepared);

// ---------------------------------------------------------------------------
// String
// ---------------------------------------------------------------------------

void* hermes__String__CreateFromUtf8(
    HermesRt* rt,
    const uint8_t* utf8,
    size_t len);

void* hermes__String__CreateFromAscii(
    HermesRt* rt,
    const char* ascii,
    size_t len);

// Single-pass conversion: returns an allocated UTF-8 buffer (free with
// hermes__Free) and writes its length, or NULL on failure.
char* hermes__String__ToUtf8Alloc(
    HermesRt* rt,
    const void* str,
    size_t* out_len);

bool hermes__String__StrictEquals(
    HermesRt* rt,
    const void* a,
    const void* b);

void hermes__String__Release(void* pv);

// ---------------------------------------------------------------------------
// PropNameID
// ---------------------------------------------------------------------------

void* hermes__PropNameID__ForAscii(HermesRt* rt, const char* str, size_t len);
void* hermes__PropNameID__ForUtf8(
    HermesRt* rt,
    const uint8_t* utf8,
    size_t len);
void* hermes__PropNameID__ForString(HermesRt* rt, const void* str);
void* hermes__PropNameID__ForSymbol(HermesRt* rt, const void* sym);

char* hermes__PropNameID__ToUtf8Alloc(
    HermesRt* rt,
    const void* pni,
    size_t* out_len);

bool hermes__PropNameID__Equals(
    HermesRt* rt,
    const void* a,
    const void* b);

void hermes__PropNameID__Release(void* pv);

// ---------------------------------------------------------------------------
// Object
// ---------------------------------------------------------------------------

void* hermes__Object__New(HermesRt* rt);

struct HermesValue hermes__Object__GetProperty__String(
    HermesRt* rt,
    const void* obj,
    const void* name);

struct HermesValue hermes__Object__GetProperty__PropNameID(
    HermesRt* rt,
    const void* obj,
    const void* name);

bool hermes__Object__SetProperty__String(
    HermesRt* rt,
    const void* obj,
    const void* name,
    const struct HermesValue* val);

bool hermes__Object__SetProperty__PropNameID(
    HermesRt* rt,
    const void* obj,
    const void* name,
    const struct HermesValue* val);

// Property existence checks write the answer to *out and return false on
// error (with a pending error).
bool hermes__Object__HasProperty__String(
    HermesRt* rt,
    const void* obj,
    const void* name,
    bool* out);

bool hermes__Object__HasProperty__PropNameID(
    HermesRt* rt,
    const void* obj,
    const void* name,
    bool* out);

void* hermes__Object__GetPropertyNames(HermesRt* rt, const void* obj);

bool hermes__Object__IsArray(HermesRt* rt, const void* obj);
bool hermes__Object__IsFunction(HermesRt* rt, const void* obj);
bool hermes__Object__IsArrayBuffer(HermesRt* rt, const void* obj);

bool hermes__Object__StrictEquals(
    HermesRt* rt,
    const void* a,
    const void* b);

bool hermes__Object__InstanceOf(
    HermesRt* rt,
    const void* obj,
    const void* func,
    bool* out);

bool hermes__Object__SetExternalMemoryPressure(
    HermesRt* rt,
    const void* obj,
    size_t amount);

// NativeState
bool hermes__Object__HasNativeState(HermesRt* rt, const void* obj);
// Returns the data pointer, or NULL if the object has no native state.
void* hermes__Object__GetNativeState(HermesRt* rt, const void* obj);
bool hermes__Object__SetNativeState(
    HermesRt* rt,
    const void* obj,
    void* data,
    HermesNativeStateFinalizer finalizer);

// HostObject. `set_cb` and `get_names_cb` may be NULL, in which case the JSI
// defaults apply (assignment throws a TypeError; no enumerable names).
void* hermes__Object__CreateFromHostObject(
    HermesRt* rt,
    HermesHostObjectGetCallback get_cb,
    HermesHostObjectSetCallback set_cb,
    HermesHostObjectGetPropertyNamesCallback get_names_cb,
    void* user_data,
    HermesHostObjectFinalizer finalizer);
// Returns the user_data pointer, or NULL if `obj` is not a host object
// created through this binding.
void* hermes__Object__GetHostObject(HermesRt* rt, const void* obj);
bool hermes__Object__IsHostObject(HermesRt* rt, const void* obj);
// Returns the user_data pointer only if `obj` is a host object created
// through this binding with exactly `expected_get_cb` as its get callback.
// Lets a safe wrapper recognise its own host objects without guessing.
void* hermes__Object__GetHostObjectIf(
    HermesRt* rt,
    const void* obj,
    HermesHostObjectGetCallback expected_get_cb);
// Returns the native state data pointer only if it was attached with exactly
// `expected_finalizer`.
void* hermes__Object__GetNativeStateIf(
    HermesRt* rt,
    const void* obj,
    HermesNativeStateFinalizer expected_finalizer);

// Delete property
bool hermes__Object__DeleteProperty__String(
    HermesRt* rt,
    const void* obj,
    const void* name);

bool hermes__Object__DeleteProperty__PropNameID(
    HermesRt* rt,
    const void* obj,
    const void* name);

bool hermes__Object__DeleteProperty__Value(
    HermesRt* rt,
    const void* obj,
    const struct HermesValue* name);

// Computed property access (Value key)
struct HermesValue hermes__Object__GetProperty__Value(
    HermesRt* rt,
    const void* obj,
    const struct HermesValue* name);

bool hermes__Object__SetProperty__Value(
    HermesRt* rt,
    const void* obj,
    const struct HermesValue* name,
    const struct HermesValue* val);

bool hermes__Object__HasProperty__Value(
    HermesRt* rt,
    const void* obj,
    const struct HermesValue* name,
    bool* out);

// Prototype operations
void* hermes__Object__CreateWithPrototype(
    HermesRt* rt,
    const struct HermesValue* prototype);

bool hermes__Object__SetPrototype(
    HermesRt* rt,
    const void* obj,
    const struct HermesValue* prototype);

struct HermesValue hermes__Object__GetPrototype(
    HermesRt* rt,
    const void* obj);

void hermes__Object__Release(void* pv);

// ---------------------------------------------------------------------------
// Array
// ---------------------------------------------------------------------------

void* hermes__Array__New(HermesRt* rt, size_t length);
bool hermes__Array__Size(HermesRt* rt, const void* arr, size_t* out);

struct HermesValue hermes__Array__GetValueAtIndex(
    HermesRt* rt,
    const void* arr,
    size_t index);

bool hermes__Array__SetValueAtIndex(
    HermesRt* rt,
    const void* arr,
    size_t index,
    const struct HermesValue* val);

void hermes__Array__Release(void* pv);

// ---------------------------------------------------------------------------
// ArrayBuffer
// ---------------------------------------------------------------------------

void* hermes__ArrayBuffer__New(HermesRt* rt, size_t size);
size_t hermes__ArrayBuffer__Size(HermesRt* rt, const void* buf);
uint8_t* hermes__ArrayBuffer__Data(HermesRt* rt, const void* buf);
// ArrayBuffer is an Object; release with hermes__Object__Release.

// ---------------------------------------------------------------------------
// Function
// ---------------------------------------------------------------------------

struct HermesValue hermes__Function__Call(
    HermesRt* rt,
    const void* func,
    const struct HermesValue* this_val,
    const struct HermesValue* args,
    size_t argc);

struct HermesValue hermes__Function__CallAsConstructor(
    HermesRt* rt,
    const void* func,
    const struct HermesValue* args,
    size_t argc);

void* hermes__Function__CreateFromHostFunction(
    HermesRt* rt,
    const void* name,
    unsigned int param_count,
    HermesHostFunctionCallback callback,
    void* user_data,
    HermesHostFunctionFinalizer finalizer);

bool hermes__Function__IsHostFunction(HermesRt* rt, const void* func);

void hermes__Function__Release(void* pv);

// ---------------------------------------------------------------------------
// Value
// ---------------------------------------------------------------------------

void hermes__Value__Release(struct HermesValue* val);
bool hermes__Value__StrictEquals(
    HermesRt* rt,
    const struct HermesValue* a,
    const struct HermesValue* b);

// Convert any value to a string (JS String(value) semantics).
void* hermes__Value__ToString(HermesRt* rt, const struct HermesValue* val);

// Deep-clone a value (creates a new PointerValue for pointer types).
struct HermesValue hermes__Value__Clone(
    HermesRt* rt,
    const struct HermesValue* val);

// ---------------------------------------------------------------------------
// Symbol
// ---------------------------------------------------------------------------

void* hermes__Symbol__ToString(HermesRt* rt, const void* sym);
bool hermes__Symbol__StrictEquals(
    HermesRt* rt,
    const void* a,
    const void* b);
void hermes__Symbol__Release(void* pv);

// ---------------------------------------------------------------------------
// BigInt
// ---------------------------------------------------------------------------

void* hermes__BigInt__FromInt64(HermesRt* rt, int64_t val);
void* hermes__BigInt__FromUint64(HermesRt* rt, uint64_t val);
bool hermes__BigInt__IsInt64(HermesRt* rt, const void* bi);
bool hermes__BigInt__IsUint64(HermesRt* rt, const void* bi);
uint64_t hermes__BigInt__Truncate(HermesRt* rt, const void* bi);
int64_t hermes__BigInt__GetInt64(HermesRt* rt, const void* bi);
void* hermes__BigInt__ToString(HermesRt* rt, const void* bi, int radix);
bool hermes__BigInt__StrictEquals(
    HermesRt* rt,
    const void* a,
    const void* b);
void hermes__BigInt__Release(void* pv);

// ---------------------------------------------------------------------------
// WeakObject
// ---------------------------------------------------------------------------

void* hermes__WeakObject__Create(HermesRt* rt, const void* obj);
struct HermesValue hermes__WeakObject__Lock(HermesRt* rt, const void* wo);
void hermes__WeakObject__Release(void* pv);

// ---------------------------------------------------------------------------
// HermesRuntime-specific
// ---------------------------------------------------------------------------

bool hermes__IsHermesBytecode(const uint8_t* data, size_t len);
uint32_t hermes__GetBytecodeVersion(void);
void hermes__PrefetchHermesBytecode(const uint8_t* data, size_t len);
bool hermes__HermesBytecodeSanityCheck(const uint8_t* data, size_t len);

// Execution time limit
void hermes__Runtime__WatchTimeLimit(HermesRt* rt, uint32_t timeout_ms);
void hermes__Runtime__UnwatchTimeLimit(HermesRt* rt);

// Thread-safe interrupt handle. Triggering after the runtime was deleted is
// a no-op that returns false.
HermesInterruptHandle* hermes__Runtime__CreateInterruptHandle(HermesRt* rt);
bool hermes__InterruptHandle__TriggerTimeout(HermesInterruptHandle* handle);
void hermes__InterruptHandle__Delete(HermesInterruptHandle* handle);

// Sampling profiler
// Returns false if the engine was built without the profiler.
bool hermes__EnableSamplingProfiler(void);
void hermes__DisableSamplingProfiler(void);
// Returns false if the trace could not be written.
bool hermes__DumpSampledTraceToFile(const char* filename);

// Fatal handler
void hermes__SetFatalHandler(HermesFatalHandler handler);

// Bytecode epilogue
const uint8_t* hermes__GetBytecodeEpilogue(
    const uint8_t* data,
    size_t len,
    size_t* out_epilogue_len);

// Code coverage profiler
bool hermes__IsCodeCoverageProfilerEnabled(void);
void hermes__EnableCodeCoverageProfiler(void);
void hermes__DisableCodeCoverageProfiler(void);

// Per-runtime profiling
void hermes__Runtime__RegisterForProfiling(HermesRt* rt);
void hermes__Runtime__UnregisterForProfiling(HermesRt* rt);

// Load bytecode segment
bool hermes__Runtime__LoadSegment(
    HermesRt* rt,
    const uint8_t* data,
    size_t len,
    const struct HermesValue* context);

// Unique IDs (Hermes-specific)
uint64_t hermes__Object__GetUniqueID(HermesRt* rt, const void* obj);
uint64_t hermes__String__GetUniqueID(HermesRt* rt, const void* str);
uint64_t hermes__Symbol__GetUniqueID(HermesRt* rt, const void* sym);
uint64_t hermes__BigInt__GetUniqueID(HermesRt* rt, const void* bi);
uint64_t hermes__PropNameID__GetUniqueID(HermesRt* rt, const void* pni);
uint64_t hermes__Value__GetUniqueID(
    HermesRt* rt,
    const struct HermesValue* val);

// Reset timezone cache
void hermes__Runtime__ResetTimezoneCache(HermesRt* rt);

// ---------------------------------------------------------------------------
// GC instrumentation
// ---------------------------------------------------------------------------

bool hermes__Runtime__CollectGarbage(
    HermesRt* rt,
    const char* cause,
    size_t cause_len);

bool hermes__Runtime__GetHeapInfo(
    HermesRt* rt,
    bool include_expensive,
    HermesHeapInfoCallback cb,
    void* user_data);

// `capture_numeric_value` is jsi HeapSnapshotOptions::captureNumericValue.
bool hermes__Runtime__CreateSnapshotToFile(
    HermesRt* rt,
    const char* path,
    size_t path_len,
    bool capture_numeric_value);

// The statistics recorded when the runtime was configured with
// gc_should_record_stats, allocated (free with hermes__Free); empty when it
// was not. NULL on failure.
char* hermes__Runtime__GetRecordedGCStatsAlloc(HermesRt* rt, size_t* out_len);

// Like hermes__Runtime__CreateSnapshotToFile, streaming the snapshot to `cb`.
bool hermes__Runtime__CreateSnapshotToStream(
    HermesRt* rt,
    bool capture_numeric_value,
    HermesWriteCallback cb,
    void* user_data);

// Heap sampling. Stopping writes the profile (JSON) to `cb`. Starting fails
// while sampling or heap object tracking is active; stopping fails unless
// sampling is active.
bool hermes__Runtime__StartHeapSampling(HermesRt* rt, size_t sampling_interval);
bool hermes__Runtime__StopHeapSampling(
    HermesRt* rt,
    HermesWriteCallback cb,
    void* user_data);

// Heap object stack-trace tracking. `cb` may be NULL. The binding owns
// `user_data` from the moment Start is called and runs `finalizer` (may be
// NULL) exactly once. Starting fails while tracking or heap sampling is
// active; stopping fails unless tracking is active, or if `cb` reported a
// failure (tracking is stopped regardless).
bool hermes__Runtime__StartTrackingHeapObjectStackTraces(
    HermesRt* rt,
    HermesHeapFragmentCallback cb,
    void* user_data,
    HermesHeapFragmentFinalizer finalizer);
bool hermes__Runtime__StopTrackingHeapObjectStackTraces(HermesRt* rt);

// The name of the bridge traffic trace file, allocated (free with
// hermes__Free), or NULL on failure. A plain Hermes runtime always fails.
char* hermes__Runtime__FlushAndDisableBridgeTrafficTraceAlloc(
    HermesRt* rt,
    size_t* out_len);

// Fails unless Hermes was built with HERMESVM_PROFILER_BB.
bool hermes__Runtime__WriteBasicBlockProfileTraceToFile(
    HermesRt* rt,
    const char* path,
    size_t path_len);

// Fails unless Hermes was built with HERMESVM_PROFILER_OPCODE.
bool hermes__Runtime__DumpOpcodeStats(
    HermesRt* rt,
    HermesWriteCallback cb,
    void* user_data);

// Always fails: Hermes no longer has an external profiler.
bool hermes__Runtime__DumpProfilerSymbolsToFile(
    HermesRt* rt,
    const char* path,
    size_t path_len);

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

// Create an Error object of the given kind with the given message (a String
// PointerValue). Returns an Object PointerValue, or null on failure.
void* hermes__Runtime__CreateError(
    HermesRt* rt,
    enum HermesErrorKind kind,
    const void* message);

// ---------------------------------------------------------------------------
// String / Value / Array / ArrayBuffer additions
// ---------------------------------------------------------------------------

// Length of the string in UTF-16 code units (JS `str.length`).
bool hermes__String__Length(HermesRt* rt, const void* str, size_t* out_len);

// True iff `Number.isInteger(value)` would return true.
bool hermes__Value__IsInteger(const struct HermesValue* val);

// Append values to the array (JS `arr.push(...)`). Writes the new length.
bool hermes__Array__Push(
    HermesRt* rt,
    const void* arr,
    const struct HermesValue* vals,
    size_t count,
    size_t* out_len);

bool hermes__ArrayBuffer__IsDetached(
    HermesRt* rt,
    const void* buf,
    bool* out_detached);

// Returns the MutableBuffer backing an external ArrayBuffer, or null if the
// ArrayBuffer is not backed by one (or is detached).
HermesMutableBuffer* hermes__ArrayBuffer__TryGetMutableBuffer(
    HermesRt* rt,
    const void* buf);

size_t hermes__MutableBuffer__Size(const HermesMutableBuffer* buf);
uint8_t* hermes__MutableBuffer__Data(HermesMutableBuffer* buf);
void hermes__MutableBuffer__Delete(HermesMutableBuffer* buf);

// ---------------------------------------------------------------------------
// TypedArray / Uint8Array (both are Objects; release with Object release)
// ---------------------------------------------------------------------------

bool hermes__Object__IsTypedArray(HermesRt* rt, const void* obj);
bool hermes__Object__IsUint8Array(HermesRt* rt, const void* obj);

// Returns an ArrayBuffer PointerValue, or null on failure.
void* hermes__TypedArray__Buffer(HermesRt* rt, const void* ta);
bool hermes__TypedArray__ByteOffset(HermesRt* rt, const void* ta, size_t* out);
bool hermes__TypedArray__ByteLength(HermesRt* rt, const void* ta, size_t* out);
bool hermes__TypedArray__Length(HermesRt* rt, const void* ta, size_t* out);

void* hermes__Uint8Array__New(HermesRt* rt, size_t length);
void* hermes__Uint8Array__NewWithBuffer(
    HermesRt* rt,
    const void* buf,
    size_t offset,
    size_t length);

// ---------------------------------------------------------------------------
// Event loop control
// ---------------------------------------------------------------------------

// Install an event loop control on the runtime, replacing (and finalizing)
// any previous one. The runtime uses it to schedule work such as idle-time
// GC (enabled by HermesRuntimeConfig.idle_time_gc).
bool hermes__Runtime__SetEventLoopControl(
    HermesRt* rt,
    HermesScheduleTaskCallback schedule_cb,
    HermesRegisterTaskQueueSourceCallback register_cb,
    HermesUnregisterTaskQueueSourceCallback unregister_cb,
    void* user_data,
    HermesEventLoopControlFinalizer finalizer);

// Remove (and finalize) the event loop control, if any.
void hermes__Runtime__ClearEventLoopControl(HermesRt* rt);

// Run a scheduled task on the runtime that scheduled it. Fails (with a
// pending error) if the task belongs to another or a destroyed runtime, or
// if called from inside the schedule callback. Does not free the task.
bool hermes__Task__Run(HermesRt* rt, HermesTask* task);
void hermes__Task__Delete(HermesTask* task);

#ifdef __cplusplus
} // extern "C"
#endif

#endif // HERMES_BINDING_HPP
