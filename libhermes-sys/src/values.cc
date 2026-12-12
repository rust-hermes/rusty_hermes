// Strings, PropNameIDs, Symbols, BigInts and Values.

#include "binding_internal.hpp"

using namespace hermes_binding;

extern "C" {

// ---------------------------------------------------------------------------
// String
// ---------------------------------------------------------------------------

void* hermes__String__CreateFromUtf8(
    HermesRt* hrt,
    const uint8_t* utf8,
    size_t len) {
  return guard(hrt, [&] {
    jsi::String str = jsi::String::createFromUtf8(rt(hrt), utf8, len);
    return steal_pointer(std::move(str));
  });
}

void* hermes__String__CreateFromAscii(
    HermesRt* hrt,
    const char* ascii,
    size_t len) {
  return guard(hrt, [&] {
    jsi::String str = jsi::String::createFromAscii(rt(hrt), ascii, len);
    return steal_pointer(std::move(str));
  });
}

char* hermes__String__ToUtf8Alloc(
    HermesRt* hrt,
    const void* str,
    size_t* out_len) {
  return guard(hrt, str, [&](jsi::String& s) {
    return alloc_string(s.utf8(rt(hrt)), out_len);
  });
}

void* hermes__String__CreateFromUtf16(
    HermesRt* hrt,
    const uint16_t* utf16,
    size_t len) {
  return guard(hrt, [&] {
    jsi::String str = jsi::String::createFromUtf16(
        rt(hrt), reinterpret_cast<const char16_t*>(utf16), len);
    return steal_pointer(std::move(str));
  });
}

uint16_t* hermes__String__ToUtf16Alloc(
    HermesRt* hrt,
    const void* str,
    size_t* out_len) {
  return guard(hrt, str, [&](jsi::String& s) {
    return alloc_u16string(s.utf16(rt(hrt)), out_len);
  });
}

bool hermes__String__GetData(
    HermesRt* hrt,
    const void* str,
    HermesStringDataCallback cb,
    void* ctx) {
  return guard(hrt, str, [&](jsi::String& s) {
    rt(hrt).getStringData(s, ctx, cb);
    return true;
  });
}

bool hermes__String__StrictEquals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  return guard(hrt, a, b, [&](jsi::String& sa, jsi::String& sb) {
    return jsi::String::strictEquals(rt(hrt), sa, sb);
  });
}

void hermes__String__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// PropNameID
// ---------------------------------------------------------------------------

void* hermes__PropNameID__ForAscii(HermesRt* hrt, const char* str, size_t len) {
  return guard(hrt, [&] {
    jsi::PropNameID pni = jsi::PropNameID::forAscii(rt(hrt), str, len);
    return steal_pointer(std::move(pni));
  });
}

void* hermes__PropNameID__ForUtf8(
    HermesRt* hrt,
    const uint8_t* utf8,
    size_t len) {
  return guard(hrt, [&] {
    jsi::PropNameID pni = jsi::PropNameID::forUtf8(rt(hrt), utf8, len);
    return steal_pointer(std::move(pni));
  });
}

void* hermes__PropNameID__ForString(HermesRt* hrt, const void* str) {
  return guard(hrt, str, [&](jsi::String& s) {
    jsi::PropNameID pni = jsi::PropNameID::forString(rt(hrt), s);
    return steal_pointer(std::move(pni));
  });
}

void* hermes__PropNameID__ForSymbol(HermesRt* hrt, const void* sym) {
  return guard(hrt, sym, [&](jsi::Symbol& s) {
    jsi::PropNameID pni = jsi::PropNameID::forSymbol(rt(hrt), s);
    return steal_pointer(std::move(pni));
  });
}

void* hermes__PropNameID__Clone(HermesRt* hrt, const void* pni) {
  return guard(hrt, pni, [&](jsi::PropNameID& p) {
    jsi::PropNameID copy(rt(hrt), p);
    return steal_pointer(std::move(copy));
  });
}

char* hermes__PropNameID__ToUtf8Alloc(
    HermesRt* hrt,
    const void* pni,
    size_t* out_len) {
  return guard(hrt, pni, [&](jsi::PropNameID& p) {
    return alloc_string(p.utf8(rt(hrt)), out_len);
  });
}

void* hermes__PropNameID__ForUtf16(
    HermesRt* hrt,
    const uint16_t* utf16,
    size_t len) {
  return guard(hrt, [&] {
    jsi::PropNameID pni = jsi::PropNameID::forUtf16(
        rt(hrt), reinterpret_cast<const char16_t*>(utf16), len);
    return steal_pointer(std::move(pni));
  });
}

uint16_t* hermes__PropNameID__ToUtf16Alloc(
    HermesRt* hrt,
    const void* pni,
    size_t* out_len) {
  return guard(hrt, pni, [&](jsi::PropNameID& p) {
    return alloc_u16string(p.utf16(rt(hrt)), out_len);
  });
}

bool hermes__PropNameID__GetData(
    HermesRt* hrt,
    const void* pni,
    HermesStringDataCallback cb,
    void* ctx) {
  return guard(hrt, pni, [&](jsi::PropNameID& p) {
    rt(hrt).getPropNameIdData(p, ctx, cb);
    return true;
  });
}

bool hermes__PropNameID__Equals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  return guard(hrt, a, b, [&](jsi::PropNameID& pa, jsi::PropNameID& pb) {
    return jsi::PropNameID::compare(rt(hrt), pa, pb);
  });
}

void hermes__PropNameID__Release(void* pv) {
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
  return guard(hrt, [&] {
    jsi::Value va = c_to_jsi_value(rt(hrt), a);
    jsi::Value vb = c_to_jsi_value(rt(hrt), b);
    return jsi::Value::strictEquals(rt(hrt), va, vb);
  });
}

void* hermes__Value__ToString(HermesRt* hrt, const struct HermesValue* val) {
  return guard(hrt, [&] {
    jsi::Value v = c_to_jsi_value(rt(hrt), val);
    jsi::String str = v.toString(rt(hrt));
    return steal_pointer(std::move(str));
  });
}

struct HermesValue hermes__Value__Clone(
    HermesRt* hrt,
    const struct HermesValue* val) {
  return guard(hrt, [&] {
    jsi::Value v = c_to_jsi_value(rt(hrt), val);
    return jsi_value_to_c(rt(hrt), std::move(v));
  });
}

// ---------------------------------------------------------------------------
// Symbol
// ---------------------------------------------------------------------------

void* hermes__Symbol__ToString(HermesRt* hrt, const void* sym) {
  return guard(hrt, sym, [&](jsi::Symbol& s) {
    std::string str = s.toString(rt(hrt));
    jsi::String js_str = jsi::String::createFromUtf8(
        rt(hrt), reinterpret_cast<const uint8_t*>(str.data()), str.size());
    return steal_pointer(std::move(js_str));
  });
}

bool hermes__Symbol__StrictEquals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  return guard(hrt, a, b, [&](jsi::Symbol& sa, jsi::Symbol& sb) {
    return jsi::Symbol::strictEquals(rt(hrt), sa, sb);
  });
}

void hermes__Symbol__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// BigInt
// ---------------------------------------------------------------------------

void* hermes__BigInt__FromInt64(HermesRt* hrt, int64_t val) {
  return guard(hrt, [&] {
    jsi::BigInt bi = jsi::BigInt::fromInt64(rt(hrt), val);
    return steal_pointer(std::move(bi));
  });
}

void* hermes__BigInt__FromUint64(HermesRt* hrt, uint64_t val) {
  return guard(hrt, [&] {
    jsi::BigInt bi = jsi::BigInt::fromUint64(rt(hrt), val);
    return steal_pointer(std::move(bi));
  });
}

bool hermes__BigInt__IsInt64(HermesRt* hrt, const void* bi) {
  return guard(hrt, bi, [&](jsi::BigInt& b) {
    return b.isInt64(rt(hrt));
  });
}

bool hermes__BigInt__IsUint64(HermesRt* hrt, const void* bi) {
  return guard(hrt, bi, [&](jsi::BigInt& b) {
    return b.isUint64(rt(hrt));
  });
}

uint64_t hermes__BigInt__Truncate(HermesRt* hrt, const void* bi) {
  return guard(hrt, bi, [&](jsi::BigInt& b) {
    return b.getUint64(rt(hrt));
  });
}

int64_t hermes__BigInt__GetInt64(HermesRt* hrt, const void* bi) {
  return guard(hrt, bi, [&](jsi::BigInt& b) {
    return b.getInt64(rt(hrt));
  });
}

void* hermes__BigInt__ToString(HermesRt* hrt, const void* bi, int radix) {
  return guard(hrt, bi, [&](jsi::BigInt& b) {
    jsi::String str = b.toString(rt(hrt), radix);
    return steal_pointer(std::move(str));
  });
}

bool hermes__BigInt__StrictEquals(
    HermesRt* hrt,
    const void* a,
    const void* b) {
  return guard(hrt, a, b, [&](jsi::BigInt& ba, jsi::BigInt& bb) {
    return jsi::BigInt::strictEquals(rt(hrt), ba, bb);
  });
}

void hermes__BigInt__Release(void* pv) {
  RuntimeAccessor::release(pv);
}

// ---------------------------------------------------------------------------
// String
// ---------------------------------------------------------------------------

bool hermes__String__Length(HermesRt* hrt, const void* str, size_t* out_len) {
  return guard(hrt, str, [&](jsi::String& s) {
    *out_len = s.length(rt(hrt));
    return true;
  });
}

// ---------------------------------------------------------------------------
// Value
// ---------------------------------------------------------------------------

bool hermes__Value__IsInteger(const struct HermesValue* val) {
  return val->kind == HermesValueKind_Number &&
      jsi::Value(val->data.number).isInteger();
}

} // extern "C"
