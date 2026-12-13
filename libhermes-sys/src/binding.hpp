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

// Receives one run of a string's characters from hermes__String__GetData or
// hermes__PropNameID__GetData. When `ascii` is true `data` points to `num`
// 7-bit characters (one byte each), otherwise to `num` UTF-16 code units. The
// pointer is only valid during the call, and the callback must not use the
// runtime or let anything unwind out of it.
typedef void (*HermesStringDataCallback)(
    void* ctx,
    bool ascii,
    const void* data,
    size_t num);

// Opaque PreparedJavaScript handle.
typedef struct HermesPreparedJs HermesPreparedJs;

// Opaque handle to a jsi::MutableBuffer shared with an ArrayBuffer.
typedef struct HermesMutableBuffer HermesMutableBuffer;

// Called when the engine lets go of the memory given to
// hermes__ArrayBuffer__NewExternal. The binding owns user_data from the
// moment NewExternal is called: on failure the finalizer has already run by
// the time NULL is returned. It runs exactly once, on whichever thread drops
// the last reference: the garbage collector's (which may be a background
// thread), the one destroying the runtime, or the one deleting the last
// HermesMutableBuffer.
typedef void (*HermesExternalBufferFinalizer)(void* user_data);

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

// Lazy/eager compilation of source (mirror hermes::vm::CompilationMode).
enum HermesCompilationMode {
  HermesCompilationMode_Smart = 0,
  HermesCompilationMode_ForceEager = 1,
  HermesCompilationMode_ForceLazy = 2,
};

// How aggressively to return unused memory to the OS (mirror
// hermes::vm::ReleaseUnused).
enum HermesReleaseUnused {
  HermesReleaseUnused_None = 0,
  HermesReleaseUnused_Old = 1,
  HermesReleaseUnused_YoungOnFull = 2,
  HermesReleaseUnused_YoungAlways = 3,
};

// Opaque handle to the hermes::vm::GCTripwireContext passed to a tripwire
// callback. Valid only for the duration of that call.
typedef struct HermesGCTripwireContext HermesGCTripwireContext;

// GC tripwire callback. Runs on the runtime's thread in the middle of a
// collection, at most once per runtime: it must not call into the runtime
// and must not unwind.
typedef void (*HermesGCTripwireCallback)(
    HermesGCTripwireContext* ctx,
    void* user_data);
typedef void (*HermesGCTripwireFinalizer)(void* user_data);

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
  bool async_break_check_in_eval;
  bool optimized_eval;
  bool verify_eval_ir;
  unsigned native_stack_gap;
  bool enable_sample_profiling;
  bool track_io;
  // hermes::vm::experiments bits. idle_time_gc is OR-ed in on top.
  uint32_t vm_experiment_flags;
  unsigned jit_max_recompiles;
  unsigned jit_recompile_threshold;
  int compilation_mode; // enum HermesCompilationMode
  bool test262;
  // GC configuration. A size of 0 means "Hermes default".
  size_t gc_init_heap_size;
  size_t gc_max_heap_size;
  const char* gc_name; // may be NULL; borrowed for the duration of the call
  size_t gc_name_len;
  bool gc_should_record_stats;
  double gc_occupancy_target;
  int gc_should_release_unused; // enum HermesReleaseUnused
  bool gc_alloc_in_young;
  bool gc_revert_to_yg_at_tti;
  bool gc_overwrite_dead_yg_objects;
  // GC tripwire: `gc_tripwire_callback` is called once, after a collection
  // that leaves at least `gc_tripwire_limit` bytes live. A NULL callback
  // means no tripwire. hermes__Runtime__NewWithConfig takes ownership of
  // `gc_tripwire_user_data` whether or not it succeeds, and calls
  // `gc_tripwire_finalizer` (if any) on it once the runtime is gone.
  size_t gc_tripwire_limit;
  HermesGCTripwireCallback gc_tripwire_callback;
  void* gc_tripwire_user_data;
  HermesGCTripwireFinalizer gc_tripwire_finalizer;
};

// Fill `out` with the engine's default configuration.
void hermes__RuntimeConfig__Default(struct HermesRuntimeConfig* out);

// Fill `out` with hardenedHermesRuntimeConfig(), Hermes's starting point for
// running untrusted JavaScript.
void hermes__RuntimeConfig__Hardened(struct HermesRuntimeConfig* out);

// Write a heap snapshot to `path` from inside a tripwire callback. Returns 0
// on success and an errno value otherwise (ENOSYS when the engine was built
// without memory instrumentation).
int hermes__GCTripwireContext__CreateSnapshotToFile(
    HermesGCTripwireContext* ctx,
    const char* path,
    size_t path_len);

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
// Why the last hermes__Runtime__New or hermes__Runtime__NewWithConfig on this
// thread returned NULL: the message of the C++ exception it caught. Returns
// NULL if that call succeeded, if there was none, or if the reason was taken
// already; otherwise a buffer to free with hermes__Free, whose length (without
// the trailing NUL) is written to `out_len` (if non-NULL; 0 for NULL).
char* hermes__Runtime__TakeCreateError(size_t* out_len);
void hermes__Runtime__Delete(HermesRt* rt);

// Liveness of a runtime, for handles that outlive a borrow of it. A liveness
// handle reports false once the runtime has been deleted, and stays valid
// until it is deleted itself.
typedef struct HermesRuntimeAlive HermesRuntimeAlive;
HermesRuntimeAlive* hermes__Runtime__AliveHandle(HermesRt* rt);
HermesRuntimeAlive* hermes__RuntimeAlive__Clone(const HermesRuntimeAlive* handle);
bool hermes__RuntimeAlive__IsAlive(const HermesRuntimeAlive* handle);
void hermes__RuntimeAlive__Delete(HermesRuntimeAlive* handle);

// Runtime data: host-owned pointers kept by the runtime under a UUID
// (jsi::Runtime::setRuntimeDataImpl). `hi` and `lo` are the upper and lower
// 64 bits of the UUID. The nil UUID and ffffffff-ffff-ffff-ffff-0fffffffffff
// are reserved by the engine's map and rejected.
//
// Releases the data when its entry is overwritten or the runtime is deleted.
typedef void (*HermesRuntimeDataDeleter)(void* data);
// Store `data` under the key, replacing any entry already there. The new
// entry is in place before the old one's deleter runs, so that deleter may
// read or set runtime data. Always takes ownership of `data`: on failure
// (returns false with a pending error) `deleter` has already run. While the
// runtime is being deleted nothing is stored and `deleter` runs at once.
bool hermes__Runtime__SetData(
    HermesRt* rt,
    uint64_t hi,
    uint64_t lo,
    void* data,
    HermesRuntimeDataDeleter deleter);
// Returns the data pointer, or NULL if nothing is stored under the key.
void* hermes__Runtime__GetData(HermesRt* rt, uint64_t hi, uint64_t lo);
// Returns the data pointer only if it was stored with exactly
// `expected_deleter`.
void* hermes__Runtime__GetDataIf(
    HermesRt* rt,
    uint64_t hi,
    uint64_t lo,
    HermesRuntimeDataDeleter expected_deleter);

// Exception state
bool hermes__Runtime__HasPendingError(const HermesRt* rt);
// True if the pending error carries a thrown JS value (a JS exception), false
// if there is none or it is a native failure with only a message.
bool hermes__Runtime__HasPendingErrorValue(const HermesRt* rt);
// Returns the pending thrown JS value (owned), or undefined if none.
struct HermesValue hermes__Runtime__GetAndClearError(HermesRt* rt);
// Returns the pending message (allocated, free with hermes__Free), or NULL.
// The buffer is NUL-terminated but may contain NULs: its length in bytes is
// written to `out_len` (if non-NULL; 0 when there is no message).
char* hermes__Runtime__GetAndClearErrorMessage(HermesRt* rt, size_t* out_len);
// Returns the pending JS stack (allocated, free with hermes__Free), or NULL.
// Its length is written to `out_len` as for the message.
char* hermes__Runtime__GetAndClearErrorStack(HermesRt* rt, size_t* out_len);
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

// Unpaired surrogates are kept as they are.
void* hermes__String__CreateFromUtf16(
    HermesRt* rt,
    const uint16_t* utf16,
    size_t len);

// Returns an allocated buffer of UTF-16 code units (free with hermes__Free)
// and writes its length in code units, or NULL on failure.
uint16_t* hermes__String__ToUtf16Alloc(
    HermesRt* rt,
    const void* str,
    size_t* out_len);

// Calls `cb` with the string's characters without copying them, possibly in
// several runs. Returns false on failure.
bool hermes__String__GetData(
    HermesRt* rt,
    const void* str,
    HermesStringDataCallback cb,
    void* ctx);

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
// Returns a new owned PropNameID naming the same property as the borrowed
// `pni`. Release it with hermes__PropNameID__Release.
void* hermes__PropNameID__Clone(HermesRt* rt, const void* pni);

char* hermes__PropNameID__ToUtf8Alloc(
    HermesRt* rt,
    const void* pni,
    size_t* out_len);

// UTF-16 twins of the String functions above.
void* hermes__PropNameID__ForUtf16(
    HermesRt* rt,
    const uint16_t* utf16,
    size_t len);

uint16_t* hermes__PropNameID__ToUtf16Alloc(
    HermesRt* rt,
    const void* pni,
    size_t* out_len);

bool hermes__PropNameID__GetData(
    HermesRt* rt,
    const void* pni,
    HermesStringDataCallback cb,
    void* ctx);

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
// Own enumerable string-keyed property names, like `Object.keys`.
void* hermes__Object__GetOwnKeys(HermesRt* rt, const void* obj);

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

// Zero-filled. Returns NULL on failure, including a `size` over UINT32_MAX,
// the largest ArrayBuffer Hermes supports.
void* hermes__ArrayBuffer__New(HermesRt* rt, size_t size);
// Wraps `len` bytes at `data` without copying them. The memory must stay
// valid until `finalizer` (which may be NULL) is called with `user_data`.
// `data` may be NULL only if `len` is 0. Returns NULL on failure, with the
// finalizer already run.
void* hermes__ArrayBuffer__NewExternal(
    HermesRt* rt,
    uint8_t* data,
    size_t len,
    HermesExternalBufferFinalizer finalizer,
    void* user_data);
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
// Returns the user_data pointer, or NULL if `func` is not a host function
// created by hermes__Function__CreateFromHostFunction (or its user_data is
// NULL). The pointer stays valid for as long as the function object is alive.
void* hermes__Function__GetHostFunctionData(HermesRt* rt, const void* func);
// Returns the user_data pointer only if `func` is a host function created
// by hermes__Function__CreateFromHostFunction with `expected_callback`.
// Lets a safe wrapper recognise its own host functions without guessing.
void* hermes__Function__GetHostFunctionDataIf(
    HermesRt* rt,
    const void* func,
    HermesHostFunctionCallback expected_callback);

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
// Like hermes__HermesBytecodeSanityCheck, but also reports why the check
// failed. *out_msg is set to a NUL-terminated message (allocated, free with
// hermes__Free) when the check fails, and to NULL when it passes or when the
// message could not be allocated.
bool hermes__HermesBytecodeSanityCheckMsg(
    const uint8_t* data,
    size_t len,
    char** out_msg);

// ---------------------------------------------------------------------------
// Compiler: JavaScript to Hermes bytecode, without a runtime
// ---------------------------------------------------------------------------

// Severity of a compiler diagnostic (mirror hermes::DiagnosticHandler::Kind).
enum HermesDiagnosticKind {
  HermesDiagnosticKind_Error = 0,
  HermesDiagnosticKind_Warning = 1,
  HermesDiagnosticKind_Note = 2,
};

// Options for hermes__CompileJS (mirror hermes::CompileJSOptions). Obtain the
// compiler's defaults with hermes__CompileOptions__Default.
struct HermesCompileOptions {
  // Run the full optimization pipeline, as `hermesc -O`.
  bool optimize;
  // Maximum number of instructions (beyond parameter handling) of a small
  // function the optimizer inlines.
  uint32_t inline_max_size;
  // Emit the checks that let a runtime interrupt the code, as for time
  // limits.
  bool emit_async_break_check;
  // As `hermesc -Xes6-block-scoping`.
  bool enable_es6_block_scoping;
  // As `hermesc -Xasync-generators`.
  bool enable_async_generators;
};

// Receives one diagnostic of a compilation: `line` and `column` are 1-based,
// or 0 when the diagnostic has no location. `message` (UTF-8, not
// NUL-terminated) is only valid during the call. The callback must not let
// anything unwind out of it.
typedef void (*HermesCompileDiagnosticCallback)(
    enum HermesDiagnosticKind kind,
    int32_t line,
    int32_t column,
    const char* message,
    size_t message_len,
    void* user_data);

// Fill `out` with the compiler's default options.
void hermes__CompileOptions__Default(struct HermesCompileOptions* out);

// Compile the UTF-8 JavaScript `source` to Hermes bytecode. `source_url`
// names the source in diagnostics and in stack traces of the compiled code.
// `source_map` (may be NULL) is a JSON source map of `source`, whose
// locations stack traces then report. `options` may be NULL for the
// defaults. Every diagnostic, including warnings, goes to `on_diagnostic`
// (may be NULL). Thread-safe: needs no runtime.
//
// Returns the bytecode as an allocated buffer (free with hermes__Free) and
// writes its length to `out_len`, or returns NULL (and writes 0) when
// compilation fails; the errors went to `on_diagnostic`.
uint8_t* hermes__CompileJS(
    const char* source,
    size_t source_len,
    const char* source_url,
    size_t source_url_len,
    const char* source_map,
    size_t source_map_len,
    const struct HermesCompileOptions* options,
    HermesCompileDiagnosticCallback on_diagnostic,
    void* user_data,
    size_t* out_len);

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
// Like hermes__EnableSamplingProfiler, but samples at a mean of
// `mean_hz_freq` Hz instead of the default 100. The rate must be finite and
// positive; Hermes does not validate it. Ignored while the profiler is
// already enabled.
bool hermes__EnableSamplingProfilerHz(double mean_hz_freq);
void hermes__DisableSamplingProfiler(void);
// Returns false if the trace could not be written.
bool hermes__DumpSampledTraceToFile(const char* filename);
// Returns the sampled trace of every registered runtime as an allocated
// string (free with hermes__Free), or NULL on failure, as in an engine built
// without the profiler.
char* hermes__DumpSampledTraceAlloc(size_t* out_len);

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
// Returns what the code coverage profiler recorded, for every live runtime,
// as an allocated buffer (free with hermes__Free), or NULL on failure.
// Encoding: `<runtimes>;` then per runtime the counted heap name,
// `<entries>;` and the counted entries, where a counted string is
// `<decimal byte length>:<bytes>` and each entry is upstream's
// "<u32>:<u32>:<source>" string.
char* hermes__GetExecutedFunctionsAlloc(size_t* out_len);

// Per-runtime profiling
void hermes__Runtime__RegisterForProfiling(HermesRt* rt);
void hermes__Runtime__UnregisterForProfiling(HermesRt* rt);
// Returns this runtime's sampled trace in the format of DevTools'
// Profiler.stop as an allocated string (free with hermes__Free), or NULL on
// failure, as when the runtime is not registered for profiling.
char* hermes__Runtime__SampledTraceToDevToolsJSONAlloc(
    HermesRt* rt,
    size_t* out_len);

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
// Inverse of GetUniqueID. Returns an Object PointerValue, or NULL if `id`
// does not name a live object (strings, symbols and so on do not count), or
// on failure.
void* hermes__Runtime__GetObjectForID(HermesRt* rt, uint64_t id);

// Bytecode page-access tracking info as an allocated JSON string (free with
// hermes__Free), or NULL on failure. See HermesRuntimeConfig.track_io.
char* hermes__Runtime__GetIOTrackingInfoJSONAlloc(
    HermesRt* rt,
    size_t* out_len);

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

// Returns the user data of the event loop control the runtime currently
// uses, and writes the finalizer it was installed with, so the caller can
// tell whose control it is. Returns NULL (and writes NULL) if there is none.
void* hermes__Runtime__GetEventLoopControl(
    HermesRt* rt,
    HermesEventLoopControlFinalizer* out_finalizer);

// Run a scheduled task on the runtime that scheduled it. Fails (with a
// pending error) if the task belongs to another or a destroyed runtime, or
// if called from inside the schedule callback. Does not free the task.
bool hermes__Task__Run(HermesRt* rt, HermesTask* task);
void hermes__Task__Delete(HermesTask* task);

#ifdef __cplusplus
} // extern "C"
#endif

#endif // HERMES_BINDING_HPP
