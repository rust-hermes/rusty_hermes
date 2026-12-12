// Arrays, ArrayBuffers, TypedArrays and MutableBuffers.

#include "binding_internal.hpp"

#include <limits>
#include <stdexcept>

using namespace hermes_binding;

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

struct HermesMutableBuffer {
  std::shared_ptr<jsi::MutableBuffer> buffer;
};

extern "C" {

// ---------------------------------------------------------------------------
// Array
// ---------------------------------------------------------------------------

void* hermes__Array__New(HermesRt* hrt, size_t length) {
  return guard(hrt, [&] {
    jsi::Array arr(rt(hrt), length);
    return steal_pointer(std::move(arr));
  });
}

bool hermes__Array__Size(HermesRt* hrt, const void* arr, size_t* out) {
  return guard(hrt, arr, [&](jsi::Array& a) {
    *out = a.size(rt(hrt));
    return true;
  });
}

struct HermesValue hermes__Array__GetValueAtIndex(
    HermesRt* hrt,
    const void* arr,
    size_t index) {
  return guard(hrt, arr, [&](jsi::Array& a) {
    jsi::Value result = a.getValueAtIndex(rt(hrt), index);
    return jsi_value_to_c(rt(hrt), std::move(result));
  });
}

bool hermes__Array__SetValueAtIndex(
    HermesRt* hrt,
    const void* arr,
    size_t index,
    const struct HermesValue* val) {
  return guard(hrt, arr, [&](jsi::Array& a) {
    jsi::Value v = c_to_jsi_value(rt(hrt), val);
    a.setValueAtIndex(rt(hrt), index, std::move(v));
    return true;
  });
}

void hermes__Array__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// ArrayBuffer
// ---------------------------------------------------------------------------

void* hermes__ArrayBuffer__New(HermesRt* hrt, size_t size) {
  return guard(hrt, [&] {
    // Hermes stores the length as uint32_t and would silently truncate it.
    // Check before allocating.
    if (static_cast<uint64_t>(size) > std::numeric_limits<uint32_t>::max()) {
      throw std::length_error("ArrayBuffer is larger than 4 GiB");
    }
    auto buffer = std::make_shared<OwnedMutableBuffer>(size);
    jsi::ArrayBuffer ab(*hrt->runtime, std::move(buffer));
    return steal_pointer(std::move(ab));
  });
}

void* hermes__ArrayBuffer__NewExternal(
    HermesRt* hrt,
    uint8_t* data,
    size_t len,
    HermesExternalBufferFinalizer finalizer,
    void* user_data) {
  return guard(hrt, [&] {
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
  });
}

// A detached ArrayBuffer reads as empty (as `byteLength` does in JS); Hermes
// throws for size() and data() on one.
size_t hermes__ArrayBuffer__Size(HermesRt* hrt, const void* buf) {
  return guard(hrt, buf, [&](jsi::ArrayBuffer& ab) -> size_t {
    if (ab.detached(rt(hrt))) return 0;
    return ab.size(rt(hrt));
  });
}

uint8_t* hermes__ArrayBuffer__Data(HermesRt* hrt, const void* buf) {
  return guard(hrt, buf, [&](jsi::ArrayBuffer& ab) -> uint8_t* {
    if (ab.detached(rt(hrt))) return nullptr;
    return ab.data(rt(hrt));
  });
}

// ---------------------------------------------------------------------------
// Array
// ---------------------------------------------------------------------------

bool hermes__Array__Push(
    HermesRt* hrt,
    const void* arr,
    const struct HermesValue* vals,
    size_t count,
    size_t* out_len) {
  return guard(hrt, arr, [&](jsi::Array& a) {
    JsiArgs elements(rt(hrt), vals, count);
    // Pass a const pointer so the (pointer, count) overload is chosen over the
    // variadic one.
    const jsi::Value* first = elements.data();
    *out_len = a.push(rt(hrt), first, elements.size());
    return true;
  });
}

// ---------------------------------------------------------------------------
// ArrayBuffer
// ---------------------------------------------------------------------------

bool hermes__ArrayBuffer__IsDetached(
    HermesRt* hrt,
    const void* buf,
    bool* out_detached) {
  return guard(hrt, buf, [&](jsi::ArrayBuffer& ab) {
    *out_detached = ab.detached(rt(hrt));
    return true;
  });
}

// Both go through the engine's `ArrayBuffer.prototype.transfer`, which is
// ArrayBufferCopyAndDetach: it makes a new buffer with a copy of the bytes
// and detaches the source, which frees its data block (or releases the
// external memory). Nothing in it is observable from JavaScript: the new
// buffer gets the intrinsic prototype, and a number length is not coerced.

bool hermes__ArrayBuffer__Detach(HermesRt* hrt, const void* buf) {
  return guard(hrt, buf, [&](jsi::ArrayBuffer& ab) {
    // DetachArrayBuffer of a detached buffer does nothing.
    if (ab.detached(rt(hrt))) return true;
    // A new length of 0 copies nothing; the empty buffer is dropped.
    hrt->array_buffer_transfer->callWithThis(rt(hrt), ab, jsi::Value(0));
    return true;
  });
}

void* hermes__ArrayBuffer__Transfer(HermesRt* hrt, const void* buf) {
  return guard(hrt, buf, [&](jsi::ArrayBuffer& ab) {
    // Throws a TypeError if `ab` is detached.
    jsi::Value moved = hrt->array_buffer_transfer->callWithThis(rt(hrt), ab);
    return steal_pointer(moved.getObject(rt(hrt)).getArrayBuffer(rt(hrt)));
  });
}

HermesMutableBuffer* hermes__ArrayBuffer__TryGetMutableBuffer(
    HermesRt* hrt,
    const void* buf) {
  return guard(hrt, buf, [&](jsi::ArrayBuffer& ab) -> HermesMutableBuffer* {
    auto mb = ab.tryGetMutableBuffer(rt(hrt));
    if (!mb) return nullptr;
    return new HermesMutableBuffer{std::move(mb)};
  });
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
  return guard(hrt, obj, [&](jsi::Object& o) {
    return o.isTypedArray(rt(hrt));
  });
}

bool hermes__Object__IsUint8Array(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    return o.isUint8Array(rt(hrt));
  });
}

void* hermes__TypedArray__Buffer(HermesRt* hrt, const void* ta) {
  return guard(hrt, ta, [&](jsi::TypedArray& t) {
    return steal_pointer(t.buffer(rt(hrt)));
  });
}

bool hermes__TypedArray__ByteOffset(HermesRt* hrt, const void* ta, size_t* out) {
  return guard(hrt, ta, [&](jsi::TypedArray& t) {
    *out = t.byteOffset(rt(hrt));
    return true;
  });
}

bool hermes__TypedArray__ByteLength(HermesRt* hrt, const void* ta, size_t* out) {
  return guard(hrt, ta, [&](jsi::TypedArray& t) {
    *out = t.byteLength(rt(hrt));
    return true;
  });
}

bool hermes__TypedArray__Length(HermesRt* hrt, const void* ta, size_t* out) {
  return guard(hrt, ta, [&](jsi::TypedArray& t) {
    *out = t.length(rt(hrt));
    return true;
  });
}

void* hermes__Uint8Array__New(HermesRt* hrt, size_t length) {
  return guard(hrt, [&] {
    jsi::Uint8Array arr(rt(hrt), length);
    return steal_pointer(std::move(arr));
  });
}

void* hermes__Uint8Array__NewWithBuffer(
    HermesRt* hrt,
    const void* buf,
    size_t offset,
    size_t length) {
  return guard(hrt, buf, [&](jsi::ArrayBuffer& ab) {
    // Hermes does not validate these, and an out-of-range view would read and
    // write outside the buffer.
    if (ab.detached(rt(hrt))) {
      throw std::invalid_argument(
          "cannot create a Uint8Array on a detached ArrayBuffer");
    }
    size_t size = ab.size(rt(hrt));
    if (offset > size || length > size - offset) {
      throw std::out_of_range("Uint8Array view is outside the ArrayBuffer");
    }
    jsi::Uint8Array arr(rt(hrt), ab, offset, length);
    return steal_pointer(std::move(arr));
  });
}

} // extern "C"
