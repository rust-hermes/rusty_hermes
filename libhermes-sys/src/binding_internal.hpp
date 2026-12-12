// Internals shared by the binding's translation units. Not part of the C API.
//
// Invariants:
//  * No C++ exception crosses the extern "C" boundary. Every entry point that
//    calls into JSI runs its body through guard() / guard_or(), which record
//    the failure on the HermesRt and return a sentinel.
//  * Callbacks into the embedder (host functions, host objects) report errors
//    by setting a pending error on the runtime; the binding converts that into
//    a thrown jsi::JSError so JavaScript observes a real exception.
//  * Ownership of PointerValues is explicit: "steal" transfers to C, "borrow"
//    wraps without transfer, and jsi_value_to_c / owned_c_to_jsi move
//    ownership across the boundary.
//
// The binding is split by area:
//   common.cc          error recording and the shared exception handler
//   runtime.cc         configuration, lifecycle, runtime data, pending
//                      errors, evaluation, time limits
//   values.cc          String, PropNameID, Symbol, BigInt, Value
//   object.cc          Object, WeakObject, NativeState, HostObject
//   array.cc           Array, ArrayBuffer, TypedArray, MutableBuffer
//   function.cc        Function and host functions
//   hermes_api.cc      Hermes-specific APIs: bytecode, profilers, unique IDs
//   instrumentation.cc GC instrumentation, heap snapshots and sampling
//   event_loop.cc      event loop control and tasks

#ifndef HERMES_BINDING_INTERNAL_HPP
#define HERMES_BINDING_INTERNAL_HPP

#include "binding.hpp"

#include <hermes/hermes.h>
#include <jsi/hermes-interfaces.h>
#include <jsi/jsi.h>

#include <cstddef>
#include <cstdlib>
#include <functional>
#include <memory>
#include <mutex>
#include <new>
#include <string>
#include <tuple>
#include <type_traits>
#include <utility>
#include <vector>

namespace jsi = facebook::jsi;

// ---------------------------------------------------------------------------
// Layout assumptions. The binding reinterprets jsi::Pointer subclasses as a
// single PointerValue*; fail loudly at compile time if JSI ever changes that.
// ---------------------------------------------------------------------------

static_assert(
    sizeof(jsi::Pointer) == sizeof(void*),
    "jsi::Pointer must be exactly one PointerValue*");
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

// Bridges jsi IEventLoopControl to C callbacks. Defined here because HermesRt
// owns instances of it; the methods that run tasks live in event_loop.cc.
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

  void scheduleTask(const std::function<void()>& task) override;

  uint64_t registerTaskQueueSource() override {
    return register_cb_ ? register_cb_(user_data_) : 0;
  }

  void unregisterTaskQueueSource(uint64_t source_id) override {
    if (unregister_cb_) unregister_cb_(source_id, user_data_);
  }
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

namespace hermes_binding {

// ---------------------------------------------------------------------------
// Error recording (common.cc)
// ---------------------------------------------------------------------------

// Copy `len` bytes into a NUL-terminated malloc'd buffer, or NULL.
char* dup_bytes(const char* s, size_t len);

// Copy `s` into a buffer the caller frees with hermes__Free and write its
// length. Throws std::bad_alloc if the allocation fails.
char* alloc_string(const std::string& s, size_t* out_len);

// Copy `s` into a buffer of UTF-16 code units the caller frees with
// hermes__Free and write its length in code units. Throws std::bad_alloc if
// the allocation fails. The buffer comes from malloc, so it is aligned for
// uint16_t, and it is never NULL, also for an empty string.
uint16_t* alloc_u16string(const std::u16string& s, size_t* out_len);

void set_native_error(HermesRt* hrt, const char* msg);

// Record the exception being handled on `hrt`. Must be called from inside a
// catch block: it rethrows and classifies the current exception. Order
// matters: jsi::JSError derives from std::exception.
void record_current_exception(HermesRt* hrt);

// Record the exception being handled as the reason a runtime could not be
// created, for hermes__Runtime__TakeCreateError. Must be called from inside a
// catch block, like record_current_exception.
void record_create_exception();
// Forget the reason recorded on this thread.
// Records `reason` as why runtime creation failed on this thread.
void set_create_error(const char* reason) noexcept;
void clear_create_error() noexcept;
// The reason recorded on this thread, in a buffer the caller frees with
// hermes__Free, or NULL if there is none; then forget it.
char* take_create_error(size_t* out_len) noexcept;

// Convert the runtime's pending error into a thrown jsi::JSError. Used after
// an embedder callback returns with an error set.
[[noreturn]] void throw_pending(HermesRt* hrt, jsi::Runtime& runtime);

// The process-wide Hermes root API (hermes_api.cc).
facebook::hermes::IHermesRootAPI* root_api();

// ---------------------------------------------------------------------------
// Conversion helpers between C HermesValue and C++ jsi::Value
// ---------------------------------------------------------------------------

// Get the jsi::Runtime& from HermesRt.
inline jsi::Runtime& rt(HermesRt* hrt) {
  return *hrt->runtime;
}

// Helper: make an undefined HermesValue (used as error-return sentinel).
inline HermesValue make_undefined() {
  HermesValue v;
  v.kind = HermesValueKind_Undefined;
  v.data.number = 0;
  return v;
}

// Extract a PointerValue* from a JSI Pointer-derived type and prevent
// the C++ destructor from invalidating it (we transfer ownership to C).
template <typename T>
void* steal_pointer(T&& val) {
  using U = typename std::remove_reference<T>::type;
  static_assert(std::is_base_of<jsi::Pointer, U>::value, "not a jsi::Pointer");
  static_assert(sizeof(U) == sizeof(void*), "unexpected jsi::Pointer layout");
  RuntimeAccessor::PV* pv =
      RuntimeAccessor::getPointerValue(static_cast<jsi::Pointer&>(val));
  // Null the Pointer's internal ptr_ so ~Pointer() won't call invalidate().
  *reinterpret_cast<void**>(&val) = nullptr;
  return static_cast<void*>(pv);
}

// A JSI Pointer type wrapped around a PointerValue the C side owns, without
// cloning it. The destructor nulls the Pointer's internal ptr_ again, so the
// PointerValue is not invalidated.
template <typename T>
class Borrowed {
  static_assert(std::is_base_of<jsi::Pointer, T>::value, "not a jsi::Pointer");
  static_assert(sizeof(T) == sizeof(void*), "unexpected jsi::Pointer layout");

 public:
  explicit Borrowed(const void* pv)
      : val_(RuntimeAccessor::make<T>(
            static_cast<RuntimeAccessor::PV*>(const_cast<void*>(pv)))) {}
  ~Borrowed() {
    *reinterpret_cast<void**>(&val_) = nullptr;
  }
  Borrowed(const Borrowed&) = delete;
  Borrowed& operator=(const Borrowed&) = delete;

  T& get() {
    return val_;
  }

 private:
  T val_;
};

// Fill `out` from a primitive jsi::Value. Returns false for pointer kinds.
inline bool primitive_to_c(const jsi::Value& value, HermesValue& out) {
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
inline HermesValue jsi_value_to_c(jsi::Runtime& runtime, jsi::Value&& val) {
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
inline jsi::Value c_to_jsi_value(jsi::Runtime& runtime, const HermesValue* val) {
  switch (val->kind) {
    case HermesValueKind_Undefined:
      return jsi::Value::undefined();
    case HermesValueKind_Null:
      return jsi::Value(nullptr);
    case HermesValueKind_Boolean:
      return jsi::Value(val->data.boolean);
    case HermesValueKind_Number:
      return jsi::Value(val->data.number);
    case HermesValueKind_Symbol:
      return jsi::Value(
          runtime, Borrowed<jsi::Symbol>(val->data.pointer).get());
    case HermesValueKind_BigInt:
      return jsi::Value(
          runtime, Borrowed<jsi::BigInt>(val->data.pointer).get());
    case HermesValueKind_String:
      return jsi::Value(
          runtime, Borrowed<jsi::String>(val->data.pointer).get());
    case HermesValueKind_Object:
      return jsi::Value(
          runtime, Borrowed<jsi::Object>(val->data.pointer).get());
  }
  return jsi::Value::undefined();
}

// Build a jsi::Value that TAKES OWNERSHIP of the PointerValue in `val`.
inline jsi::Value owned_c_to_jsi(const HermesValue& val) {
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
inline HermesValue borrow_value(const jsi::Value& value) {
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

inline void release_c_value(HermesValue& val) {
  if (val.kind >= HermesValueKind_Symbol && val.data.pointer) {
    RuntimeAccessor::release(val.data.pointer);
    val.data.pointer = nullptr;
  }
}

// ---------------------------------------------------------------------------
// The guard every fallible entry point runs its body through
// ---------------------------------------------------------------------------
//
//   bool hermes__Object__HasProperty__String(
//       HermesRt* hrt, const void* obj, const void* name, bool* out) {
//     return guard(hrt, obj, name, [&](jsi::Object& o, jsi::String& n) {
//       *out = o.hasProperty(rt(hrt), n);
//       return true;
//     });
//   }
//
// The last argument is the body. The arguments between the runtime and the
// body are PointerValues owned by the caller; each is passed to the body as
// the JSI type its parameter names, borrowed for the duration of the call.
// Any exception the body throws is recorded on the runtime (see
// record_current_exception) and the entry point returns failure_value<R>(),
// or the fallback given to guard_or.

// The value an entry point returning R reports failure with.
template <typename R>
R failure_value() {
  if constexpr (std::is_same<R, HermesValue>::value) {
    return make_undefined();
  } else {
    static_assert(
        std::is_pointer<R>::value || std::is_arithmetic<R>::value,
        "no failure value for this return type");
    return R{};
  }
}

namespace detail {

// The signature of a (non-generic) lambda's call operator.
template <typename M>
struct call_signature;
template <typename C, typename R, typename... A>
struct call_signature<R (C::*)(A...) const> {
  using result = R;
  using args = std::tuple<A...>;
};
template <typename C, typename R, typename... A>
struct call_signature<R (C::*)(A...)> {
  using result = R;
  using args = std::tuple<A...>;
};

template <typename F>
using body_signature =
    call_signature<decltype(&std::remove_reference<F>::type::operator())>;

template <typename F>
using body_result = typename body_signature<F>::result;

// Call `body` with each PointerValue borrowed as its parameter's type. The
// Borrowed temporaries live until the end of the full expression, that is,
// until the body has returned.
template <typename Params, typename F, typename Args, std::size_t... I>
decltype(auto) invoke_borrowed(F& body, Args& args, std::index_sequence<I...>) {
  return body(Borrowed<typename std::decay<
                  typename std::tuple_element<I, Params>::type>::type>(
                  std::get<I>(args))
                  .get()...);
}

template <typename F, typename... Args>
decltype(auto) invoke_body(Args&&... args) {
  constexpr std::size_t n = sizeof...(Args) - 1;
  auto all = std::forward_as_tuple(args...);
  auto& body = std::get<n>(all);
  using Params = typename body_signature<F>::args;
  static_assert(
      std::tuple_size<Params>::value == n,
      "the body takes one parameter per borrowed PointerValue");
  return invoke_borrowed<Params>(body, all, std::make_index_sequence<n>());
}

template <typename... Args>
using last_t =
    typename std::tuple_element<sizeof...(Args) - 1, std::tuple<Args...>>::type;

} // namespace detail

// Run the body (the last argument) and return its result, or `fallback` if it
// throws. See the comment above.
template <typename R, typename... Args>
R guard_or(HermesRt* hrt, R fallback, Args&&... args) {
  using F = detail::last_t<Args...>;
  try {
    return detail::invoke_body<F>(std::forward<Args>(args)...);
  } catch (...) {
    record_current_exception(hrt);
    return fallback;
  }
}

template <typename... Args>
detail::body_result<detail::last_t<Args...>> guard(
    HermesRt* hrt,
    Args&&... args) {
  using F = detail::last_t<Args...>;
  using R = detail::body_result<F>;
  if constexpr (std::is_void<R>::value) {
    try {
      detail::invoke_body<F>(std::forward<Args>(args)...);
    } catch (...) {
      record_current_exception(hrt);
    }
  } else {
    return guard_or<R>(hrt, failure_value<R>(), std::forward<Args>(args)...);
  }
}

// ---------------------------------------------------------------------------
// Argument buffers
// ---------------------------------------------------------------------------

// A buffer of up to `count` T built in place, kept inline for the common
// small argument lists so a call does not allocate, and on the heap beyond.
// Elements are appended with emplace_back and destroyed with the buffer.
template <typename T, std::size_t Inline = 8>
class ArgBuffer {
 public:
  explicit ArgBuffer(std::size_t capacity)
      : data_(
            capacity <= Inline ? reinterpret_cast<T*>(inline_)
                               : std::allocator<T>().allocate(capacity)),
        capacity_(capacity) {}

  ~ArgBuffer() {
    for (std::size_t i = size_; i > 0; --i) data_[i - 1].~T();
    if (capacity_ > Inline) std::allocator<T>().deallocate(data_, capacity_);
  }

  ArgBuffer(const ArgBuffer&) = delete;
  ArgBuffer& operator=(const ArgBuffer&) = delete;

  template <typename... A>
  void emplace_back(A&&... a) {
    new (data_ + size_) T(std::forward<A>(a)...);
    ++size_;
  }

  T* data() {
    return data_;
  }
  const T* data() const {
    return data_;
  }
  std::size_t size() const {
    return size_;
  }

 private:
  alignas(T) unsigned char inline_[Inline * sizeof(T)];
  T* data_;
  std::size_t capacity_;
  std::size_t size_ = 0;
};

// Clone C argument values into jsi::Values.
class JsiArgs : public ArgBuffer<jsi::Value> {
 public:
  JsiArgs(jsi::Runtime& runtime, const HermesValue* args, std::size_t count)
      : ArgBuffer<jsi::Value>(count) {
    for (std::size_t i = 0; i < count; ++i) {
      emplace_back(c_to_jsi_value(runtime, &args[i]));
    }
  }
};

} // namespace hermes_binding

#endif // HERMES_BINDING_INTERNAL_HPP
