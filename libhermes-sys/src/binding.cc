// Stable C bindings for Hermes JavaScript engine (rusty_v8 style).
// Flat extern "C" wrapper functions around the JSI C++ API.
//
// Invariants:
//  * No C++ exception crosses the extern "C" boundary. Every entry point that
//    calls into JSI is wrapped in HERMES_TRY / HERMES_CATCH_*, which record
//    the failure on the HermesRt and return a sentinel.
//  * Callbacks into the embedder (host functions, host objects) report errors
//    by setting a pending error on the runtime; the binding converts that into
//    a thrown jsi::JSError so JavaScript observes a real exception.
//  * Ownership of PointerValues is explicit: "steal" transfers to C, "borrow"
//    wraps without transfer, and jsi_value_to_c / owned_c_to_jsi move
//    ownership across the boundary.

#include "binding.hpp"

#include <hermes/Public/JSOutOfMemoryError.h>
#include <hermes/VM/VMExperiments.h>
#include <hermes/hermes.h>
#include <jsi/hermes-interfaces.h>
#include <jsi/instrumentation.h>
#include <jsi/jsi.h>

#include <cerrno>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <limits>
#include <memory>
#include <mutex>
#include <sstream>
#include <ostream>
#include <stdexcept>
#include <streambuf>
#include <string>
#include <tuple>
#include <type_traits>
#include <vector>

namespace jsi = facebook::jsi;

#ifdef __wasi__
#include <time.h>

// ---------------------------------------------------------------------------
// Time limits on WASI
// ---------------------------------------------------------------------------
//
// The target has no threads, so Hermes's TimeLimitMonitor cannot run. Instead
// the engine polls the two hooks below (declared in hermes/VM/Runtime.h for
// Emscripten and WASI builds) wherever it checks for an async break, and the
// binding answers from a deadline on the monotonic clock. The hooks are
// process-wide, but so is the single thread: the deadline belongs to the
// runtime that last called WatchTimeLimit.

namespace {

struct WasiTimeLimit {
  // Absolute deadline in monotonic nanoseconds; 0 when no limit is set.
  uint64_t deadline_ns = 0;
  // The HermesRt that set the deadline, so its destruction clears it.
  const void* owner = nullptr;
  // The engine polls on every loop back-edge; consult the clock rarely.
  uint32_t polls = 0;
};

WasiTimeLimit wasi_time_limit;

uint64_t wasi_monotonic_ns() {
  struct timespec ts;
  if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0;
  return static_cast<uint64_t>(ts.tv_sec) * 1000000000u +
      static_cast<uint64_t>(ts.tv_nsec);
}

bool wasi_time_limit_expired() {
  return wasi_time_limit.deadline_ns != 0 &&
      wasi_monotonic_ns() >= wasi_time_limit.deadline_ns;
}

void wasi_time_limit_set(const void* owner, uint32_t timeout_ms) {
  wasi_time_limit.owner = owner;
  wasi_time_limit.deadline_ns =
      wasi_monotonic_ns() + static_cast<uint64_t>(timeout_ms) * 1000000u;
}

void wasi_time_limit_clear(const void* owner) {
  if (wasi_time_limit.owner == owner) {
    wasi_time_limit.deadline_ns = 0;
    wasi_time_limit.owner = nullptr;
  }
}

} // namespace

// Polled from Runtime::hasAsyncBreak on the interpreter's hot path.
extern "C" bool test_wasm_host_timeout() {
  if (wasi_time_limit.deadline_ns == 0) return false;
  if ((++wasi_time_limit.polls & 1023u) != 0) return false;
  return wasi_time_limit_expired();
}

// Called when the engine acts on an async break. A limit fires once, like
// TimeLimitMonitor's, so the runtime stays usable afterwards.
extern "C" bool test_and_clear_wasm_host_timeout() {
  if (!wasi_time_limit_expired()) return false;
  wasi_time_limit.deadline_ns = 0;
  wasi_time_limit.owner = nullptr;
  return true;
}
#endif // __wasi__

// ---------------------------------------------------------------------------
// Layout assumptions. The binding reinterprets jsi::Pointer subclasses as a
// single PointerValue*; fail loudly at compile time if JSI ever changes that.
// ---------------------------------------------------------------------------

static_assert(
    sizeof(jsi::Pointer) == sizeof(void*),
    "jsi::Pointer must consist of exactly one PointerValue*");
static_assert(sizeof(jsi::String) == sizeof(void*), "jsi::String layout");
static_assert(sizeof(jsi::Object) == sizeof(void*), "jsi::Object layout");
static_assert(sizeof(jsi::Symbol) == sizeof(void*), "jsi::Symbol layout");
static_assert(sizeof(jsi::BigInt) == sizeof(void*), "jsi::BigInt layout");
static_assert(sizeof(jsi::PropNameID) == sizeof(void*), "jsi::PropNameID layout");
static_assert(sizeof(jsi::WeakObject) == sizeof(void*), "jsi::WeakObject layout");
static_assert(sizeof(jsi::Array) == sizeof(void*), "jsi::Array layout");
static_assert(sizeof(jsi::Function) == sizeof(void*), "jsi::Function layout");
static_assert(sizeof(jsi::ArrayBuffer) == sizeof(void*), "jsi::ArrayBuffer layout");

// ---------------------------------------------------------------------------
// Helpers to access protected Runtime members
// ---------------------------------------------------------------------------

// RuntimeAccessor exposes the protected static methods on jsi::Runtime
// so we can convert between PointerValue* and JSI types.
class RuntimeAccessor : public jsi::Runtime {
 public:
  using PV = jsi::Runtime::PointerValue;

  // Construct a JSI type T from a raw PointerValue*.
  // The PointerValue* is NOT cloned — caller must ensure it stays alive.
  template <typename T>
  static T make(PointerValue* pv) {
    return jsi::Runtime::make<T>(pv);
  }

  static PointerValue* getPointerValue(jsi::Pointer& p) {
    return jsi::Runtime::getPointerValue(p);
  }

  static const PointerValue* getPointerValue(const jsi::Pointer& p) {
    return jsi::Runtime::getPointerValue(p);
  }

  static const PointerValue* getPointerValue(const jsi::Value& v) {
    return jsi::Runtime::getPointerValue(v);
  }

  // Invalidate a PointerValue (release the handle).
  static void release(void* pv) {
    if (pv) {
      static_cast<PointerValue*>(pv)->invalidate();
    }
  }
};

// ---------------------------------------------------------------------------
// HermesRt: opaque runtime wrapper with exception state
// ---------------------------------------------------------------------------

class CEventLoopControl;
struct HeapFragmentTracker;

// Shared between a HermesRt and its interrupt handles. The runtime pointer is
// nulled under the mutex when the HermesRt is destroyed, so a handle can never
// touch a dead runtime.
struct InterruptState {
  std::mutex mu;
  facebook::hermes::HermesRuntime* runtime = nullptr;
};

struct HermesRt {
  std::unique_ptr<facebook::hermes::HermesRuntime> runtime;

  // Expires when this HermesRt is destroyed. Scheduled tasks hold a weak_ptr
  // to it so they can refuse to run against a dead runtime.
  std::shared_ptr<bool> alive = std::make_shared<bool>(true);

  std::shared_ptr<InterruptState> interrupt =
      std::make_shared<InterruptState>();

  // Set while the destructor runs. The engine releases runtime data by
  // walking its map, which must not be read or changed from a deleter.
  bool deleting = false;

  // Event loop control installed on the runtime, if any. Replaced controls
  // are retired rather than freed: the runtime may call into a control from
  // any thread, so they are only freed once the runtime is gone.
  std::unique_ptr<CEventLoopControl> event_loop;
  std::vector<std::unique_ptr<CEventLoopControl>> retired_event_loops;

  // Pending error state. A JS error has a value and a message (and usually a
  // stack); a native error has only a message.
  jsi::Value* pending_js_error = nullptr;
  // Both are NUL-terminated for convenience but may contain NULs; the
  // lengths are authoritative.
  char* pending_error_message = nullptr;
  size_t pending_error_message_len = 0;
  char* pending_error_stack = nullptr;
  size_t pending_error_stack_len = 0;

  // The most recently drained thrown value, retained for inspection.
  jsi::Value* last_exception = nullptr;

  // Heap instrumentation state. The engine does not tolerate stopping what
  // was never started, starting twice, or sampling and tracking at once, so
  // the binding keeps track. `heap_tracker` is non-null while heap object
  // stack-trace tracking is active.
  std::shared_ptr<HeapFragmentTracker> heap_tracker;
  bool heap_sampling = false;

  // The engine's own `Object.keys`, captured when the runtime is created and
  // before any user code runs, so reassigning or deleting the global later
  // cannot change what hermes__Object__GetOwnKeys does.
  std::unique_ptr<jsi::Function> object_keys;

  bool hasPendingError() const {
    return pending_js_error != nullptr || pending_error_message != nullptr;
  }

  void clearError() {
    delete pending_js_error;
    pending_js_error = nullptr;
    free(pending_error_message);
    pending_error_message = nullptr;
    pending_error_message_len = 0;
    free(pending_error_stack);
    pending_error_stack = nullptr;
    pending_error_stack_len = 0;
  }

  // Replace the pending message (copied). On allocation failure the message
  // is dropped.
  void setMessage(const char* msg, size_t len);
  void setStack(const char* stack, size_t len);

  ~HermesRt();
};

// ---------------------------------------------------------------------------
// Error recording
// ---------------------------------------------------------------------------

static char* dup_bytes(const char* s, size_t len) {
  char* p = static_cast<char*>(malloc(len + 1));
  if (!p) return nullptr;
  memcpy(p, s, len);
  p[len] = '\0';
  return p;
}

// Copy `s` into a buffer the caller frees with hermes__Free and write its
// length. Throws std::bad_alloc if the allocation fails.
static char* alloc_string(const std::string& s, size_t* out_len) {
  char* out = dup_bytes(s.data(), s.size());
  if (!out) throw std::bad_alloc();
  *out_len = s.size();
  return out;
}

// Copy `s` into a buffer of UTF-16 code units the caller frees with
// hermes__Free and write its length in code units. Throws std::bad_alloc if
// the allocation fails. The buffer comes from malloc, so it is aligned for
// uint16_t, and it is never NULL, also for an empty string.
static uint16_t* alloc_u16string(const std::u16string& s, size_t* out_len) {
  static_assert(
      sizeof(char16_t) == sizeof(uint16_t), "char16_t must be 16 bits wide");
  size_t bytes = s.size() * sizeof(char16_t);
  uint16_t* out = static_cast<uint16_t*>(malloc(bytes ? bytes : 1));
  if (!out) throw std::bad_alloc();
  memcpy(out, s.data(), bytes);
  *out_len = s.size();
  return out;
}

void HermesRt::setMessage(const char* msg, size_t len) {
  free(pending_error_message);
  pending_error_message = dup_bytes(msg, len);
  pending_error_message_len = pending_error_message ? len : 0;
}

void HermesRt::setStack(const char* stack, size_t len) {
  free(pending_error_stack);
  pending_error_stack = dup_bytes(stack, len);
  pending_error_stack_len = pending_error_stack ? len : 0;
}

static void set_native_error(HermesRt* hrt, const char* msg) {
  hrt->clearError();
  hrt->setMessage(msg, strlen(msg));
}

// Heap exhaustion (HERMESVM_EXCEPTION_ON_OOM) arrives as a C++ exception
// rather than a JS value; report it with a recognisable prefix.
static void set_oom_error(HermesRt* hrt, const char* detail) {
  std::string msg = std::string("Out of memory: ") + detail;
  // Keep only the first line; the rest is an internal call stack dump.
  size_t nl = msg.find('\n');
  if (nl != std::string::npos) msg.resize(nl);
  hrt->clearError();
  hrt->setMessage(msg.data(), msg.size());
}

static void set_js_error(HermesRt* hrt, const jsi::JSError& e) {
  hrt->clearError();
  try {
    hrt->pending_js_error = new jsi::Value(*hrt->runtime, e.value());
  } catch (...) {
    hrt->pending_js_error = nullptr;
  }
  std::string msg = e.getMessage();
  if (!e.value().isObject()) {
    // JSI reports a placeholder ("No message") for non-object throws; use
    // String(value) so `throw 42` reports "42".
    try {
      msg = e.value().toString(*hrt->runtime).utf8(*hrt->runtime);
    } catch (...) {
    }
  }
  hrt->setMessage(msg.data(), msg.size());
  const std::string& stack = e.getStack();
  if (!stack.empty()) {
    hrt->setStack(stack.data(), stack.size());
  }
}

// Macros for try/catch wrapping. Order matters: jsi::JSError derives from
// std::exception.
#define HERMES_TRY try {
#define HERMES_CATCH_RET(hrt, retval)                 \
  }                                                   \
  catch (const jsi::JSError& e) {                     \
    set_js_error(hrt, e);                             \
    return retval;                                    \
  }                                                   \
  catch (const ::hermes::vm::JSOutOfMemoryError& e) { \
    set_oom_error(hrt, e.what());                     \
    return retval;                                    \
  }                                                   \
  catch (const std::exception& e) {                   \
    set_native_error(hrt, e.what());                  \
    return retval;                                    \
  }                                                   \
  catch (...) {                                       \
    set_native_error(hrt, "unknown C++ exception");   \
    return retval;                                    \
  }
#define HERMES_CATCH_VALUE(hrt) HERMES_CATCH_RET(hrt, make_undefined())
#define HERMES_CATCH_PTR(hrt) HERMES_CATCH_RET(hrt, nullptr)
#define HERMES_CATCH_BOOL(hrt) HERMES_CATCH_RET(hrt, false)
#define HERMES_CATCH_ZERO(hrt) HERMES_CATCH_RET(hrt, 0)
// `return ;` is a valid statement, so the void case needs no copy of the
// catch chain.
#define HERMES_CATCH_VOID(hrt) HERMES_CATCH_RET(hrt, )

// ---------------------------------------------------------------------------
// Conversion helpers between C HermesValue and C++ jsi::Value
// ---------------------------------------------------------------------------

// Get the jsi::Runtime& from HermesRt.
static inline jsi::Runtime& rt(HermesRt* hrt) {
  return *hrt->runtime;
}

// Helper: make an undefined HermesValue (used as error-return sentinel).
static HermesValue make_undefined() {
  HermesValue v;
  v.kind = HermesValueKind_Undefined;
  v.data.number = 0;
  return v;
}

// Extract a PointerValue* from a JSI Pointer-derived type and prevent
// the C++ destructor from invalidating it (we transfer ownership to C).
template <typename T>
static void* steal_pointer(T&& val) {
  using U = typename std::remove_reference<T>::type;
  static_assert(std::is_base_of<jsi::Pointer, U>::value, "not a jsi::Pointer");
  static_assert(sizeof(U) == sizeof(void*), "unexpected jsi::Pointer layout");
  RuntimeAccessor::PV* pv =
      RuntimeAccessor::getPointerValue(static_cast<jsi::Pointer&>(val));
  // Null the Pointer's internal ptr_ so ~Pointer() won't call invalidate().
  *reinterpret_cast<void**>(&val) = nullptr;
  return static_cast<void*>(pv);
}

// Reconstruct a JSI Pointer type from an opaque void* without cloning.
// The returned object does NOT own the PointerValue — the caller must
// null it out before it goes out of scope.
template <typename T>
static T borrow(const void* pv) {
  return RuntimeAccessor::make<T>(
      static_cast<RuntimeAccessor::PV*>(const_cast<void*>(pv)));
}

// RAII guard that nulls out a Pointer's internal ptr_ on destruction,
// preventing invalidate() from being called.
template <typename T>
class Borrowed {
  static_assert(sizeof(T) == sizeof(void*), "unexpected jsi::Pointer layout");

 public:
  explicit Borrowed(const void* pv) : val_(borrow<T>(pv)) {}
  ~Borrowed() { *reinterpret_cast<void**>(&val_) = nullptr; }
  T& get() { return val_; }
  const T& get() const { return val_; }

 private:
  T val_;
};

// Fill `out` from a primitive jsi::Value. Returns false for pointer kinds.
static bool primitive_to_c(const jsi::Value& value, HermesValue& out) {
  if (value.isUndefined()) {
    out.kind = HermesValueKind_Undefined;
    out.data.number = 0;
  } else if (value.isNull()) {
    out.kind = HermesValueKind_Null;
    out.data.number = 0;
  } else if (value.isBool()) {
    out.kind = HermesValueKind_Boolean;
    out.data.boolean = value.getBool();
  } else if (value.isNumber()) {
    out.kind = HermesValueKind_Number;
    out.data.number = value.getNumber();
  } else {
    return false;
  }
  return true;
}

// Convert a jsi::Value into a C HermesValue, transferring ownership of
// any PointerValue to the caller. Uses JSI's rvalue getters, which move the
// PointerValue out of the Value, so no layout assumptions about jsi::Value
// are needed.
static HermesValue jsi_value_to_c(jsi::Runtime& runtime, jsi::Value&& val) {
  HermesValue result;
  if (primitive_to_c(val, result)) {
    return result;
  }
  if (val.isSymbol()) {
    result.kind = HermesValueKind_Symbol;
    result.data.pointer = steal_pointer(std::move(val).getSymbol(runtime));
  } else if (val.isBigInt()) {
    result.kind = HermesValueKind_BigInt;
    result.data.pointer = steal_pointer(std::move(val).getBigInt(runtime));
  } else if (val.isString()) {
    result.kind = HermesValueKind_String;
    result.data.pointer = steal_pointer(std::move(val).getString(runtime));
  } else if (val.isObject()) {
    result.kind = HermesValueKind_Object;
    result.data.pointer = steal_pointer(std::move(val).getObject(runtime));
  } else {
    result.kind = HermesValueKind_Undefined;
    result.data.number = 0;
  }
  return result;
}

// Reconstruct a jsi::Value from a C HermesValue. This CLONES the pointer
// (if present) so the C side retains ownership.
static jsi::Value c_to_jsi_value(jsi::Runtime& runtime, const HermesValue* val) {
  switch (val->kind) {
    case HermesValueKind_Undefined:
      return jsi::Value::undefined();
    case HermesValueKind_Null:
      return jsi::Value(nullptr);
    case HermesValueKind_Boolean:
      return jsi::Value(val->data.boolean);
    case HermesValueKind_Number:
      return jsi::Value(val->data.number);
    case HermesValueKind_Symbol: {
      Borrowed<jsi::Symbol> b(val->data.pointer);
      return jsi::Value(runtime, b.get());
    }
    case HermesValueKind_BigInt: {
      Borrowed<jsi::BigInt> b(val->data.pointer);
      return jsi::Value(runtime, b.get());
    }
    case HermesValueKind_String: {
      Borrowed<jsi::String> b(val->data.pointer);
      return jsi::Value(runtime, b.get());
    }
    case HermesValueKind_Object: {
      Borrowed<jsi::Object> b(val->data.pointer);
      return jsi::Value(runtime, b.get());
    }
  }
  return jsi::Value::undefined();
}

// Build a jsi::Value that TAKES OWNERSHIP of the PointerValue in `val`.
static jsi::Value owned_c_to_jsi(const HermesValue& val) {
  auto* pv = static_cast<RuntimeAccessor::PV*>(val.data.pointer);
  switch (val.kind) {
    case HermesValueKind_Undefined:
      return jsi::Value::undefined();
    case HermesValueKind_Null:
      return jsi::Value(nullptr);
    case HermesValueKind_Boolean:
      return jsi::Value(val.data.boolean);
    case HermesValueKind_Number:
      return jsi::Value(val.data.number);
    case HermesValueKind_Symbol:
      return jsi::Value(RuntimeAccessor::make<jsi::Symbol>(pv));
    case HermesValueKind_BigInt:
      return jsi::Value(RuntimeAccessor::make<jsi::BigInt>(pv));
    case HermesValueKind_String:
      return jsi::Value(RuntimeAccessor::make<jsi::String>(pv));
    case HermesValueKind_Object:
      return jsi::Value(RuntimeAccessor::make<jsi::Object>(pv));
  }
  return jsi::Value::undefined();
}

// Build a non-owning HermesValue view of a jsi::Value (for passing borrowed
// arguments to C callbacks).
static HermesValue borrow_value(const jsi::Value& value) {
  HermesValue c_val;
  if (primitive_to_c(value, c_val)) {
    return c_val;
  }
  if (value.isString()) {
    c_val.kind = HermesValueKind_String;
  } else if (value.isObject()) {
    c_val.kind = HermesValueKind_Object;
  } else if (value.isSymbol()) {
    c_val.kind = HermesValueKind_Symbol;
  } else {
    c_val.kind = HermesValueKind_BigInt;
  }
  c_val.data.pointer = const_cast<void*>(
      static_cast<const void*>(RuntimeAccessor::getPointerValue(value)));
  return c_val;
}

static void release_c_value(HermesValue& val) {
  if (val.kind >= HermesValueKind_Symbol && val.data.pointer) {
    RuntimeAccessor::release(val.data.pointer);
    val.data.pointer = nullptr;
  }
}

// Convert the runtime's pending error into a thrown jsi::JSError. Used after
// an embedder callback returns with an error set.
[[noreturn]] static void throw_pending(HermesRt* hrt, jsi::Runtime& runtime) {
  if (hrt->pending_js_error) {
    jsi::Value v = std::move(*hrt->pending_js_error);
    hrt->clearError();
    throw jsi::JSError(runtime, std::move(v));
  }
  std::string msg = hrt->pending_error_message
      ? std::string(hrt->pending_error_message, hrt->pending_error_message_len)
      : std::string("unknown error");
  hrt->clearError();
  throw jsi::JSError(runtime, msg);
}

// ---------------------------------------------------------------------------
// Helper classes for HostObject, NativeState, ArrayBuffer, PreparedJS
// ---------------------------------------------------------------------------

class OwnedMutableBuffer : public jsi::MutableBuffer {
  std::vector<uint8_t> buf_;

 public:
  explicit OwnedMutableBuffer(size_t size) : buf_(size, 0) {}
  size_t size() const override { return buf_.size(); }
  uint8_t* data() override { return buf_.data(); }
};

// Memory owned by the embedder. The engine and every HermesMutableBuffer
// share this object through a shared_ptr, so the finalizer runs once, when
// the last of them lets go.
class ExternalMutableBuffer : public jsi::MutableBuffer {
  uint8_t* data_;
  size_t size_;
  HermesExternalBufferFinalizer finalizer_;
  void* user_data_;

 public:
  ExternalMutableBuffer(
      uint8_t* data,
      size_t size,
      HermesExternalBufferFinalizer finalizer,
      void* user_data)
      : data_(data),
        size_(size),
        finalizer_(finalizer),
        user_data_(user_data) {}
  ExternalMutableBuffer(const ExternalMutableBuffer&) = delete;
  ExternalMutableBuffer& operator=(const ExternalMutableBuffer&) = delete;
  ~ExternalMutableBuffer() override {
    if (finalizer_) finalizer_(user_data_);
  }
  size_t size() const override { return size_; }
  uint8_t* data() override { return data_; }
};

class CNativeState : public jsi::NativeState {
  void* data_;
  HermesNativeStateFinalizer finalizer_;

 public:
  CNativeState(void* data, HermesNativeStateFinalizer fin)
      : data_(data), finalizer_(fin) {}
  ~CNativeState() override {
    if (finalizer_ && data_) finalizer_(data_);
  }
  void* data() const { return data_; }
  HermesNativeStateFinalizer finalizer() const { return finalizer_; }
};

class CHostObject : public jsi::HostObject {
  HermesRt* hrt_;
  HermesHostObjectGetCallback get_cb_;
  HermesHostObjectSetCallback set_cb_;
  HermesHostObjectGetPropertyNamesCallback get_names_cb_;
  void* user_data_;
  HermesHostObjectFinalizer finalizer_;

 public:
  CHostObject(
      HermesRt* hrt,
      HermesHostObjectGetCallback get_cb,
      HermesHostObjectSetCallback set_cb,
      HermesHostObjectGetPropertyNamesCallback get_names_cb,
      void* user_data,
      HermesHostObjectFinalizer finalizer)
      : hrt_(hrt),
        get_cb_(get_cb),
        set_cb_(set_cb),
        get_names_cb_(get_names_cb),
        user_data_(user_data),
        finalizer_(finalizer) {}

  ~CHostObject() override {
    if (finalizer_ && user_data_) {
      finalizer_(user_data_);
    }
  }

  void* userData() const { return user_data_; }
  HermesHostObjectGetCallback getCallback() const { return get_cb_; }

  jsi::Value get(jsi::Runtime& runtime, const jsi::PropNameID& name)
      override {
    if (!get_cb_) return jsi::Value::undefined();
    const void* name_pv = RuntimeAccessor::getPointerValue(name);
    HermesValue result = get_cb_(hrt_, name_pv, user_data_);
    if (hrt_->hasPendingError()) {
      release_c_value(result);
      throw_pending(hrt_, runtime);
    }
    return owned_c_to_jsi(result);
  }

  void set(
      jsi::Runtime& runtime,
      const jsi::PropNameID& name,
      const jsi::Value& value) override {
    if (!set_cb_) {
      jsi::HostObject::set(runtime, name, value);
      return;
    }
    const void* name_pv = RuntimeAccessor::getPointerValue(name);
    HermesValue c_val = borrow_value(value);
    set_cb_(hrt_, name_pv, &c_val, user_data_);
    if (hrt_->hasPendingError()) {
      throw_pending(hrt_, runtime);
    }
  }

  std::vector<jsi::PropNameID> getPropertyNames(jsi::Runtime& runtime)
      override {
    std::vector<jsi::PropNameID> result;
    if (!get_names_cb_) return result;
    size_t count = 0;
    void** names = get_names_cb_(hrt_, &count, user_data_);
    if (hrt_->hasPendingError()) {
      for (size_t i = 0; i < count; i++) RuntimeAccessor::release(names[i]);
      free(names);
      throw_pending(hrt_, runtime);
    }
    result.reserve(count);
    for (size_t i = 0; i < count; i++) {
      // Each entry is an OWNED PropNameID PV.
      result.push_back(RuntimeAccessor::make<jsi::PropNameID>(
          static_cast<RuntimeAccessor::PV*>(names[i])));
    }
    free(names);
    return result;
  }
};

struct HermesPreparedJs {
  std::shared_ptr<const jsi::PreparedJavaScript> prepared;
};

struct HermesMutableBuffer {
  std::shared_ptr<jsi::MutableBuffer> buffer;
};

struct HermesTask {
  std::function<void()> fn;
  HermesRt* owner;
  std::weak_ptr<bool> owner_alive;
};

struct HermesInterruptHandle {
  std::shared_ptr<InterruptState> state;
};

// True on a thread while it is inside a schedule callback, so tasks cannot
// be run re-entrantly from it.
static thread_local bool t_in_schedule_callback = false;

// Bridges jsi IEventLoopControl to C callbacks.
class CEventLoopControl final : public facebook::hermes::IEventLoopControl {
  HermesRt* hrt_;
  HermesScheduleTaskCallback schedule_cb_;
  HermesRegisterTaskQueueSourceCallback register_cb_;
  HermesUnregisterTaskQueueSourceCallback unregister_cb_;
  void* user_data_;
  HermesEventLoopControlFinalizer finalizer_;

 public:
  CEventLoopControl(
      HermesRt* hrt,
      HermesScheduleTaskCallback schedule_cb,
      HermesRegisterTaskQueueSourceCallback register_cb,
      HermesUnregisterTaskQueueSourceCallback unregister_cb,
      void* user_data,
      HermesEventLoopControlFinalizer finalizer)
      : hrt_(hrt),
        schedule_cb_(schedule_cb),
        register_cb_(register_cb),
        unregister_cb_(unregister_cb),
        user_data_(user_data),
        finalizer_(finalizer) {}

  ~CEventLoopControl() {
    if (finalizer_) finalizer_(user_data_);
  }

  void* userData() const {
    return user_data_;
  }

  HermesEventLoopControlFinalizer finalizer() const {
    return finalizer_;
  }

  void scheduleTask(const std::function<void()>& task) override {
    auto* t = new HermesTask{task, hrt_, hrt_->alive};
    t_in_schedule_callback = true;
    schedule_cb_(t, user_data_);
    t_in_schedule_callback = false;
  }

  uint64_t registerTaskQueueSource() override {
    return register_cb_ ? register_cb_(user_data_) : 0;
  }

  void unregisterTaskQueueSource(uint64_t source_id) override {
    if (unregister_cb_) unregister_cb_(source_id, user_data_);
  }
};

HermesRt::~HermesRt() {
#ifdef __wasi__
  wasi_time_limit_clear(this);
#endif
  {
    std::lock_guard<std::mutex> lock(interrupt->mu);
    interrupt->runtime = nullptr;
  }
  // Release every PointerValue we hold before the runtime goes away.
  clearError();
  delete last_exception;
  last_exception = nullptr;
  object_keys.reset();
  // Destroy the runtime before the event loop control it points to. This is
  // also when the runtime data deleters run.
  deleting = true;
  runtime.reset();
  event_loop.reset();
  retired_event_loops.clear();
}

// ===========================================================================
// extern "C" implementations
// ===========================================================================

extern "C" {

// ---------------------------------------------------------------------------
// Memory helpers
// ---------------------------------------------------------------------------

void* hermes__Alloc(size_t size) {
  return malloc(size ? size : 1);
}

void hermes__Free(void* ptr) {
  free(ptr);
}

// ---------------------------------------------------------------------------
// Runtime configuration
// ---------------------------------------------------------------------------

// Flatten an engine configuration into the C struct. The tripwire callback
// cannot be represented and is left unset.
static void fill_config(
    const ::hermes::vm::RuntimeConfig& def,
    struct HermesRuntimeConfig* out) {
  const ::hermes::vm::GCConfig& gc = def.getGCConfig();
  out->enable_eval = def.getEnableEval();
  out->es6_proxy = def.getES6Proxy();
  out->intl = def.getIntl();
  out->enable_generator = def.getEnableGenerator();
  out->enable_block_scoping = def.getES6BlockScoping();
  out->enable_hermes_internal = def.getEnableHermesInternal();
  out->enable_hermes_internal_test_methods =
      def.getEnableHermesInternalTestMethods();
  out->max_num_registers = def.getMaxNumRegisters();
  out->enable_jit = def.getEnableJIT();
  out->force_jit = def.getForceJIT();
  out->jit_threshold = def.getJITThreshold();
  out->jit_memory_limit = def.getJITMemoryLimit();
  out->enable_async_generators = def.getEnableAsyncGenerators();
  out->bytecode_warmup_percent = def.getBytecodeWarmupPercent();
  out->randomize_memory_layout = def.getRandomizeMemoryLayout();
  out->idle_time_gc =
      (def.getVMExperimentFlags() & ::hermes::vm::experiments::IdleTimeGC) != 0;
  out->async_break_check_in_eval = def.getAsyncBreakCheckInEval();
  out->optimized_eval = def.getOptimizedEval();
  out->verify_eval_ir = def.getVerifyEvalIR();
  out->native_stack_gap = def.getNativeStackGap();
  out->enable_sample_profiling = def.getEnableSampleProfiling();
  out->track_io = def.getTrackIO();
  out->vm_experiment_flags = def.getVMExperimentFlags() &
      ~static_cast<uint32_t>(::hermes::vm::experiments::IdleTimeGC);
  out->jit_max_recompiles = def.getJITMaxRecompiles();
  out->jit_recompile_threshold = def.getJITRecompileThreshold();
  switch (def.getCompilationMode()) {
    case ::hermes::vm::SmartCompilation:
      out->compilation_mode = HermesCompilationMode_Smart;
      break;
    case ::hermes::vm::ForceEagerCompilation:
      out->compilation_mode = HermesCompilationMode_ForceEager;
      break;
    case ::hermes::vm::ForceLazyCompilation:
      out->compilation_mode = HermesCompilationMode_ForceLazy;
      break;
  }
  out->test262 = def.getTest262();
  out->gc_init_heap_size = gc.getInitHeapSize();
  out->gc_max_heap_size = gc.getMaxHeapSize();
  out->gc_name = nullptr;
  out->gc_name_len = 0;
  out->gc_should_record_stats = gc.getShouldRecordStats();
  out->gc_occupancy_target = gc.getOccupancyTarget();
  switch (gc.getShouldReleaseUnused()) {
    case ::hermes::vm::kReleaseUnusedNone:
      out->gc_should_release_unused = HermesReleaseUnused_None;
      break;
    case ::hermes::vm::kReleaseUnusedOld:
      out->gc_should_release_unused = HermesReleaseUnused_Old;
      break;
    case ::hermes::vm::kReleaseUnusedYoungOnFull:
      out->gc_should_release_unused = HermesReleaseUnused_YoungOnFull;
      break;
    case ::hermes::vm::kReleaseUnusedYoungAlways:
      out->gc_should_release_unused = HermesReleaseUnused_YoungAlways;
      break;
  }
  out->gc_alloc_in_young = gc.getAllocInYoung();
  out->gc_revert_to_yg_at_tti = gc.getRevertToYGAtTTI();
  out->gc_overwrite_dead_yg_objects = gc.getOverwriteDeadYGObjects();
  out->gc_tripwire_limit = gc.getTripwireConfig().getLimit();
  out->gc_tripwire_callback = nullptr;
  out->gc_tripwire_user_data = nullptr;
  out->gc_tripwire_finalizer = nullptr;
}

void hermes__RuntimeConfig__Default(struct HermesRuntimeConfig* out) {
  fill_config(::hermes::vm::RuntimeConfig(), out);
}

void hermes__RuntimeConfig__Hardened(struct HermesRuntimeConfig* out) {
  fill_config(facebook::hermes::hardenedHermesRuntimeConfig(), out);
}

// Owns the embedder's tripwire state. The engine keeps copies of the
// std::function that holds it, so it is finalized when the last of them goes
// away: with the runtime, or at once if the runtime could not be created.
struct TripwireHolder {
  HermesGCTripwireCallback callback;
  void* user_data;
  HermesGCTripwireFinalizer finalizer;

  TripwireHolder(
      HermesGCTripwireCallback callback,
      void* user_data,
      HermesGCTripwireFinalizer finalizer)
      : callback(callback), user_data(user_data), finalizer(finalizer) {}
  TripwireHolder(const TripwireHolder&) = delete;
  TripwireHolder& operator=(const TripwireHolder&) = delete;

  ~TripwireHolder() {
    if (finalizer) finalizer(user_data);
  }
};

int hermes__GCTripwireContext__CreateSnapshotToFile(
    HermesGCTripwireContext* ctx,
    const char* path,
    size_t path_len) {
  try {
    auto* c = reinterpret_cast<::hermes::vm::GCTripwireContext*>(ctx);
    return c->createSnapshotToFile(std::string(path, path_len)).value();
  } catch (...) {
    return EIO;
  }
}

// ---------------------------------------------------------------------------
// Runtime lifecycle
// ---------------------------------------------------------------------------

static HermesRt* finish_new_runtime(
    std::unique_ptr<facebook::hermes::HermesRuntime> runtime) {
  std::unique_ptr<HermesRt> hrt(new HermesRt());
  hrt->runtime = std::move(runtime);
  hrt->interrupt->runtime = hrt->runtime.get();
  jsi::Runtime& r = *hrt->runtime;
  hrt->object_keys = std::make_unique<jsi::Function>(
      r.global()
          .getPropertyAsObject(r, "Object")
          .getPropertyAsFunction(r, "keys"));
  return hrt.release();
}

HermesRt* hermes__Runtime__New(void) {
  try {
    return finish_new_runtime(facebook::hermes::makeHermesRuntime());
  } catch (...) {
    return nullptr;
  }
}

HermesRt* hermes__Runtime__NewWithConfig(const HermesRuntimeConfig* cfg) {
  // Take ownership of the tripwire state first, so it is finalized on every
  // path out of this function.
  std::shared_ptr<TripwireHolder> tripwire;
  try {
    if (cfg->gc_tripwire_callback) {
      tripwire = std::make_shared<TripwireHolder>(
          cfg->gc_tripwire_callback,
          cfg->gc_tripwire_user_data,
          cfg->gc_tripwire_finalizer);
    } else if (cfg->gc_tripwire_finalizer) {
      cfg->gc_tripwire_finalizer(cfg->gc_tripwire_user_data);
    }
  } catch (...) {
    if (cfg->gc_tripwire_finalizer) {
      cfg->gc_tripwire_finalizer(cfg->gc_tripwire_user_data);
    }
    return nullptr;
  }
  try {
    ::hermes::vm::GCConfig::Builder gcb;
    if (cfg->gc_init_heap_size) gcb.withInitHeapSize(cfg->gc_init_heap_size);
    if (cfg->gc_max_heap_size) gcb.withMaxHeapSize(cfg->gc_max_heap_size);
    if (cfg->gc_name && cfg->gc_name_len) {
      gcb.withName(std::string(cfg->gc_name, cfg->gc_name_len));
    }
    gcb.withShouldRecordStats(cfg->gc_should_record_stats);
    gcb.withOccupancyTarget(cfg->gc_occupancy_target);
    switch (cfg->gc_should_release_unused) {
      case HermesReleaseUnused_None:
        gcb.withShouldReleaseUnused(::hermes::vm::kReleaseUnusedNone);
        break;
      case HermesReleaseUnused_Old:
        gcb.withShouldReleaseUnused(::hermes::vm::kReleaseUnusedOld);
        break;
      case HermesReleaseUnused_YoungOnFull:
        gcb.withShouldReleaseUnused(::hermes::vm::kReleaseUnusedYoungOnFull);
        break;
      case HermesReleaseUnused_YoungAlways:
        gcb.withShouldReleaseUnused(::hermes::vm::kReleaseUnusedYoungAlways);
        break;
      default:
        throw std::invalid_argument("invalid gc_should_release_unused");
    }
    gcb.withAllocInYoung(cfg->gc_alloc_in_young);
    gcb.withRevertToYGAtTTI(cfg->gc_revert_to_yg_at_tti);
    gcb.withOverwriteDeadYGObjects(cfg->gc_overwrite_dead_yg_objects);
    if (tripwire) {
      gcb.withTripwireConfig(
          ::hermes::vm::GCTripwireConfig::Builder()
              .withLimit(cfg->gc_tripwire_limit)
              .withCallback(
                  [tripwire](::hermes::vm::GCTripwireContext& ctx) {
                    tripwire->callback(
                        reinterpret_cast<HermesGCTripwireContext*>(&ctx),
                        tripwire->user_data);
                  })
              .build());
      // The engine's copies of the callback now keep the state alive.
      tripwire.reset();
    }

    ::hermes::vm::CompilationMode compilation_mode;
    switch (cfg->compilation_mode) {
      case HermesCompilationMode_Smart:
        compilation_mode = ::hermes::vm::SmartCompilation;
        break;
      case HermesCompilationMode_ForceEager:
        compilation_mode = ::hermes::vm::ForceEagerCompilation;
        break;
      case HermesCompilationMode_ForceLazy:
        compilation_mode = ::hermes::vm::ForceLazyCompilation;
        break;
      default:
        throw std::invalid_argument("invalid compilation_mode");
    }

    auto builder =
        ::hermes::vm::RuntimeConfig::Builder()
            .withEnableEval(cfg->enable_eval)
            .withES6Proxy(cfg->es6_proxy)
            .withIntl(cfg->intl)
            // Hermes no longer supports disabling the microtask queue.
            .withMicrotaskQueue(true)
            .withEnableGenerator(cfg->enable_generator)
            .withES6BlockScoping(cfg->enable_block_scoping)
            .withEnableHermesInternal(cfg->enable_hermes_internal)
            .withEnableHermesInternalTestMethods(
                cfg->enable_hermes_internal_test_methods)
            .withMaxNumRegisters(cfg->max_num_registers)
            .withEnableJIT(cfg->enable_jit)
            .withForceJIT(cfg->force_jit)
            .withJITThreshold(cfg->jit_threshold)
            .withJITMemoryLimit(cfg->jit_memory_limit)
            .withEnableAsyncGenerators(cfg->enable_async_generators)
            .withBytecodeWarmupPercent(cfg->bytecode_warmup_percent)
            .withRandomizeMemoryLayout(cfg->randomize_memory_layout)
            .withAsyncBreakCheckInEval(cfg->async_break_check_in_eval)
            .withOptimizedEval(cfg->optimized_eval)
            .withVerifyEvalIR(cfg->verify_eval_ir)
            .withNativeStackGap(cfg->native_stack_gap)
            .withEnableSampleProfiling(cfg->enable_sample_profiling)
            .withTrackIO(cfg->track_io)
            .withVMExperimentFlags(
                cfg->vm_experiment_flags |
                (cfg->idle_time_gc ? ::hermes::vm::experiments::IdleTimeGC : 0))
            .withJITMaxRecompiles(cfg->jit_max_recompiles)
            .withJITRecompileThreshold(cfg->jit_recompile_threshold)
            .withCompilationMode(compilation_mode)
            .withTest262(cfg->test262)
            .withGCConfig(gcb.build());

    return finish_new_runtime(
        facebook::hermes::makeHermesRuntime(builder.build()));
  } catch (...) {
    return nullptr;
  }
}

void hermes__Runtime__Delete(HermesRt* hrt) {
  delete hrt;
}

// A weak reference to the runtime's `alive` flag, which expires with it.
struct HermesRuntimeAlive {
  std::weak_ptr<bool> alive;
};

HermesRuntimeAlive* hermes__Runtime__AliveHandle(HermesRt* hrt) {
  return new HermesRuntimeAlive{hrt->alive};
}

HermesRuntimeAlive* hermes__RuntimeAlive__Clone(
    const HermesRuntimeAlive* handle) {
  return new HermesRuntimeAlive{handle->alive};
}

bool hermes__RuntimeAlive__IsAlive(const HermesRuntimeAlive* handle) {
  return !handle->alive.expired();
}

void hermes__RuntimeAlive__Delete(HermesRuntimeAlive* handle) {
  delete handle;
}

// Runtime data. The engine's map holds one CRuntimeData per key for the life
// of the runtime; overwriting a key swaps the slot's contents instead of
// going through setRuntimeDataImpl again. Hermes runs the old deleter while
// the old entry is still in its map, so a deleter that set the same key again
// would release the old data twice.
struct CRuntimeData {
  void* data;
  HermesRuntimeDataDeleter deleter;

  void release() {
    void* d = data;
    HermesRuntimeDataDeleter del = deleter;
    data = nullptr;
    deleter = nullptr;
    if (del && d) del(d);
  }
};

// Hermes keeps runtime data in a DenseMap that reserves these two UUIDs as
// its empty and tombstone keys (UUIDInfo in hermes.cpp).
static bool runtime_data_key_is_reserved(uint64_t hi, uint64_t lo) {
  return (hi == 0 && lo == 0) ||
      (hi == UINT64_MAX && lo == 0xFFFF0FFFFFFFFFFFull);
}

static jsi::UUID runtime_data_uuid(uint64_t hi, uint64_t lo) {
  return jsi::UUID(
      static_cast<uint32_t>(hi >> 32),
      static_cast<uint16_t>(hi >> 16),
      static_cast<uint16_t>(hi),
      static_cast<uint16_t>(lo >> 48),
      lo & 0xFFFFFFFFFFFFull);
}

// The slot stored under the key, or null. Every entry in the map was put
// there by hermes__Runtime__SetData: nothing else can reach the jsi::Runtime.
static CRuntimeData* runtime_data_slot(HermesRt* hrt, uint64_t hi, uint64_t lo) {
  if (hrt->deleting || runtime_data_key_is_reserved(hi, lo)) return nullptr;
  return static_cast<CRuntimeData*>(const_cast<void*>(
      rt(hrt).getRuntimeDataImpl(runtime_data_uuid(hi, lo))));
}

bool hermes__Runtime__SetData(
    HermesRt* hrt,
    uint64_t hi,
    uint64_t lo,
    void* data,
    HermesRuntimeDataDeleter deleter) {
  CRuntimeData incoming{data, deleter};
  if (hrt->deleting) {
    // The engine is walking its map to release the entries.
    incoming.release();
    return true;
  }
  if (runtime_data_key_is_reserved(hi, lo)) {
    incoming.release();
    set_native_error(hrt, "reserved runtime data key");
    return false;
  }
  try {
    if (CRuntimeData* slot = runtime_data_slot(hrt, hi, lo)) {
      CRuntimeData old = *slot;
      *slot = incoming;
      old.release();
      return true;
    }
    auto slot = std::make_unique<CRuntimeData>(incoming);
    rt(hrt).setRuntimeDataImpl(
        runtime_data_uuid(hi, lo), slot.get(), [](const void* p) {
          auto* s = static_cast<CRuntimeData*>(const_cast<void*>(p));
          s->release();
          delete s;
        });
    slot.release();
    return true;
  } catch (const std::exception& e) {
    incoming.release();
    set_native_error(hrt, e.what());
    return false;
  } catch (...) {
    incoming.release();
    set_native_error(hrt, "unknown C++ exception");
    return false;
  }
}

void* hermes__Runtime__GetData(HermesRt* hrt, uint64_t hi, uint64_t lo) {
  HERMES_TRY
  CRuntimeData* slot = runtime_data_slot(hrt, hi, lo);
  return slot ? slot->data : nullptr;
  HERMES_CATCH_PTR(hrt)
}

void* hermes__Runtime__GetDataIf(
    HermesRt* hrt,
    uint64_t hi,
    uint64_t lo,
    HermesRuntimeDataDeleter expected_deleter) {
  HERMES_TRY
  CRuntimeData* slot = runtime_data_slot(hrt, hi, lo);
  if (!slot || slot->deleter != expected_deleter) return nullptr;
  return slot->data;
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Runtime__HasPendingError(const HermesRt* hrt) {
  return hrt->hasPendingError();
}

bool hermes__Runtime__HasPendingErrorValue(const HermesRt* hrt) {
  return hrt->pending_js_error != nullptr;
}

struct HermesValue hermes__Runtime__GetAndClearError(HermesRt* hrt) {
  if (hrt->pending_js_error) {
    HermesValue result =
        jsi_value_to_c(rt(hrt), std::move(*hrt->pending_js_error));
    delete hrt->pending_js_error;
    hrt->pending_js_error = nullptr;
    return result;
  }
  return make_undefined();
}

char* hermes__Runtime__GetAndClearErrorMessage(
    HermesRt* hrt,
    size_t* out_len) {
  char* msg = hrt->pending_error_message;
  if (out_len) *out_len = hrt->pending_error_message_len;
  hrt->pending_error_message = nullptr;
  hrt->pending_error_message_len = 0;
  return msg; // Caller must hermes__Free() this.
}

char* hermes__Runtime__GetAndClearErrorStack(HermesRt* hrt, size_t* out_len) {
  char* stack = hrt->pending_error_stack;
  if (out_len) *out_len = hrt->pending_error_stack_len;
  hrt->pending_error_stack = nullptr;
  hrt->pending_error_stack_len = 0;
  return stack; // Caller must hermes__Free() this.
}

void hermes__Runtime__SetPendingErrorMessage(
    HermesRt* hrt,
    const char* msg,
    size_t len) {
  hrt->clearError();
  hrt->setMessage(msg, len);
}

void hermes__Runtime__SetPendingErrorValue(
    HermesRt* hrt,
    struct HermesValue* val) {
  hrt->clearError();
  hrt->pending_js_error = new jsi::Value(owned_c_to_jsi(*val));
  val->kind = HermesValueKind_Undefined;
  val->data.number = 0;
}

void hermes__Runtime__SetLastException(
    HermesRt* hrt,
    struct HermesValue* val) {
  delete hrt->last_exception;
  hrt->last_exception = new jsi::Value(owned_c_to_jsi(*val));
  val->kind = HermesValueKind_Undefined;
  val->data.number = 0;
}

bool hermes__Runtime__TakeLastException(
    HermesRt* hrt,
    struct HermesValue* out) {
  if (!hrt->last_exception) {
    *out = make_undefined();
    return false;
  }
  *out = jsi_value_to_c(rt(hrt), std::move(*hrt->last_exception));
  delete hrt->last_exception;
  hrt->last_exception = nullptr;
  return true;
}

void* hermes__Runtime__Global(HermesRt* hrt) {
  HERMES_TRY
  jsi::Object global = hrt->runtime->global();
  return steal_pointer(std::move(global));
  HERMES_CATCH_PTR(hrt)
}

// ---------------------------------------------------------------------------
// Evaluate
// ---------------------------------------------------------------------------

struct HermesValue hermes__Runtime__EvaluateJavaScript(
    HermesRt* hrt,
    const uint8_t* data,
    size_t len,
    const char* source_url,
    size_t source_url_len) {
  HERMES_TRY
  std::string url(source_url, source_url_len);
  auto buf = std::make_shared<jsi::StringBuffer>(
      std::string(reinterpret_cast<const char*>(data), len));
  jsi::Value result = hrt->runtime->evaluateJavaScript(buf, url);
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

int hermes__Runtime__DrainMicrotasks(HermesRt* hrt, int max_hint) {
  HERMES_TRY
  bool drained = hrt->runtime->drainMicrotasks(max_hint);
  return drained ? 1 : 0;
  HERMES_CATCH_RET(hrt, -1)
}

bool hermes__Runtime__QueueMicrotask(HermesRt* hrt, const void* func) {
  HERMES_TRY
  Borrowed<jsi::Function> f(func);
  hrt->runtime->queueMicrotask(f.get());
  return true;
  HERMES_CATCH_BOOL(hrt)
}

// ---------------------------------------------------------------------------
// String
// ---------------------------------------------------------------------------

void* hermes__String__CreateFromUtf8(
    HermesRt* hrt,
    const uint8_t* utf8,
    size_t len) {
  HERMES_TRY
  jsi::String str = jsi::String::createFromUtf8(rt(hrt), utf8, len);
  return steal_pointer(std::move(str));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__String__CreateFromAscii(
    HermesRt* hrt,
    const char* ascii,
    size_t len) {
  HERMES_TRY
  jsi::String str = jsi::String::createFromAscii(rt(hrt), ascii, len);
  return steal_pointer(std::move(str));
  HERMES_CATCH_PTR(hrt)
}

char* hermes__String__ToUtf8Alloc(
    HermesRt* hrt,
    const void* str,
    size_t* out_len) {
  HERMES_TRY
  Borrowed<jsi::String> s(str);
  return alloc_string(s.get().utf8(rt(hrt)), out_len);
  HERMES_CATCH_PTR(hrt)
}

void* hermes__String__CreateFromUtf16(
    HermesRt* hrt,
    const uint16_t* utf16,
    size_t len) {
  HERMES_TRY
  jsi::String str = jsi::String::createFromUtf16(
      rt(hrt), reinterpret_cast<const char16_t*>(utf16), len);
  return steal_pointer(std::move(str));
  HERMES_CATCH_PTR(hrt)
}

uint16_t* hermes__String__ToUtf16Alloc(
    HermesRt* hrt,
    const void* str,
    size_t* out_len) {
  HERMES_TRY
  Borrowed<jsi::String> s(str);
  return alloc_u16string(s.get().utf16(rt(hrt)), out_len);
  HERMES_CATCH_PTR(hrt)
}

bool hermes__String__GetData(
    HermesRt* hrt,
    const void* str,
    HermesStringDataCallback cb,
    void* ctx) {
  HERMES_TRY
  Borrowed<jsi::String> s(str);
  rt(hrt).getStringData(s.get(), ctx, cb);
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__String__StrictEquals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  HERMES_TRY
  Borrowed<jsi::String> sa(a);
  Borrowed<jsi::String> sb(b);
  return jsi::String::strictEquals(rt(hrt), sa.get(), sb.get());
  HERMES_CATCH_BOOL(hrt)
}

void hermes__String__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// PropNameID
// ---------------------------------------------------------------------------

void* hermes__PropNameID__ForAscii(HermesRt* hrt, const char* str, size_t len) {
  HERMES_TRY
  jsi::PropNameID pni = jsi::PropNameID::forAscii(rt(hrt), str, len);
  return steal_pointer(std::move(pni));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__PropNameID__ForUtf8(
    HermesRt* hrt,
    const uint8_t* utf8,
    size_t len) {
  HERMES_TRY
  jsi::PropNameID pni = jsi::PropNameID::forUtf8(rt(hrt), utf8, len);
  return steal_pointer(std::move(pni));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__PropNameID__ForString(HermesRt* hrt, const void* str) {
  HERMES_TRY
  Borrowed<jsi::String> s(str);
  jsi::PropNameID pni = jsi::PropNameID::forString(rt(hrt), s.get());
  return steal_pointer(std::move(pni));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__PropNameID__ForSymbol(HermesRt* hrt, const void* sym) {
  HERMES_TRY
  Borrowed<jsi::Symbol> s(sym);
  jsi::PropNameID pni = jsi::PropNameID::forSymbol(rt(hrt), s.get());
  return steal_pointer(std::move(pni));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__PropNameID__Clone(HermesRt* hrt, const void* pni) {
  HERMES_TRY
  Borrowed<jsi::PropNameID> p(pni);
  jsi::PropNameID copy(rt(hrt), p.get());
  return steal_pointer(std::move(copy));
  HERMES_CATCH_PTR(hrt)
}

char* hermes__PropNameID__ToUtf8Alloc(
    HermesRt* hrt,
    const void* pni,
    size_t* out_len) {
  HERMES_TRY
  Borrowed<jsi::PropNameID> p(pni);
  return alloc_string(p.get().utf8(rt(hrt)), out_len);
  HERMES_CATCH_PTR(hrt)
}

void* hermes__PropNameID__ForUtf16(
    HermesRt* hrt,
    const uint16_t* utf16,
    size_t len) {
  HERMES_TRY
  jsi::PropNameID pni = jsi::PropNameID::forUtf16(
      rt(hrt), reinterpret_cast<const char16_t*>(utf16), len);
  return steal_pointer(std::move(pni));
  HERMES_CATCH_PTR(hrt)
}

uint16_t* hermes__PropNameID__ToUtf16Alloc(
    HermesRt* hrt,
    const void* pni,
    size_t* out_len) {
  HERMES_TRY
  Borrowed<jsi::PropNameID> p(pni);
  return alloc_u16string(p.get().utf16(rt(hrt)), out_len);
  HERMES_CATCH_PTR(hrt)
}

bool hermes__PropNameID__GetData(
    HermesRt* hrt,
    const void* pni,
    HermesStringDataCallback cb,
    void* ctx) {
  HERMES_TRY
  Borrowed<jsi::PropNameID> p(pni);
  rt(hrt).getPropNameIdData(p.get(), ctx, cb);
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__PropNameID__Equals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  HERMES_TRY
  Borrowed<jsi::PropNameID> pa(a);
  Borrowed<jsi::PropNameID> pb(b);
  return jsi::PropNameID::compare(rt(hrt), pa.get(), pb.get());
  HERMES_CATCH_BOOL(hrt)
}

void hermes__PropNameID__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// Object
// ---------------------------------------------------------------------------

void* hermes__Object__New(HermesRt* hrt) {
  HERMES_TRY
  jsi::Object obj(rt(hrt));
  return steal_pointer(std::move(obj));
  HERMES_CATCH_PTR(hrt)
}

struct HermesValue hermes__Object__GetProperty__String(
    HermesRt* hrt,
    const void* obj,
    const void* name) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  Borrowed<jsi::String> n(name);
  jsi::Value result = o.get().getProperty(rt(hrt), n.get());
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

struct HermesValue hermes__Object__GetProperty__PropNameID(
    HermesRt* hrt,
    const void* obj,
    const void* name) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  Borrowed<jsi::PropNameID> n(name);
  jsi::Value result = o.get().getProperty(rt(hrt), n.get());
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

bool hermes__Object__SetProperty__String(
    HermesRt* hrt,
    const void* obj,
    const void* name,
    const struct HermesValue* val) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  Borrowed<jsi::String> n(name);
  jsi::Value v = c_to_jsi_value(rt(hrt), val);
  o.get().setProperty(rt(hrt), n.get(), std::move(v));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__SetProperty__PropNameID(
    HermesRt* hrt,
    const void* obj,
    const void* name,
    const struct HermesValue* val) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  Borrowed<jsi::PropNameID> n(name);
  jsi::Value v = c_to_jsi_value(rt(hrt), val);
  o.get().setProperty(rt(hrt), n.get(), std::move(v));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__HasProperty__String(
    HermesRt* hrt,
    const void* obj,
    const void* name,
    bool* out) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  Borrowed<jsi::String> n(name);
  *out = o.get().hasProperty(rt(hrt), n.get());
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__HasProperty__PropNameID(
    HermesRt* hrt,
    const void* obj,
    const void* name,
    bool* out) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  Borrowed<jsi::PropNameID> n(name);
  *out = o.get().hasProperty(rt(hrt), n.get());
  return true;
  HERMES_CATCH_BOOL(hrt)
}

void* hermes__Object__GetPropertyNames(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  jsi::Array names = o.get().getPropertyNames(rt(hrt));
  return steal_pointer(std::move(names));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__Object__GetOwnKeys(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  jsi::Runtime& r = rt(hrt);
  jsi::Value names = hrt->object_keys->call(r, jsi::Value(r, o.get()));
  return steal_pointer(std::move(names).getObject(r).getArray(r));
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Object__IsArray(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  return o.get().isArray(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__IsFunction(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  return o.get().isFunction(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__IsArrayBuffer(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  return o.get().isArrayBuffer(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__StrictEquals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  HERMES_TRY
  Borrowed<jsi::Object> oa(a);
  Borrowed<jsi::Object> ob(b);
  return jsi::Object::strictEquals(rt(hrt), oa.get(), ob.get());
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__InstanceOf(
    HermesRt* hrt,
    const void* obj,
    const void* func,
    bool* out) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  Borrowed<jsi::Function> f(func);
  *out = o.get().instanceOf(rt(hrt), f.get());
  return true;
  HERMES_CATCH_BOOL(hrt)
}

// -- deleteProperty --

bool hermes__Object__DeleteProperty__String(
    HermesRt* hrt,
    const void* obj,
    const void* name) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  Borrowed<jsi::String> n(name);
  o.get().deleteProperty(rt(hrt), n.get());
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__DeleteProperty__PropNameID(
    HermesRt* hrt,
    const void* obj,
    const void* name) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  Borrowed<jsi::PropNameID> n(name);
  o.get().deleteProperty(rt(hrt), n.get());
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__DeleteProperty__Value(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* name) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  jsi::Value key = c_to_jsi_value(rt(hrt), name);
  o.get().deleteProperty(rt(hrt), key);
  return true;
  HERMES_CATCH_BOOL(hrt)
}

// -- computed property access (Value key) --

struct HermesValue hermes__Object__GetProperty__Value(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* name) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  jsi::Value key = c_to_jsi_value(rt(hrt), name);
  jsi::Value result = o.get().getProperty(rt(hrt), key);
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

bool hermes__Object__SetProperty__Value(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* name,
    const struct HermesValue* val) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  jsi::Value key = c_to_jsi_value(rt(hrt), name);
  jsi::Value v = c_to_jsi_value(rt(hrt), val);
  o.get().setProperty(rt(hrt), key, std::move(v));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__HasProperty__Value(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* name,
    bool* out) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  jsi::Value key = c_to_jsi_value(rt(hrt), name);
  *out = o.get().hasProperty(rt(hrt), key);
  return true;
  HERMES_CATCH_BOOL(hrt)
}

// -- prototype operations --

void* hermes__Object__CreateWithPrototype(
    HermesRt* hrt,
    const struct HermesValue* prototype) {
  HERMES_TRY
  jsi::Value proto = c_to_jsi_value(rt(hrt), prototype);
  jsi::Object obj = jsi::Object::create(rt(hrt), proto);
  return steal_pointer(std::move(obj));
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Object__SetPrototype(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* prototype) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  jsi::Value proto = c_to_jsi_value(rt(hrt), prototype);
  o.get().setPrototype(rt(hrt), proto);
  return true;
  HERMES_CATCH_BOOL(hrt)
}

struct HermesValue hermes__Object__GetPrototype(
    HermesRt* hrt,
    const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  jsi::Value proto = o.get().getPrototype(rt(hrt));
  return jsi_value_to_c(rt(hrt), std::move(proto));
  HERMES_CATCH_VALUE(hrt)
}

void hermes__Object__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// Array
// ---------------------------------------------------------------------------

void* hermes__Array__New(HermesRt* hrt, size_t length) {
  HERMES_TRY
  jsi::Array arr(rt(hrt), length);
  return steal_pointer(std::move(arr));
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Array__Size(HermesRt* hrt, const void* arr, size_t* out) {
  HERMES_TRY
  Borrowed<jsi::Array> a(arr);
  *out = a.get().size(rt(hrt));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

struct HermesValue hermes__Array__GetValueAtIndex(
    HermesRt* hrt,
    const void* arr,
    size_t index) {
  HERMES_TRY
  Borrowed<jsi::Array> a(arr);
  jsi::Value result = a.get().getValueAtIndex(rt(hrt), index);
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

bool hermes__Array__SetValueAtIndex(
    HermesRt* hrt,
    const void* arr,
    size_t index,
    const struct HermesValue* val) {
  HERMES_TRY
  Borrowed<jsi::Array> a(arr);
  jsi::Value v = c_to_jsi_value(rt(hrt), val);
  a.get().setValueAtIndex(rt(hrt), index, std::move(v));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

void hermes__Array__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// Function
// ---------------------------------------------------------------------------

// Internal wrapper that bridges C callback to jsi::HostFunctionType.
struct HostFunctionClosure {
  HermesRt* hrt;
  HermesHostFunctionCallback callback;
  void* user_data;
  HermesHostFunctionFinalizer finalizer;

  ~HostFunctionClosure() {
    if (finalizer && user_data) {
      finalizer(user_data);
    }
  }
};

// The callable stored in the jsi::HostFunctionType. A named type (rather
// than a lambda) so that `getHostFunction(...).target<HostFunctionThunk>()`
// recognises host functions created by this binding and recovers the closure.
struct HostFunctionThunk {
  std::shared_ptr<HostFunctionClosure> closure;

  jsi::Value operator()(
      jsi::Runtime& runtime,
      const jsi::Value& thisVal,
      const jsi::Value* args,
      size_t count) const {
    HermesRt* owner = closure->hrt;
    // Borrow this/args (no ownership transfer).
    HermesValue c_this = borrow_value(thisVal);
    std::vector<HermesValue> c_args(count);
    for (size_t i = 0; i < count; ++i) {
      c_args[i] = borrow_value(args[i]);
    }

    HermesValue c_result = closure->callback(
        owner, &c_this, c_args.data(), count, closure->user_data);

    // An error set by the callback becomes a real JS exception.
    if (owner->hasPendingError()) {
      release_c_value(c_result);
      throw_pending(owner, runtime);
    }

    // The C callback returns an OWNED HermesValue — transfer ownership
    // into the jsi::Value.
    return owned_c_to_jsi(c_result);
  }
};

// Returns the closure behind `func` if it is a host function created by
// hermes__Function__CreateFromHostFunction, or nullptr for anything else
// (JS functions, bound functions, host functions made by other C++ code).
static const HostFunctionClosure* host_function_closure(
    HermesRt* hrt, const jsi::Function& func) {
  if (!func.isHostFunction(rt(hrt))) return nullptr;
  const HostFunctionThunk* thunk =
      func.getHostFunction(rt(hrt)).target<HostFunctionThunk>();
  return thunk ? thunk->closure.get() : nullptr;
}

struct HermesValue hermes__Function__Call(
    HermesRt* hrt,
    const void* func,
    const struct HermesValue* this_val,
    const struct HermesValue* args,
    size_t argc) {
  HERMES_TRY
  Borrowed<jsi::Function> f(func);

  // Convert args from C to jsi::Value.
  std::vector<jsi::Value> jsi_args;
  jsi_args.reserve(argc);
  for (size_t i = 0; i < argc; ++i) {
    jsi_args.push_back(c_to_jsi_value(rt(hrt), &args[i]));
  }

  const jsi::Value* args_data = jsi_args.data();
  size_t args_count = jsi_args.size();

  jsi::Value result;
  if (this_val && this_val->kind == HermesValueKind_Object) {
    Borrowed<jsi::Object> thisObj(this_val->data.pointer);
    result =
        f.get().callWithThis(rt(hrt), thisObj.get(), args_data, args_count);
  } else {
    result = f.get().call(rt(hrt), args_data, args_count);
  }
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

struct HermesValue hermes__Function__CallAsConstructor(
    HermesRt* hrt,
    const void* func,
    const struct HermesValue* args,
    size_t argc) {
  HERMES_TRY
  Borrowed<jsi::Function> f(func);

  std::vector<jsi::Value> jsi_args;
  jsi_args.reserve(argc);
  for (size_t i = 0; i < argc; ++i) {
    jsi_args.push_back(c_to_jsi_value(rt(hrt), &args[i]));
  }

  const jsi::Value* args_data = jsi_args.data();
  size_t args_count = jsi_args.size();
  jsi::Value result =
      f.get().callAsConstructor(rt(hrt), args_data, args_count);
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

void* hermes__Function__CreateFromHostFunction(
    HermesRt* hrt,
    const void* name,
    unsigned int param_count,
    HermesHostFunctionCallback callback,
    void* user_data,
    HermesHostFunctionFinalizer finalizer) {
  // Take ownership of user_data before anything can fail, so the finalizer
  // runs exactly once on every path (including failure).
  std::shared_ptr<HostFunctionClosure> closure;
  try {
    closure = std::make_shared<HostFunctionClosure>();
  } catch (...) {
    if (finalizer && user_data) finalizer(user_data);
    set_native_error(hrt, "out of memory");
    return nullptr;
  }
  closure->hrt = hrt;
  closure->callback = callback;
  closure->user_data = user_data;
  closure->finalizer = finalizer;

  HERMES_TRY
  Borrowed<jsi::PropNameID> pni(name);

  jsi::Function func = jsi::Function::createFromHostFunction(
      rt(hrt),
      pni.get(),
      param_count,
      HostFunctionThunk{closure});

  return steal_pointer(std::move(func));
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Function__IsHostFunction(HermesRt* hrt, const void* func) {
  HERMES_TRY
  Borrowed<jsi::Function> f(func);
  return f.get().isHostFunction(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

void* hermes__Function__GetHostFunctionData(HermesRt* hrt, const void* func) {
  HERMES_TRY
  Borrowed<jsi::Function> f(func);
  const HostFunctionClosure* closure = host_function_closure(hrt, f.get());
  return closure ? closure->user_data : nullptr;
  HERMES_CATCH_PTR(hrt)
}

void* hermes__Function__GetHostFunctionDataIf(
    HermesRt* hrt,
    const void* func,
    HermesHostFunctionCallback expected_callback) {
  HERMES_TRY
  Borrowed<jsi::Function> f(func);
  const HostFunctionClosure* closure = host_function_closure(hrt, f.get());
  if (!closure || closure->callback != expected_callback) return nullptr;
  return closure->user_data;
  HERMES_CATCH_PTR(hrt)
}

void hermes__Function__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// Value
// ---------------------------------------------------------------------------

void hermes__Value__Release(struct HermesValue* val) {
  if (val) release_c_value(*val);
}

bool hermes__Value__StrictEquals(
    HermesRt* hrt,
    const struct HermesValue* a,
    const struct HermesValue* b) {
  HERMES_TRY
  jsi::Value va = c_to_jsi_value(rt(hrt), a);
  jsi::Value vb = c_to_jsi_value(rt(hrt), b);
  return jsi::Value::strictEquals(rt(hrt), va, vb);
  HERMES_CATCH_BOOL(hrt)
}

void* hermes__Value__ToString(HermesRt* hrt, const struct HermesValue* val) {
  HERMES_TRY
  jsi::Value v = c_to_jsi_value(rt(hrt), val);
  jsi::String str = v.toString(rt(hrt));
  return steal_pointer(std::move(str));
  HERMES_CATCH_PTR(hrt)
}

struct HermesValue hermes__Value__Clone(
    HermesRt* hrt,
    const struct HermesValue* val) {
  HERMES_TRY
  jsi::Value v = c_to_jsi_value(rt(hrt), val);
  return jsi_value_to_c(rt(hrt), std::move(v));
  HERMES_CATCH_VALUE(hrt)
}

// ---------------------------------------------------------------------------
// Symbol
// ---------------------------------------------------------------------------

void* hermes__Symbol__ToString(HermesRt* hrt, const void* sym) {
  HERMES_TRY
  Borrowed<jsi::Symbol> s(sym);
  std::string str = s.get().toString(rt(hrt));
  jsi::String js_str = jsi::String::createFromUtf8(
      rt(hrt), reinterpret_cast<const uint8_t*>(str.data()), str.size());
  return steal_pointer(std::move(js_str));
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Symbol__StrictEquals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  HERMES_TRY
  Borrowed<jsi::Symbol> sa(a);
  Borrowed<jsi::Symbol> sb(b);
  return jsi::Symbol::strictEquals(rt(hrt), sa.get(), sb.get());
  HERMES_CATCH_BOOL(hrt)
}

void hermes__Symbol__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// BigInt
// ---------------------------------------------------------------------------

void* hermes__BigInt__FromInt64(HermesRt* hrt, int64_t val) {
  HERMES_TRY
  jsi::BigInt bi = jsi::BigInt::fromInt64(rt(hrt), val);
  return steal_pointer(std::move(bi));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__BigInt__FromUint64(HermesRt* hrt, uint64_t val) {
  HERMES_TRY
  jsi::BigInt bi = jsi::BigInt::fromUint64(rt(hrt), val);
  return steal_pointer(std::move(bi));
  HERMES_CATCH_PTR(hrt)
}

bool hermes__BigInt__IsInt64(HermesRt* hrt, const void* bi) {
  HERMES_TRY
  Borrowed<jsi::BigInt> b(bi);
  return b.get().isInt64(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__BigInt__IsUint64(HermesRt* hrt, const void* bi) {
  HERMES_TRY
  Borrowed<jsi::BigInt> b(bi);
  return b.get().isUint64(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

uint64_t hermes__BigInt__Truncate(HermesRt* hrt, const void* bi) {
  HERMES_TRY
  Borrowed<jsi::BigInt> b(bi);
  return b.get().getUint64(rt(hrt));
  HERMES_CATCH_ZERO(hrt)
}

int64_t hermes__BigInt__GetInt64(HermesRt* hrt, const void* bi) {
  HERMES_TRY
  Borrowed<jsi::BigInt> b(bi);
  return b.get().getInt64(rt(hrt));
  HERMES_CATCH_ZERO(hrt)
}

void* hermes__BigInt__ToString(HermesRt* hrt, const void* bi, int radix) {
  HERMES_TRY
  Borrowed<jsi::BigInt> b(bi);
  jsi::String str = b.get().toString(rt(hrt), radix);
  return steal_pointer(std::move(str));
  HERMES_CATCH_PTR(hrt)
}

bool hermes__BigInt__StrictEquals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  HERMES_TRY
  Borrowed<jsi::BigInt> ba(a);
  Borrowed<jsi::BigInt> bb(b);
  return jsi::BigInt::strictEquals(rt(hrt), ba.get(), bb.get());
  HERMES_CATCH_BOOL(hrt)
}

void hermes__BigInt__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// WeakObject
// ---------------------------------------------------------------------------

void* hermes__WeakObject__Create(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  jsi::WeakObject wo(rt(hrt), o.get());
  return steal_pointer(std::move(wo));
  HERMES_CATCH_PTR(hrt)
}

struct HermesValue hermes__WeakObject__Lock(HermesRt* hrt, const void* wo) {
  HERMES_TRY
  Borrowed<jsi::WeakObject> w(wo);
  jsi::Value result = w.get().lock(rt(hrt));
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

void hermes__WeakObject__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

struct HermesValue hermes__Runtime__CreateValueFromJsonUtf8(
    HermesRt* hrt,
    const uint8_t* json,
    size_t len) {
  HERMES_TRY
  jsi::Value v = jsi::Value::createFromJsonUtf8(rt(hrt), json, len);
  return jsi_value_to_c(rt(hrt), std::move(v));
  HERMES_CATCH_VALUE(hrt)
}

// ---------------------------------------------------------------------------
// ArrayBuffer
// ---------------------------------------------------------------------------

void* hermes__ArrayBuffer__New(HermesRt* hrt, size_t size) {
  HERMES_TRY
  // Hermes stores the length as uint32_t and would silently truncate it.
  // Check before allocating.
  if (static_cast<uint64_t>(size) > std::numeric_limits<uint32_t>::max()) {
    throw std::length_error("ArrayBuffer is larger than 4 GiB");
  }
  auto buffer = std::make_shared<OwnedMutableBuffer>(size);
  jsi::ArrayBuffer ab(*hrt->runtime, std::move(buffer));
  return steal_pointer(std::move(ab));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__ArrayBuffer__NewExternal(
    HermesRt* hrt,
    uint8_t* data,
    size_t len,
    HermesExternalBufferFinalizer finalizer,
    void* user_data) {
  HERMES_TRY
  std::shared_ptr<ExternalMutableBuffer> buffer;
  try {
    buffer = std::make_shared<ExternalMutableBuffer>(
        data, len, finalizer, user_data);
  } catch (...) {
    // Nothing owns user_data yet.
    if (finalizer) finalizer(user_data);
    throw;
  }
  // From here on destroying `buffer` runs the finalizer, so every failure
  // below releases the memory exactly once.
  if (!data && len != 0) {
    throw std::invalid_argument("external ArrayBuffer data is null");
  }
  // Hermes stores the length as uint32_t and would silently truncate it.
  if (static_cast<uint64_t>(len) > std::numeric_limits<uint32_t>::max()) {
    throw std::length_error("external ArrayBuffer is larger than 4 GiB");
  }
  jsi::ArrayBuffer ab(*hrt->runtime, std::move(buffer));
  return steal_pointer(std::move(ab));
  HERMES_CATCH_PTR(hrt)
}

// A detached ArrayBuffer reads as empty (as `byteLength` does in JS); Hermes
// throws for size() and data() on one.
size_t hermes__ArrayBuffer__Size(HermesRt* hrt, const void* buf) {
  HERMES_TRY
  Borrowed<jsi::ArrayBuffer> ab(buf);
  if (ab.get().detached(rt(hrt))) return 0;
  return ab.get().size(rt(hrt));
  HERMES_CATCH_ZERO(hrt)
}

uint8_t* hermes__ArrayBuffer__Data(HermesRt* hrt, const void* buf) {
  HERMES_TRY
  Borrowed<jsi::ArrayBuffer> ab(buf);
  if (ab.get().detached(rt(hrt))) return nullptr;
  return ab.get().data(rt(hrt));
  HERMES_CATCH_PTR(hrt)
}

// ---------------------------------------------------------------------------
// Object extensions (NativeState, HostObject, ExternalMemory)
// ---------------------------------------------------------------------------

bool hermes__Object__SetExternalMemoryPressure(
    HermesRt* hrt,
    const void* obj,
    size_t amount) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  o.get().setExternalMemoryPressure(rt(hrt), amount);
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__HasNativeState(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  return o.get().hasNativeState<CNativeState>(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

void* hermes__Object__GetNativeState(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  if (!o.get().hasNativeState<CNativeState>(rt(hrt))) return nullptr;
  auto state = o.get().getNativeState<CNativeState>(rt(hrt));
  return state ? state->data() : nullptr;
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Object__SetNativeState(
    HermesRt* hrt,
    const void* obj,
    void* data,
    HermesNativeStateFinalizer finalizer) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  auto state = std::make_shared<CNativeState>(data, finalizer);
  o.get().setNativeState(rt(hrt), std::move(state));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

void* hermes__Object__CreateFromHostObject(
    HermesRt* hrt,
    HermesHostObjectGetCallback get_cb,
    HermesHostObjectSetCallback set_cb,
    HermesHostObjectGetPropertyNamesCallback get_names_cb,
    void* user_data,
    HermesHostObjectFinalizer finalizer) {
  // As with host functions: own user_data first so the finalizer always runs
  // exactly once.
  std::shared_ptr<CHostObject> ho;
  try {
    ho = std::make_shared<CHostObject>(
        hrt, get_cb, set_cb, get_names_cb, user_data, finalizer);
  } catch (...) {
    if (finalizer && user_data) finalizer(user_data);
    set_native_error(hrt, "out of memory");
    return nullptr;
  }
  HERMES_TRY
  jsi::Object obj = jsi::Object::createFromHostObject(rt(hrt), std::move(ho));
  return steal_pointer(std::move(obj));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__Object__GetHostObject(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  if (!o.get().isHostObject<CHostObject>(rt(hrt))) return nullptr;
  auto ho = o.get().getHostObject<CHostObject>(rt(hrt));
  return ho ? ho->userData() : nullptr;
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Object__IsHostObject(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  return o.get().isHostObject(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

void* hermes__Object__GetHostObjectIf(
    HermesRt* hrt,
    const void* obj,
    HermesHostObjectGetCallback expected_get_cb) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  if (!o.get().isHostObject<CHostObject>(rt(hrt))) return nullptr;
  auto ho = o.get().getHostObject<CHostObject>(rt(hrt));
  if (!ho || ho->getCallback() != expected_get_cb) return nullptr;
  return ho->userData();
  HERMES_CATCH_PTR(hrt)
}

void* hermes__Object__GetNativeStateIf(
    HermesRt* hrt,
    const void* obj,
    HermesNativeStateFinalizer expected_finalizer) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  if (!o.get().hasNativeState<CNativeState>(rt(hrt))) return nullptr;
  auto state = o.get().getNativeState<CNativeState>(rt(hrt));
  if (!state || state->finalizer() != expected_finalizer) return nullptr;
  return state->data();
  HERMES_CATCH_PTR(hrt)
}

// ---------------------------------------------------------------------------
// PreparedJavaScript
// ---------------------------------------------------------------------------

static facebook::hermes::IHermesRootAPI* getRootAPI();

HermesPreparedJs* hermes__Runtime__PrepareJavaScript(
    HermesRt* hrt,
    const uint8_t* data,
    size_t len,
    const char* url,
    size_t url_len) {
  HERMES_TRY
  std::string source_url(url, url_len);
  auto buf = std::make_shared<jsi::StringBuffer>(
      std::string(reinterpret_cast<const char*>(data), len));
  // Hermes stores a bytecode buffer as is and only validates it when the
  // script is evaluated. Check it here, so that a bad buffer is reported by
  // the call that supplied it. The copy above is aligned for bytecode.
  if (getRootAPI()->isHermesBytecode(buf->data(), buf->size())) {
    std::string error;
    if (!getRootAPI()->hermesBytecodeSanityCheck(
            buf->data(), buf->size(), &error)) {
      throw jsi::JSINativeException("Invalid Hermes bytecode: " + error);
    }
  }
  auto prepared = hrt->runtime->prepareJavaScript(buf, std::move(source_url));
  auto result = new HermesPreparedJs();
  result->prepared = std::move(prepared);
  return result;
  HERMES_CATCH_PTR(hrt)
}

struct HermesValue hermes__Runtime__EvaluatePreparedJavaScript(
    HermesRt* hrt,
    const HermesPreparedJs* prepared) {
  HERMES_TRY
  jsi::Value result =
      hrt->runtime->evaluatePreparedJavaScript(prepared->prepared);
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

void hermes__PreparedJavaScript__Delete(HermesPreparedJs* prepared) {
  delete prepared;
}

// ---------------------------------------------------------------------------
// Runtime info
// ---------------------------------------------------------------------------

char* hermes__Runtime__DescriptionAlloc(HermesRt* hrt, size_t* out_len) {
  HERMES_TRY
  return alloc_string(hrt->runtime->description(), out_len);
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Runtime__IsInspectable(HermesRt* hrt) {
  HERMES_TRY
  return hrt->runtime->isInspectable();
  HERMES_CATCH_BOOL(hrt)
}

// ---------------------------------------------------------------------------
// Evaluate with source map
// ---------------------------------------------------------------------------

struct HermesValue hermes__Runtime__EvaluateJavaScriptWithSourceMap(
    HermesRt* hrt,
    const uint8_t* data,
    size_t len,
    const uint8_t* source_map,
    size_t source_map_len,
    const char* url,
    size_t url_len) {
  HERMES_TRY
  std::string source_url(url, url_len);
  auto code_buf = std::make_shared<jsi::StringBuffer>(
      std::string(reinterpret_cast<const char*>(data), len));
  auto map_buf = std::make_shared<jsi::StringBuffer>(
      std::string(reinterpret_cast<const char*>(source_map), source_map_len));
  jsi::Value result = hrt->runtime->evaluateJavaScriptWithSourceMap(
      code_buf, map_buf, source_url);
  return jsi_value_to_c(rt(hrt), std::move(result));
  HERMES_CATCH_VALUE(hrt)
}

// ---------------------------------------------------------------------------
// HermesRuntime-specific
// ---------------------------------------------------------------------------

static facebook::hermes::IHermesRootAPI* getRootAPI() {
  static auto* api = jsi::castInterface<facebook::hermes::IHermesRootAPI>(
      facebook::hermes::makeHermesRootAPI());
  return api;
}

static facebook::hermes::IHermes* getIHermes(HermesRt* hrt) {
  return jsi::castInterface<facebook::hermes::IHermes>(hrt->runtime.get());
}

bool hermes__IsHermesBytecode(const uint8_t* data, size_t len) {
  return getRootAPI()->isHermesBytecode(data, len);
}

uint32_t hermes__GetBytecodeVersion(void) {
  return getRootAPI()->getBytecodeVersion();
}

void hermes__PrefetchHermesBytecode(const uint8_t* data, size_t len) {
  getRootAPI()->prefetchHermesBytecode(data, len);
}

bool hermes__HermesBytecodeSanityCheck(const uint8_t* data, size_t len) {
  return getRootAPI()->hermesBytecodeSanityCheck(data, len);
}

bool hermes__HermesBytecodeSanityCheckMsg(
    const uint8_t* data,
    size_t len,
    char** out_msg) {
  *out_msg = nullptr;
  try {
    std::string msg;
    if (getRootAPI()->hermesBytecodeSanityCheck(data, len, &msg)) return true;
    // NULL if the allocation fails; the caller then has no message.
    *out_msg = dup_bytes(msg.data(), msg.size());
  } catch (...) {
    // Building the message failed; report the failure without one.
  }
  return false;
}

void hermes__Runtime__WatchTimeLimit(HermesRt* hrt, uint32_t timeout_ms) {
#ifdef __wasi__
  wasi_time_limit_set(hrt, timeout_ms);
#else
  HERMES_TRY
  hrt->runtime->watchTimeLimit(timeout_ms);
  HERMES_CATCH_VOID(hrt)
#endif
}

void hermes__Runtime__UnwatchTimeLimit(HermesRt* hrt) {
#ifdef __wasi__
  wasi_time_limit_clear(hrt);
#else
  HERMES_TRY
  hrt->runtime->unwatchTimeLimit();
  HERMES_CATCH_VOID(hrt)
#endif
}

HermesInterruptHandle* hermes__Runtime__CreateInterruptHandle(HermesRt* hrt) {
  return new HermesInterruptHandle{hrt->interrupt};
}

bool hermes__InterruptHandle__TriggerTimeout(HermesInterruptHandle* handle) {
  std::lock_guard<std::mutex> lock(handle->state->mu);
  if (!handle->state->runtime) return false;
  handle->state->runtime->asyncTriggerTimeout();
  return true;
}

void hermes__InterruptHandle__Delete(HermesInterruptHandle* handle) {
  delete handle;
}

bool hermes__EnableSamplingProfiler(void) {
  return hermes__EnableSamplingProfilerHz(100);
}

bool hermes__EnableSamplingProfilerHz(double mean_hz_freq) {
  // Hermes throws std::logic_error when it was built without the profiler,
  // as on WASI.
  try {
    getRootAPI()->enableSamplingProfiler(mean_hz_freq);
    return true;
  } catch (...) {
    return false;
  }
}

void hermes__DisableSamplingProfiler(void) {
  try {
    getRootAPI()->disableSamplingProfiler();
  } catch (...) {
    // A build without the profiler has nothing to disable.
  }
}

bool hermes__DumpSampledTraceToFile(const char* filename) {
  // Hermes throws std::system_error if the file cannot be opened.
  try {
    getRootAPI()->dumpSampledTraceToFile(std::string(filename));
    return true;
  } catch (...) {
    return false;
  }
}

char* hermes__DumpSampledTraceAlloc(size_t* out_len) {
  // Hermes throws std::logic_error when it was built without the profiler.
  try {
    std::ostringstream os;
    getRootAPI()->dumpSampledTraceToStream(os);
    return alloc_string(os.str(), out_len);
  } catch (...) {
    return nullptr;
  }
}

// ---------------------------------------------------------------------------
// Fatal handler
// ---------------------------------------------------------------------------

static HermesFatalHandler g_fatal_handler = nullptr;

void hermes__SetFatalHandler(HermesFatalHandler handler) {
  g_fatal_handler = handler;
  if (handler) {
    getRootAPI()->setFatalHandler([](const std::string& msg) {
      if (g_fatal_handler) {
        g_fatal_handler(msg.data(), msg.size());
      }
    });
  } else {
    getRootAPI()->setFatalHandler(nullptr);
  }
}

// ---------------------------------------------------------------------------
// Bytecode epilogue
// ---------------------------------------------------------------------------

const uint8_t* hermes__GetBytecodeEpilogue(
    const uint8_t* data,
    size_t len,
    size_t* out_epilogue_len) {
  auto [ptr, size] = getRootAPI()->getBytecodeEpilogue(data, len);
  if (out_epilogue_len) *out_epilogue_len = size;
  return ptr;
}

// ---------------------------------------------------------------------------
// Code coverage profiler
// ---------------------------------------------------------------------------

bool hermes__IsCodeCoverageProfilerEnabled(void) {
  return getRootAPI()->isCodeCoverageProfilerEnabled();
}

void hermes__EnableCodeCoverageProfiler(void) {
  getRootAPI()->enableCodeCoverageProfiler();
}

void hermes__DisableCodeCoverageProfiler(void) {
  getRootAPI()->disableCodeCoverageProfiler();
}

// Writes `s` as `<decimal length>:<bytes>`, so the bytes may contain any
// value, including ':' and NUL.
static void write_counted(std::string& out, const std::string& s) {
  out += std::to_string(s.size());
  out += ':';
  out += s;
}

char* hermes__GetExecutedFunctionsAlloc(size_t* out_len) {
  try {
    auto executed = getRootAPI()->getExecutedFunctions();
    std::string out;
    out += std::to_string(executed.size());
    out += ';';
    for (const auto& [name, funcs] : executed) {
      write_counted(out, name);
      out += std::to_string(funcs.size());
      out += ';';
      for (const auto& f : funcs) write_counted(out, f);
    }
    return alloc_string(out, out_len);
  } catch (...) {
    return nullptr;
  }
}

// ---------------------------------------------------------------------------
// Per-runtime profiling
// ---------------------------------------------------------------------------

void hermes__Runtime__RegisterForProfiling(HermesRt* hrt) {
  HERMES_TRY
  getIHermes(hrt)->registerForProfiling();
  HERMES_CATCH_VOID(hrt)
}

void hermes__Runtime__UnregisterForProfiling(HermesRt* hrt) {
  HERMES_TRY
  getIHermes(hrt)->unregisterForProfiling();
  HERMES_CATCH_VOID(hrt)
}

char* hermes__Runtime__SampledTraceToDevToolsJSONAlloc(
    HermesRt* hrt,
    size_t* out_len) {
  HERMES_TRY
  std::ostringstream os;
  getIHermes(hrt)->sampledTraceToStreamInDevToolsFormat(os);
  return alloc_string(os.str(), out_len);
  HERMES_CATCH_PTR(hrt)
}

// ---------------------------------------------------------------------------
// Load segment
// ---------------------------------------------------------------------------

bool hermes__Runtime__LoadSegment(
    HermesRt* hrt,
    const uint8_t* data,
    size_t len,
    const struct HermesValue* context) {
  HERMES_TRY
  auto buf = std::make_unique<jsi::StringBuffer>(
      std::string(reinterpret_cast<const char*>(data), len));
  jsi::Value ctx = c_to_jsi_value(rt(hrt), context);
  getIHermes(hrt)->loadSegment(std::move(buf), ctx);
  return true;
  HERMES_CATCH_BOOL(hrt)
}

// ---------------------------------------------------------------------------
// Unique ID
// ---------------------------------------------------------------------------

uint64_t hermes__Object__GetUniqueID(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  return getIHermes(hrt)->getUniqueID(o.get());
  HERMES_CATCH_ZERO(hrt)
}

uint64_t hermes__String__GetUniqueID(HermesRt* hrt, const void* str) {
  HERMES_TRY
  Borrowed<jsi::String> s(str);
  return getIHermes(hrt)->getUniqueID(s.get());
  HERMES_CATCH_ZERO(hrt)
}

uint64_t hermes__Symbol__GetUniqueID(HermesRt* hrt, const void* sym) {
  HERMES_TRY
  Borrowed<jsi::Symbol> s(sym);
  return getIHermes(hrt)->getUniqueID(s.get());
  HERMES_CATCH_ZERO(hrt)
}

uint64_t hermes__BigInt__GetUniqueID(HermesRt* hrt, const void* bi) {
  HERMES_TRY
  Borrowed<jsi::BigInt> b(bi);
  return getIHermes(hrt)->getUniqueID(b.get());
  HERMES_CATCH_ZERO(hrt)
}

uint64_t hermes__PropNameID__GetUniqueID(HermesRt* hrt, const void* pni) {
  HERMES_TRY
  Borrowed<jsi::PropNameID> p(pni);
  return getIHermes(hrt)->getUniqueID(p.get());
  HERMES_CATCH_ZERO(hrt)
}

uint64_t hermes__Value__GetUniqueID(
    HermesRt* hrt,
    const struct HermesValue* val) {
  HERMES_TRY
  jsi::Value v = c_to_jsi_value(rt(hrt), val);
  return getIHermes(hrt)->getUniqueID(v);
  HERMES_CATCH_ZERO(hrt)
}

void* hermes__Runtime__GetObjectForID(HermesRt* hrt, uint64_t id) {
  HERMES_TRY
  // Null unless the ID names a live JS object.
  jsi::Value v = getIHermes(hrt)->getObjectForID(id);
  if (!v.isObject()) return nullptr;
  return steal_pointer(std::move(v).getObject(rt(hrt)));
  HERMES_CATCH_PTR(hrt)
}

// ---------------------------------------------------------------------------
// IO tracking
// ---------------------------------------------------------------------------

char* hermes__Runtime__GetIOTrackingInfoJSONAlloc(
    HermesRt* hrt,
    size_t* out_len) {
  HERMES_TRY
  return alloc_string(getIHermes(hrt)->getIOTrackingInfoJSON(), out_len);
  HERMES_CATCH_PTR(hrt)
}

// ---------------------------------------------------------------------------
// Reset timezone cache
// ---------------------------------------------------------------------------

void hermes__Runtime__ResetTimezoneCache(HermesRt* hrt) {
  HERMES_TRY
  getIHermes(hrt)->resetTimezoneCache();
  HERMES_CATCH_VOID(hrt)
}

// ---------------------------------------------------------------------------
// GC instrumentation
// ---------------------------------------------------------------------------

bool hermes__Runtime__CollectGarbage(
    HermesRt* hrt,
    const char* cause,
    size_t cause_len) {
  HERMES_TRY
  hrt->runtime->instrumentation().collectGarbage(
      std::string(cause, cause_len));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Runtime__GetHeapInfo(
    HermesRt* hrt,
    bool include_expensive,
    HermesHeapInfoCallback cb,
    void* user_data) {
  HERMES_TRY
  auto info = hrt->runtime->instrumentation().getHeapInfo(include_expensive);
  for (const auto& kv : info) {
    cb(kv.first.data(), kv.first.size(), kv.second, user_data);
  }
  return true;
  HERMES_CATCH_BOOL(hrt)
}

// The engine sizes a snapshot with a first pass that writes to the
// process-wide llvh::nulls() stream, which is not thread-safe, so snapshots
// of different runtimes must not be taken at the same time. Recursive, so
// that a write callback may itself take a snapshot of another runtime.
static std::recursive_mutex g_snapshot_mutex;

bool hermes__Runtime__CreateSnapshotToFile(
    HermesRt* hrt,
    const char* path,
    size_t path_len,
    bool capture_numeric_value) {
  HERMES_TRY
  std::lock_guard<std::recursive_mutex> lock(g_snapshot_mutex);
  hrt->runtime->instrumentation().createSnapshotToFile(
      std::string(path, path_len), {capture_numeric_value});
  return true;
  HERMES_CATCH_BOOL(hrt)
}

char* hermes__Runtime__GetRecordedGCStatsAlloc(HermesRt* hrt, size_t* out_len) {
  HERMES_TRY
  return alloc_string(
      hrt->runtime->instrumentation().getRecordedGCStats(), out_len);
  HERMES_CATCH_PTR(hrt)
}

// A std::streambuf that forwards everything written to it to a
// HermesWriteCallback. It does not buffer: the engine writes through an
// llvh::raw_os_ostream, which already does. Once the callback reports a
// failure the rest of the output is dropped.
class CallbackStreambuf final : public std::streambuf {
 public:
  CallbackStreambuf(HermesWriteCallback cb, void* user_data)
      : cb_(cb), user_data_(user_data) {}

  bool failed() const {
    return failed_;
  }

 protected:
  std::streamsize xsputn(const char* s, std::streamsize n) override {
    if (failed_) return 0;
    if (n > 0 && !cb_(s, static_cast<size_t>(n), user_data_)) {
      failed_ = true;
      return 0;
    }
    return n;
  }

  int_type overflow(int_type ch) override {
    if (traits_type::eq_int_type(ch, traits_type::eof())) {
      return traits_type::not_eof(ch);
    }
    char c = traits_type::to_char_type(ch);
    return xsputn(&c, 1) == 1 ? ch : traits_type::eof();
  }

 private:
  HermesWriteCallback cb_;
  void* user_data_;
  bool failed_ = false;
};

// Run `write` against a std::ostream backed by `cb`. Returns false with a
// pending error if the callback reported a failure.
static bool write_to_callback(
    HermesRt* hrt,
    HermesWriteCallback cb,
    void* user_data,
    const std::function<void(std::ostream&)>& write) {
  CallbackStreambuf buf(cb, user_data);
  std::ostream os(&buf);
  write(os);
  os.flush();
  if (buf.failed()) {
    set_native_error(hrt, "write callback failed");
    return false;
  }
  return true;
}

bool hermes__Runtime__CreateSnapshotToStream(
    HermesRt* hrt,
    bool capture_numeric_value,
    HermesWriteCallback cb,
    void* user_data) {
  HERMES_TRY
  std::lock_guard<std::recursive_mutex> lock(g_snapshot_mutex);
  return write_to_callback(hrt, cb, user_data, [&](std::ostream& os) {
    hrt->runtime->instrumentation().createSnapshotToStream(
        os, {capture_numeric_value});
  });
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Runtime__StartHeapSampling(
    HermesRt* hrt,
    size_t sampling_interval) {
  HERMES_TRY
  if (hrt->heap_sampling) {
    throw std::logic_error("heap sampling is already active");
  }
  if (hrt->heap_tracker) {
    throw std::logic_error(
        "cannot sample the heap while heap object stack traces are tracked");
  }
  hrt->runtime->instrumentation().startHeapSampling(sampling_interval);
  hrt->heap_sampling = true;
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Runtime__StopHeapSampling(
    HermesRt* hrt,
    HermesWriteCallback cb,
    void* user_data) {
  HERMES_TRY
  if (!hrt->heap_sampling) {
    throw std::logic_error("heap sampling is not active");
  }
  hrt->heap_sampling = false;
  return write_to_callback(hrt, cb, user_data, [&](std::ostream& os) {
    hrt->runtime->instrumentation().stopHeapSampling(os);
  });
  HERMES_CATCH_BOOL(hrt)
}

// The C callback behind an active heap object tracking session. Shared by the
// HermesRt and the std::function handed to the engine; the finalizer runs
// when the last of them lets go.
struct HeapFragmentTracker {
  HermesHeapFragmentCallback cb;
  void* user_data;
  HermesHeapFragmentFinalizer finalizer;
  bool failed = false;

  HeapFragmentTracker(
      HermesHeapFragmentCallback cb,
      void* user_data,
      HermesHeapFragmentFinalizer finalizer)
      : cb(cb), user_data(user_data), finalizer(finalizer) {}
  HeapFragmentTracker(const HeapFragmentTracker&) = delete;
  HeapFragmentTracker& operator=(const HeapFragmentTracker&) = delete;

  ~HeapFragmentTracker() {
    if (finalizer) finalizer(user_data);
  }
};

bool hermes__Runtime__StartTrackingHeapObjectStackTraces(
    HermesRt* hrt,
    HermesHeapFragmentCallback cb,
    void* user_data,
    HermesHeapFragmentFinalizer finalizer) {
  // Owns `user_data` from here on: every failure path below finalizes it.
  std::shared_ptr<HeapFragmentTracker> tracker;
  try {
    tracker = std::make_shared<HeapFragmentTracker>(cb, user_data, finalizer);
  } catch (...) {
    if (finalizer) finalizer(user_data);
    set_native_error(hrt, "out of memory");
    return false;
  }
  HERMES_TRY
  if (hrt->heap_tracker) {
    throw std::logic_error("heap object stack traces are already tracked");
  }
  if (hrt->heap_sampling) {
    throw std::logic_error(
        "cannot track heap object stack traces while the heap is sampled");
  }
  using Update = jsi::Instrumentation::HeapStatsUpdate;
  std::function<void(uint64_t, std::chrono::microseconds, std::vector<Update>)>
      fn;
  if (cb) {
    fn = [tracker](
             uint64_t last_seen_object_id,
             std::chrono::microseconds timestamp,
             std::vector<Update> stats) {
      if (tracker->failed) return;
      std::vector<HermesHeapStatsUpdate> out;
      out.reserve(stats.size());
      for (const auto& s : stats) {
        out.push_back({std::get<0>(s), std::get<1>(s), std::get<2>(s)});
      }
      if (!tracker->cb(
              last_seen_object_id,
              static_cast<uint64_t>(timestamp.count()),
              out.data(),
              out.size(),
              tracker->user_data)) {
        tracker->failed = true;
      }
    };
  }
  hrt->runtime->instrumentation().startTrackingHeapObjectStackTraces(
      std::move(fn));
  hrt->heap_tracker = std::move(tracker);
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Runtime__StopTrackingHeapObjectStackTraces(HermesRt* hrt) {
  HERMES_TRY
  if (!hrt->heap_tracker) {
    throw std::logic_error("heap object stack traces are not tracked");
  }
  // Let go of the tracker whether or not the engine throws; the engine drops
  // its copy of the callback when it stops.
  std::shared_ptr<HeapFragmentTracker> tracker = std::move(hrt->heap_tracker);
  hrt->heap_tracker = nullptr;
  hrt->runtime->instrumentation().stopTrackingHeapObjectStackTraces();
  if (tracker->failed) {
    throw std::runtime_error("heap object tracking callback failed");
  }
  return true;
  HERMES_CATCH_BOOL(hrt)
}

char* hermes__Runtime__FlushAndDisableBridgeTrafficTraceAlloc(
    HermesRt* hrt,
    size_t* out_len) {
  HERMES_TRY
  return alloc_string(
      hrt->runtime->instrumentation().flushAndDisableBridgeTrafficTrace(),
      out_len);
  HERMES_CATCH_PTR(hrt)
}

bool hermes__Runtime__WriteBasicBlockProfileTraceToFile(
    HermesRt* hrt,
    const char* path,
    size_t path_len) {
  HERMES_TRY
  hrt->runtime->instrumentation().writeBasicBlockProfileTraceToFile(
      std::string(path, path_len));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Runtime__DumpOpcodeStats(
    HermesRt* hrt,
    HermesWriteCallback cb,
    void* user_data) {
  HERMES_TRY
  return write_to_callback(hrt, cb, user_data, [&](std::ostream& os) {
    hrt->runtime->instrumentation().dumpOpcodeStats(os);
  });
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Runtime__DumpProfilerSymbolsToFile(
    HermesRt* hrt,
    const char* path,
    size_t path_len) {
  HERMES_TRY
  hrt->runtime->instrumentation().dumpProfilerSymbolsToFile(
      std::string(path, path_len));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

void* hermes__Runtime__CreateError(
    HermesRt* hrt,
    enum HermesErrorKind kind,
    const void* message) {
  HERMES_TRY
  Borrowed<jsi::String> msg(message);
  jsi::Runtime& r = rt(hrt);
  jsi::Value err;
  switch (kind) {
    case HermesErrorKind_Error:
      err = r.createError(msg.get());
      break;
    case HermesErrorKind_EvalError:
      err = r.createEvalError(msg.get());
      break;
    case HermesErrorKind_RangeError:
      err = r.createRangeError(msg.get());
      break;
    case HermesErrorKind_ReferenceError:
      err = r.createReferenceError(msg.get());
      break;
    case HermesErrorKind_SyntaxError:
      err = r.createSyntaxError(msg.get());
      break;
    case HermesErrorKind_TypeError:
      err = r.createTypeError(msg.get());
      break;
    case HermesErrorKind_URIError:
      err = r.createURIError(msg.get());
      break;
    default:
      throw std::invalid_argument("unknown HermesErrorKind");
  }
  return steal_pointer(std::move(err).getObject(r));
  HERMES_CATCH_PTR(hrt)
}

// ---------------------------------------------------------------------------
// String / Value / Array / ArrayBuffer additions
// ---------------------------------------------------------------------------

bool hermes__String__Length(HermesRt* hrt, const void* str, size_t* out_len) {
  HERMES_TRY
  Borrowed<jsi::String> s(str);
  *out_len = s.get().length(rt(hrt));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Value__IsInteger(const struct HermesValue* val) {
  return val->kind == HermesValueKind_Number &&
      jsi::Value(val->data.number).isInteger();
}

bool hermes__Array__Push(
    HermesRt* hrt,
    const void* arr,
    const struct HermesValue* vals,
    size_t count,
    size_t* out_len) {
  HERMES_TRY
  Borrowed<jsi::Array> a(arr);
  std::vector<jsi::Value> elements;
  elements.reserve(count);
  for (size_t i = 0; i < count; i++) {
    elements.push_back(c_to_jsi_value(rt(hrt), &vals[i]));
  }
  // Pass a const pointer so the (pointer, count) overload is chosen over the
  // variadic one.
  const jsi::Value* first = elements.data();
  *out_len = a.get().push(rt(hrt), first, elements.size());
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__ArrayBuffer__IsDetached(
    HermesRt* hrt,
    const void* buf,
    bool* out_detached) {
  HERMES_TRY
  Borrowed<jsi::ArrayBuffer> ab(buf);
  *out_detached = ab.get().detached(rt(hrt));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

HermesMutableBuffer* hermes__ArrayBuffer__TryGetMutableBuffer(
    HermesRt* hrt,
    const void* buf) {
  HERMES_TRY
  Borrowed<jsi::ArrayBuffer> ab(buf);
  auto mb = ab.get().tryGetMutableBuffer(rt(hrt));
  if (!mb) return nullptr;
  return new HermesMutableBuffer{std::move(mb)};
  HERMES_CATCH_PTR(hrt)
}

size_t hermes__MutableBuffer__Size(const HermesMutableBuffer* buf) {
  return buf->buffer->size();
}

uint8_t* hermes__MutableBuffer__Data(HermesMutableBuffer* buf) {
  return buf->buffer->data();
}

void hermes__MutableBuffer__Delete(HermesMutableBuffer* buf) {
  delete buf;
}

// ---------------------------------------------------------------------------
// TypedArray / Uint8Array
// ---------------------------------------------------------------------------

bool hermes__Object__IsTypedArray(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  return o.get().isTypedArray(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__Object__IsUint8Array(HermesRt* hrt, const void* obj) {
  HERMES_TRY
  Borrowed<jsi::Object> o(obj);
  return o.get().isUint8Array(rt(hrt));
  HERMES_CATCH_BOOL(hrt)
}

void* hermes__TypedArray__Buffer(HermesRt* hrt, const void* ta) {
  HERMES_TRY
  Borrowed<jsi::TypedArray> t(ta);
  return steal_pointer(t.get().buffer(rt(hrt)));
  HERMES_CATCH_PTR(hrt)
}

bool hermes__TypedArray__ByteOffset(HermesRt* hrt, const void* ta, size_t* out) {
  HERMES_TRY
  Borrowed<jsi::TypedArray> t(ta);
  *out = t.get().byteOffset(rt(hrt));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__TypedArray__ByteLength(HermesRt* hrt, const void* ta, size_t* out) {
  HERMES_TRY
  Borrowed<jsi::TypedArray> t(ta);
  *out = t.get().byteLength(rt(hrt));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

bool hermes__TypedArray__Length(HermesRt* hrt, const void* ta, size_t* out) {
  HERMES_TRY
  Borrowed<jsi::TypedArray> t(ta);
  *out = t.get().length(rt(hrt));
  return true;
  HERMES_CATCH_BOOL(hrt)
}

void* hermes__Uint8Array__New(HermesRt* hrt, size_t length) {
  HERMES_TRY
  jsi::Uint8Array arr(rt(hrt), length);
  return steal_pointer(std::move(arr));
  HERMES_CATCH_PTR(hrt)
}

void* hermes__Uint8Array__NewWithBuffer(
    HermesRt* hrt,
    const void* buf,
    size_t offset,
    size_t length) {
  HERMES_TRY
  Borrowed<jsi::ArrayBuffer> ab(buf);
  // Hermes does not validate these, and an out-of-range view would read and
  // write outside the buffer.
  if (ab.get().detached(rt(hrt))) {
    throw std::invalid_argument(
        "cannot create a Uint8Array on a detached ArrayBuffer");
  }
  size_t size = ab.get().size(rt(hrt));
  if (offset > size || length > size - offset) {
    throw std::out_of_range("Uint8Array view is outside the ArrayBuffer");
  }
  jsi::Uint8Array arr(rt(hrt), ab.get(), offset, length);
  return steal_pointer(std::move(arr));
  HERMES_CATCH_PTR(hrt)
}

// ---------------------------------------------------------------------------
// Event loop control
// ---------------------------------------------------------------------------

bool hermes__Runtime__SetEventLoopControl(
    HermesRt* hrt,
    HermesScheduleTaskCallback schedule_cb,
    HermesRegisterTaskQueueSourceCallback register_cb,
    HermesUnregisterTaskQueueSourceCallback unregister_cb,
    void* user_data,
    HermesEventLoopControlFinalizer finalizer) {
  HERMES_TRY
  auto control = std::make_unique<CEventLoopControl>(
      hrt, schedule_cb, register_cb, unregister_cb, user_data, finalizer);
  auto* setter = jsi::castInterface<facebook::hermes::ISetEventLoopControl>(
      hrt->runtime.get());
  if (!setter || !schedule_cb) {
    set_native_error(
        hrt,
        !setter ? "runtime does not support event loop control"
                : "schedule callback must not be null");
    // `control` is destroyed here and runs the finalizer.
    return false;
  }
  setter->setEventLoopControl(control.get());
  if (hrt->event_loop) {
    hrt->retired_event_loops.push_back(std::move(hrt->event_loop));
  }
  hrt->event_loop = std::move(control);
  return true;
  HERMES_CATCH_BOOL(hrt)
}

void hermes__Runtime__ClearEventLoopControl(HermesRt* hrt) {
  if (!hrt->event_loop) return;
  auto* setter = jsi::castInterface<facebook::hermes::ISetEventLoopControl>(
      hrt->runtime.get());
  if (setter) setter->setEventLoopControl(nullptr);
  hrt->retired_event_loops.push_back(std::move(hrt->event_loop));
}

void* hermes__Runtime__GetEventLoopControl(
    HermesRt* hrt,
    HermesEventLoopControlFinalizer* out_finalizer) {
  *out_finalizer = nullptr;
  auto* setter = jsi::castInterface<facebook::hermes::ISetEventLoopControl>(
      hrt->runtime.get());
  // Only a control installed through this binding has user data to return.
  if (!setter || !hrt->event_loop ||
      setter->getEventLoopControl() != hrt->event_loop.get()) {
    return nullptr;
  }
  *out_finalizer = hrt->event_loop->finalizer();
  return hrt->event_loop->userData();
}

bool hermes__Task__Run(HermesRt* hrt, HermesTask* task) {
  const char* reject = nullptr;
  if (task->owner_alive.expired() || task->owner != hrt) {
    reject = "task belongs to a different or destroyed runtime";
  } else if (t_in_schedule_callback) {
    reject = "tasks cannot run inside the schedule callback";
  }
  if (reject) {
    set_native_error(hrt, reject);
    return false;
  }
  HERMES_TRY
  task->fn();
  return true;
  HERMES_CATCH_BOOL(hrt)
}

void hermes__Task__Delete(HermesTask* task) {
  delete task;
}

} // extern "C"
