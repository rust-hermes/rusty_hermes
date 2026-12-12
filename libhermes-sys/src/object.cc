// Objects, WeakObjects, NativeState and HostObjects.

#include "binding_internal.hpp"

using namespace hermes_binding;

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

extern "C" {

// ---------------------------------------------------------------------------
// Object
// ---------------------------------------------------------------------------

void* hermes__Object__New(HermesRt* hrt) {
  return guard(hrt, [&] {
    jsi::Object obj(rt(hrt));
    return steal_pointer(std::move(obj));
  });
}

struct HermesValue hermes__Object__GetProperty__String(
    HermesRt* hrt,
    const void* obj,
    const void* name) {
  return guard(hrt, obj, name, [&](jsi::Object& o, jsi::String& n) {
    jsi::Value result = o.getProperty(rt(hrt), n);
    return jsi_value_to_c(rt(hrt), std::move(result));
  });
}

struct HermesValue hermes__Object__GetProperty__PropNameID(
    HermesRt* hrt,
    const void* obj,
    const void* name) {
  return guard(hrt, obj, name, [&](jsi::Object& o, jsi::PropNameID& n) {
    jsi::Value result = o.getProperty(rt(hrt), n);
    return jsi_value_to_c(rt(hrt), std::move(result));
  });
}

bool hermes__Object__SetProperty__String(
    HermesRt* hrt,
    const void* obj,
    const void* name,
    const struct HermesValue* val) {
  return guard(hrt, obj, name, [&](jsi::Object& o, jsi::String& n) {
    jsi::Value v = c_to_jsi_value(rt(hrt), val);
    o.setProperty(rt(hrt), n, std::move(v));
    return true;
  });
}

bool hermes__Object__SetProperty__PropNameID(
    HermesRt* hrt,
    const void* obj,
    const void* name,
    const struct HermesValue* val) {
  return guard(hrt, obj, name, [&](jsi::Object& o, jsi::PropNameID& n) {
    jsi::Value v = c_to_jsi_value(rt(hrt), val);
    o.setProperty(rt(hrt), n, std::move(v));
    return true;
  });
}

bool hermes__Object__HasProperty__String(
    HermesRt* hrt,
    const void* obj,
    const void* name,
    bool* out) {
  return guard(hrt, obj, name, [&](jsi::Object& o, jsi::String& n) {
    *out = o.hasProperty(rt(hrt), n);
    return true;
  });
}

bool hermes__Object__HasProperty__PropNameID(
    HermesRt* hrt,
    const void* obj,
    const void* name,
    bool* out) {
  return guard(hrt, obj, name, [&](jsi::Object& o, jsi::PropNameID& n) {
    *out = o.hasProperty(rt(hrt), n);
    return true;
  });
}

void* hermes__Object__GetPropertyNames(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    jsi::Array names = o.getPropertyNames(rt(hrt));
    return steal_pointer(std::move(names));
  });
}

void* hermes__Object__GetOwnKeys(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    jsi::Runtime& r = rt(hrt);
    jsi::Value names = hrt->object_keys->call(r, jsi::Value(r, o));
    return steal_pointer(std::move(names).getObject(r).getArray(r));
  });
}

bool hermes__Object__IsArray(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    return o.isArray(rt(hrt));
  });
}

bool hermes__Object__IsFunction(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    return o.isFunction(rt(hrt));
  });
}

bool hermes__Object__IsArrayBuffer(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    return o.isArrayBuffer(rt(hrt));
  });
}

bool hermes__Object__StrictEquals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  return guard(hrt, a, b, [&](jsi::Object& oa, jsi::Object& ob) {
    return jsi::Object::strictEquals(rt(hrt), oa, ob);
  });
}

bool hermes__Object__InstanceOf(
    HermesRt* hrt,
    const void* obj,
    const void* func,
    bool* out) {
  return guard(hrt, obj, func, [&](jsi::Object& o, jsi::Function& f) {
    *out = o.instanceOf(rt(hrt), f);
    return true;
  });
}

// -- deleteProperty --

bool hermes__Object__DeleteProperty__String(
    HermesRt* hrt,
    const void* obj,
    const void* name) {
  return guard(hrt, obj, name, [&](jsi::Object& o, jsi::String& n) {
    o.deleteProperty(rt(hrt), n);
    return true;
  });
}

bool hermes__Object__DeleteProperty__PropNameID(
    HermesRt* hrt,
    const void* obj,
    const void* name) {
  return guard(hrt, obj, name, [&](jsi::Object& o, jsi::PropNameID& n) {
    o.deleteProperty(rt(hrt), n);
    return true;
  });
}

bool hermes__Object__DeleteProperty__Value(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* name) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    jsi::Value key = c_to_jsi_value(rt(hrt), name);
    o.deleteProperty(rt(hrt), key);
    return true;
  });
}

// -- computed property access (Value key) --

struct HermesValue hermes__Object__GetProperty__Value(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* name) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    jsi::Value key = c_to_jsi_value(rt(hrt), name);
    jsi::Value result = o.getProperty(rt(hrt), key);
    return jsi_value_to_c(rt(hrt), std::move(result));
  });
}

bool hermes__Object__SetProperty__Value(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* name,
    const struct HermesValue* val) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    jsi::Value key = c_to_jsi_value(rt(hrt), name);
    jsi::Value v = c_to_jsi_value(rt(hrt), val);
    o.setProperty(rt(hrt), key, std::move(v));
    return true;
  });
}

bool hermes__Object__HasProperty__Value(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* name,
    bool* out) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    jsi::Value key = c_to_jsi_value(rt(hrt), name);
    *out = o.hasProperty(rt(hrt), key);
    return true;
  });
}

// -- prototype operations --

void* hermes__Object__CreateWithPrototype(
    HermesRt* hrt,
    const struct HermesValue* prototype) {
  return guard(hrt, [&] {
    jsi::Value proto = c_to_jsi_value(rt(hrt), prototype);
    jsi::Object obj = jsi::Object::create(rt(hrt), proto);
    return steal_pointer(std::move(obj));
  });
}

bool hermes__Object__SetPrototype(
    HermesRt* hrt,
    const void* obj,
    const struct HermesValue* prototype) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    jsi::Value proto = c_to_jsi_value(rt(hrt), prototype);
    o.setPrototype(rt(hrt), proto);
    return true;
  });
}

struct HermesValue hermes__Object__GetPrototype(
    HermesRt* hrt,
    const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    jsi::Value proto = o.getPrototype(rt(hrt));
    return jsi_value_to_c(rt(hrt), std::move(proto));
  });
}

void hermes__Object__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// WeakObject
// ---------------------------------------------------------------------------

void* hermes__WeakObject__Create(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    jsi::WeakObject wo(rt(hrt), o);
    return steal_pointer(std::move(wo));
  });
}

struct HermesValue hermes__WeakObject__Lock(HermesRt* hrt, const void* wo) {
  return guard(hrt, wo, [&](jsi::WeakObject& w) {
    jsi::Value result = w.lock(rt(hrt));
    return jsi_value_to_c(rt(hrt), std::move(result));
  });
}

void hermes__WeakObject__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// Object extensions (NativeState, HostObject, ExternalMemory)
// ---------------------------------------------------------------------------

bool hermes__Object__SetExternalMemoryPressure(
    HermesRt* hrt,
    const void* obj,
    size_t amount) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    o.setExternalMemoryPressure(rt(hrt), amount);
    return true;
  });
}

bool hermes__Object__HasNativeState(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    return o.hasNativeState<CNativeState>(rt(hrt));
  });
}

void* hermes__Object__GetNativeState(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) -> void* {
    if (!o.hasNativeState<CNativeState>(rt(hrt))) return nullptr;
    auto state = o.getNativeState<CNativeState>(rt(hrt));
    return state ? state->data() : nullptr;
  });
}

bool hermes__Object__SetNativeState(
    HermesRt* hrt,
    const void* obj,
    void* data,
    HermesNativeStateFinalizer finalizer) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    auto state = std::make_shared<CNativeState>(data, finalizer);
    o.setNativeState(rt(hrt), std::move(state));
    return true;
  });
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
  return guard(hrt, [&] {
    jsi::Object obj = jsi::Object::createFromHostObject(rt(hrt), std::move(ho));
    return steal_pointer(std::move(obj));
  });
}

void* hermes__Object__GetHostObject(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) -> void* {
    if (!o.isHostObject<CHostObject>(rt(hrt))) return nullptr;
    auto ho = o.getHostObject<CHostObject>(rt(hrt));
    return ho ? ho->userData() : nullptr;
  });
}

bool hermes__Object__IsHostObject(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    return o.isHostObject(rt(hrt));
  });
}

void* hermes__Object__GetHostObjectIf(
    HermesRt* hrt,
    const void* obj,
    HermesHostObjectGetCallback expected_get_cb) {
  return guard(hrt, obj, [&](jsi::Object& o) -> void* {
    if (!o.isHostObject<CHostObject>(rt(hrt))) return nullptr;
    auto ho = o.getHostObject<CHostObject>(rt(hrt));
    if (!ho || ho->getCallback() != expected_get_cb) return nullptr;
    return ho->userData();
  });
}

void* hermes__Object__GetNativeStateIf(
    HermesRt* hrt,
    const void* obj,
    HermesNativeStateFinalizer expected_finalizer) {
  return guard(hrt, obj, [&](jsi::Object& o) -> void* {
    if (!o.hasNativeState<CNativeState>(rt(hrt))) return nullptr;
    auto state = o.getNativeState<CNativeState>(rt(hrt));
    if (!state || state->finalizer() != expected_finalizer) return nullptr;
    return state->data();
  });
}

} // extern "C"
