// Hermes-specific APIs: bytecode, profilers, segments and unique IDs.

#include "binding_internal.hpp"

#include <sstream>

using namespace hermes_binding;

facebook::hermes::IHermesRootAPI* hermes_binding::root_api() {
  static auto* api = jsi::castInterface<facebook::hermes::IHermesRootAPI>(
      facebook::hermes::makeHermesRootAPI());
  return api;
}

static facebook::hermes::IHermes* getIHermes(HermesRt* hrt) {
  return jsi::castInterface<facebook::hermes::IHermes>(hrt->runtime.get());
}

extern "C" {

// ---------------------------------------------------------------------------
// Bytecode and the sampling profiler
// ---------------------------------------------------------------------------

bool hermes__IsHermesBytecode(const uint8_t* data, size_t len) {
  return root_api()->isHermesBytecode(data, len);
}

uint32_t hermes__GetBytecodeVersion(void) {
  return root_api()->getBytecodeVersion();
}

void hermes__PrefetchHermesBytecode(const uint8_t* data, size_t len) {
  root_api()->prefetchHermesBytecode(data, len);
}

bool hermes__HermesBytecodeSanityCheck(const uint8_t* data, size_t len) {
  return root_api()->hermesBytecodeSanityCheck(data, len);
}

bool hermes__HermesBytecodeSanityCheckMsg(
    const uint8_t* data,
    size_t len,
    char** out_msg) {
  *out_msg = nullptr;
  try {
    std::string msg;
    if (root_api()->hermesBytecodeSanityCheck(data, len, &msg)) return true;
    // NULL if the allocation fails; the caller then has no message.
    *out_msg = dup_bytes(msg.data(), msg.size());
  } catch (...) {
    // Building the message failed; report the failure without one.
  }
  return false;
}

bool hermes__EnableSamplingProfiler(void) {
  return hermes__EnableSamplingProfilerHz(100);
}

bool hermes__EnableSamplingProfilerHz(double mean_hz_freq) {
  // Hermes throws std::logic_error when it was built without the profiler,
  // as on WASI.
  try {
    root_api()->enableSamplingProfiler(mean_hz_freq);
    return true;
  } catch (...) {
    return false;
  }
}

void hermes__DisableSamplingProfiler(void) {
  try {
    root_api()->disableSamplingProfiler();
  } catch (...) {
    // A build without the profiler has nothing to disable.
  }
}

bool hermes__DumpSampledTraceToFile(const char* filename) {
  // Hermes throws std::system_error if the file cannot be opened.
  try {
    root_api()->dumpSampledTraceToFile(std::string(filename));
    return true;
  } catch (...) {
    return false;
  }
}

char* hermes__DumpSampledTraceAlloc(size_t* out_len) {
  // Hermes throws std::logic_error when it was built without the profiler.
  try {
    std::ostringstream os;
    root_api()->dumpSampledTraceToStream(os);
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
    root_api()->setFatalHandler([](const std::string& msg) {
      if (g_fatal_handler) {
        g_fatal_handler(msg.data(), msg.size());
      }
    });
  } else {
    root_api()->setFatalHandler(nullptr);
  }
}

// ---------------------------------------------------------------------------
// Bytecode epilogue
// ---------------------------------------------------------------------------

const uint8_t* hermes__GetBytecodeEpilogue(
    const uint8_t* data,
    size_t len,
    size_t* out_epilogue_len) {
  auto [ptr, size] = root_api()->getBytecodeEpilogue(data, len);
  if (out_epilogue_len) *out_epilogue_len = size;
  return ptr;
}

// ---------------------------------------------------------------------------
// Code coverage profiler
// ---------------------------------------------------------------------------

bool hermes__IsCodeCoverageProfilerEnabled(void) {
  return root_api()->isCodeCoverageProfilerEnabled();
}

void hermes__EnableCodeCoverageProfiler(void) {
  root_api()->enableCodeCoverageProfiler();
}

void hermes__DisableCodeCoverageProfiler(void) {
  root_api()->disableCodeCoverageProfiler();
}

// Writes `s` as `<decimal length>:<bytes>`, so the bytes may contain any
// value, including ':' and NUL.
// C++ linkage for this helper, which can throw: MSVC's /EHsc assumes that
// functions with C linkage never do, and drops the handlers around them.
extern "C++" {
static void write_counted(std::string& out, const std::string& s) {
  out += std::to_string(s.size());
  out += ':';
  out += s;
}
} // extern "C++"

char* hermes__GetExecutedFunctionsAlloc(size_t* out_len) {
  try {
    auto executed = root_api()->getExecutedFunctions();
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
  guard(hrt, [&] {
    getIHermes(hrt)->registerForProfiling();
  });
}

void hermes__Runtime__UnregisterForProfiling(HermesRt* hrt) {
  guard(hrt, [&] {
    getIHermes(hrt)->unregisterForProfiling();
  });
}

char* hermes__Runtime__SampledTraceToDevToolsJSONAlloc(
    HermesRt* hrt,
    size_t* out_len) {
  return guard(hrt, [&] {
    std::ostringstream os;
    getIHermes(hrt)->sampledTraceToStreamInDevToolsFormat(os);
    return alloc_string(os.str(), out_len);
  });
}

// ---------------------------------------------------------------------------
// Load segment
// ---------------------------------------------------------------------------

bool hermes__Runtime__LoadSegment(
    HermesRt* hrt,
    const uint8_t* data,
    size_t len,
    const struct HermesValue* context) {
  return guard(hrt, [&] {
    auto buf = std::make_unique<jsi::StringBuffer>(
        std::string(reinterpret_cast<const char*>(data), len));
    jsi::Value ctx = c_to_jsi_value(rt(hrt), context);
    getIHermes(hrt)->loadSegment(std::move(buf), ctx);
    return true;
  });
}

// ---------------------------------------------------------------------------
// Unique ID
// ---------------------------------------------------------------------------

uint64_t hermes__Object__GetUniqueID(HermesRt* hrt, const void* obj) {
  return guard(hrt, obj, [&](jsi::Object& o) {
    return getIHermes(hrt)->getUniqueID(o);
  });
}

uint64_t hermes__String__GetUniqueID(HermesRt* hrt, const void* str) {
  return guard(hrt, str, [&](jsi::String& s) {
    return getIHermes(hrt)->getUniqueID(s);
  });
}

uint64_t hermes__Symbol__GetUniqueID(HermesRt* hrt, const void* sym) {
  return guard(hrt, sym, [&](jsi::Symbol& s) {
    return getIHermes(hrt)->getUniqueID(s);
  });
}

uint64_t hermes__BigInt__GetUniqueID(HermesRt* hrt, const void* bi) {
  return guard(hrt, bi, [&](jsi::BigInt& b) {
    return getIHermes(hrt)->getUniqueID(b);
  });
}

uint64_t hermes__PropNameID__GetUniqueID(HermesRt* hrt, const void* pni) {
  return guard(hrt, pni, [&](jsi::PropNameID& p) {
    return getIHermes(hrt)->getUniqueID(p);
  });
}

uint64_t hermes__Value__GetUniqueID(
    HermesRt* hrt,
    const struct HermesValue* val) {
  return guard(hrt, [&] {
    jsi::Value v = c_to_jsi_value(rt(hrt), val);
    return getIHermes(hrt)->getUniqueID(v);
  });
}

void* hermes__Runtime__GetObjectForID(HermesRt* hrt, uint64_t id) {
  return guard(hrt, [&]() -> void* {
    // Null unless the ID names a live JS object.
    jsi::Value v = getIHermes(hrt)->getObjectForID(id);
    if (!v.isObject()) return nullptr;
    return steal_pointer(std::move(v).getObject(rt(hrt)));
  });
}

// ---------------------------------------------------------------------------
// IO tracking
// ---------------------------------------------------------------------------

char* hermes__Runtime__GetIOTrackingInfoJSONAlloc(
    HermesRt* hrt,
    size_t* out_len) {
  return guard(hrt, [&] {
    return alloc_string(getIHermes(hrt)->getIOTrackingInfoJSON(), out_len);
  });
}

// ---------------------------------------------------------------------------
// Reset timezone cache
// ---------------------------------------------------------------------------

void hermes__Runtime__ResetTimezoneCache(HermesRt* hrt) {
  guard(hrt, [&] {
    getIHermes(hrt)->resetTimezoneCache();
  });
}

} // extern "C"
