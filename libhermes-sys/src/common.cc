// Error recording shared by every part of the binding.

#include "binding_internal.hpp"

#include <hermes/Public/JSOutOfMemoryError.h>

#include <cstring>
#include <exception>
#include <stdexcept>
#include <string>
#include <typeinfo>
#if !defined(_MSC_VER)
#include <cxxabi.h>
#endif

namespace hermes_binding {

char* dup_bytes(const char* s, size_t len) {
  char* p = static_cast<char*>(malloc(len + 1));
  if (!p) return nullptr;
  memcpy(p, s, len);
  p[len] = '\0';
  return p;
}

char* alloc_string(const std::string& s, size_t* out_len) {
  char* out = dup_bytes(s.data(), s.size());
  if (!out) throw std::bad_alloc();
  *out_len = s.size();
  return out;
}

uint16_t* alloc_u16string(const std::u16string& s, size_t* out_len) {
  static_assert(
      sizeof(char16_t) == sizeof(uint16_t), "char16_t must be 16 bits wide");
  size_t bytes = s.size() * sizeof(char16_t);
  uint16_t* out = static_cast<uint16_t*>(malloc(bytes ? bytes : 1));
  if (!out) throw std::bad_alloc();
  memcpy(out, s.data(), bytes);
  *out_len = s.size();
  return out;
}

void set_native_error(HermesRt* hrt, const char* msg) {
  hrt->clearError();
  hrt->setMessage(msg, strlen(msg));
}

namespace {

// Heap exhaustion (HERMESVM_EXCEPTION_ON_OOM) arrives as a C++ exception
// rather than a JS value; report it with a recognisable prefix.
void set_oom_error(HermesRt* hrt, const char* detail) {
  std::string msg = std::string("Out of memory: ") + detail;
  // Keep only the first line; the rest is an internal call stack dump.
  size_t nl = msg.find('\n');
  if (nl != std::string::npos) msg.resize(nl);
  hrt->clearError();
  hrt->setMessage(msg.data(), msg.size());
}

void set_js_error(HermesRt* hrt, const jsi::JSError& e) {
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

} // namespace

namespace {

// Why the last runtime creation on this thread failed, until taken with
// hermes__Runtime__TakeCreateError. Thread-local because no runtime exists
// to hold it.
thread_local std::string t_create_error;
thread_local bool t_has_create_error = false;

// Never throws: if the message cannot be copied, no reason is reported.
void store_create_error(const char* reason, const char* type) noexcept {
  try {
    t_create_error = reason;
    if (type) {
      t_create_error += " of type ";
      t_create_error += type;
    }
    t_has_create_error = true;
  } catch (...) {
    clear_create_error();
  }
}

} // namespace

void record_create_exception() {
  try {
    throw;
  } catch (const std::exception& e) {
    store_create_error(e.what(), nullptr);
  } catch (...) {
    const char* type = nullptr;
#if !defined(_MSC_VER)
    // The type name where the C++ ABI tells it (everywhere but MSVC).
    if (const std::type_info* t = abi::__cxa_current_exception_type()) {
      type = t->name();
    }
#endif
    store_create_error("unknown C++ exception", type);
  }
}

void set_create_error(const char* reason) noexcept {
  store_create_error(reason, nullptr);
}

void clear_create_error() noexcept {
  t_create_error.clear();
  t_has_create_error = false;
}

char* take_create_error(size_t* out_len) noexcept {
  if (out_len) *out_len = 0;
  if (!t_has_create_error) return nullptr;
  char* msg = dup_bytes(t_create_error.data(), t_create_error.size());
  if (msg && out_len) *out_len = t_create_error.size();
  clear_create_error();
  return msg; // Caller must hermes__Free() this.
}

void record_current_exception(HermesRt* hrt) {
  try {
    throw;
  } catch (const jsi::JSError& e) {
    set_js_error(hrt, e);
  } catch (const ::hermes::vm::JSOutOfMemoryError& e) {
    set_oom_error(hrt, e.what());
  } catch (const std::exception& e) {
    set_native_error(hrt, e.what());
  } catch (...) {
    set_native_error(hrt, "unknown C++ exception");
  }
}

void throw_pending(HermesRt* hrt, jsi::Runtime& runtime) {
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

} // namespace hermes_binding

void HermesRt::setMessage(const char* msg, size_t len) {
  free(pending_error_message);
  pending_error_message = hermes_binding::dup_bytes(msg, len);
  pending_error_message_len = pending_error_message ? len : 0;
}

void HermesRt::setStack(const char* stack, size_t len) {
  free(pending_error_stack);
  pending_error_stack = hermes_binding::dup_bytes(stack, len);
  pending_error_stack_len = pending_error_stack ? len : 0;
}
