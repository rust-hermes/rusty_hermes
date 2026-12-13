// Functions and host functions.

#include "binding_internal.hpp"

using namespace hermes_binding;

extern "C" {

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
    ArgBuffer<HermesValue> c_args(count);
    for (size_t i = 0; i < count; ++i) {
      c_args.emplace_back(borrow_value(args[i]));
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
// C++ linkage for this helper, which can throw: MSVC's /EHsc assumes that
// functions with C linkage never do, and drops the handlers around them.
extern "C++" {
static const HostFunctionClosure* host_function_closure(
    HermesRt* hrt, const jsi::Function& func) {
  if (!func.isHostFunction(rt(hrt))) return nullptr;
  const HostFunctionThunk* thunk =
      func.getHostFunction(rt(hrt)).target<HostFunctionThunk>();
  return thunk ? thunk->closure.get() : nullptr;
}
} // extern "C++"

struct HermesValue hermes__Function__Call(
    HermesRt* hrt,
    const void* func,
    const struct HermesValue* this_val,
    const struct HermesValue* args,
    size_t argc) {
  return guard(hrt, func, [&](jsi::Function& f) {
    // Convert args from C to jsi::Value, inline for short argument lists.
    JsiArgs jsi_args(rt(hrt), args, argc);
    const jsi::Value* args_data = jsi_args.data();
    size_t args_count = jsi_args.size();

    // The result is converted straight from the temporary, without moving
    // it into a local first.
    if (this_val && this_val->kind == HermesValueKind_Object) {
      Borrowed<jsi::Object> thisObj(this_val->data.pointer);
      return jsi_value_to_c(
          rt(hrt),
          f.callWithThis(rt(hrt), thisObj.get(), args_data, args_count));
    }
    return jsi_value_to_c(rt(hrt), f.call(rt(hrt), args_data, args_count));
  });
}

struct HermesValue hermes__Function__CallAsConstructor(
    HermesRt* hrt,
    const void* func,
    const struct HermesValue* args,
    size_t argc) {
  return guard(hrt, func, [&](jsi::Function& f) {
    JsiArgs jsi_args(rt(hrt), args, argc);
    const jsi::Value* args_data = jsi_args.data();
    size_t args_count = jsi_args.size();
    jsi::Value result =
        f.callAsConstructor(rt(hrt), args_data, args_count);
    return jsi_value_to_c(rt(hrt), std::move(result));
  });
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

  return guard(hrt, name, [&](jsi::PropNameID& pni) {
    jsi::Function func = jsi::Function::createFromHostFunction(
        rt(hrt),
        pni,
        param_count,
        HostFunctionThunk{closure});

    return steal_pointer(std::move(func));
  });
}

bool hermes__Function__IsHostFunction(HermesRt* hrt, const void* func) {
  return guard(hrt, func, [&](jsi::Function& f) {
    return f.isHostFunction(rt(hrt));
  });
}

void* hermes__Function__GetHostFunctionData(HermesRt* hrt, const void* func) {
  return guard(hrt, func, [&](jsi::Function& f) {
    const HostFunctionClosure* closure = host_function_closure(hrt, f);
    return closure ? closure->user_data : nullptr;
  });
}

void* hermes__Function__GetHostFunctionDataIf(
    HermesRt* hrt,
    const void* func,
    HermesHostFunctionCallback expected_callback) {
  return guard(hrt, func, [&](jsi::Function& f) -> void* {
    const HostFunctionClosure* closure = host_function_closure(hrt, f);
    if (!closure || closure->callback != expected_callback) return nullptr;
    return closure->user_data;
  });
}

void hermes__Function__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

} // extern "C"
