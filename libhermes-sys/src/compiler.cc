// Compiling JavaScript to Hermes bytecode in-process, without a runtime.
//
// Wraps hermes::compileJS (API/hermes/CompileJS.h), which lives in the
// engine's `compileJS` library: the same compiler `hermesc` runs.
//
// The lean engine (built without the `compiler` feature, which defines
// RUSTY_HERMES_LEAN) has no compiler: there hermes__CompileJS always fails,
// with a diagnostic that says so. CompileJS.h itself is header-only.

#include "binding.hpp"

#include <hermes/CompileJS.h>

#include <cstdlib>
#include <cstring>
#include <new>
#include <optional>
#include <string>
#include <string_view>

namespace {

#ifndef RUSTY_HERMES_LEAN
// Forwards every diagnostic of a compilation to the embedder's callback.
class ForwardingHandler : public hermes::DiagnosticHandler {
 public:
  ForwardingHandler(HermesCompileDiagnosticCallback cb, void* user_data)
      : cb_(cb), user_data_(user_data) {}

  void handle(const Diagnostic& d) override {
    if (!cb_) return;
    enum HermesDiagnosticKind kind = HermesDiagnosticKind_Note;
    switch (d.kind) {
      case Error:
        kind = HermesDiagnosticKind_Error;
        break;
      case Warning:
        kind = HermesDiagnosticKind_Warning;
        break;
      case Note:
        kind = HermesDiagnosticKind_Note;
        break;
    }
    cb_(kind,
        d.line,
        d.column,
        d.message.data(),
        d.message.size(),
        user_data_);
  }

 private:
  HermesCompileDiagnosticCallback cb_;
  void* user_data_;
};
#endif

} // namespace

extern "C" {

void hermes__CompileOptions__Default(struct HermesCompileOptions* out) {
  hermes::CompileJSOptions defaults;
  out->optimize = defaults.optimize;
  out->inline_max_size = defaults.inlineMaxSize;
  out->emit_async_break_check = defaults.emitAsyncBreakCheck;
  out->enable_es6_block_scoping = defaults.enableES6BlockScoping;
  out->enable_async_generators = defaults.enableAsyncGenerators;
}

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
    size_t* out_len) {
  *out_len = 0;
#ifdef RUSTY_HERMES_LEAN
  (void)source;
  (void)source_len;
  (void)source_url;
  (void)source_url_len;
  (void)source_map;
  (void)source_map_len;
  (void)options;
  if (on_diagnostic) {
    static const char msg[] =
        "this is the lean Hermes engine, which has no compiler: build with "
        "the `compiler` feature to compile JavaScript source";
    on_diagnostic(
        HermesDiagnosticKind_Error, 0, 0, msg, sizeof(msg) - 1, user_data);
  }
#else
  try {
    hermes::CompileJSOptions opts;
    if (options) {
      opts.optimize = options->optimize;
      opts.inlineMaxSize = options->inline_max_size;
      opts.emitAsyncBreakCheck = options->emit_async_break_check;
      opts.enableES6BlockScoping = options->enable_es6_block_scoping;
      opts.enableAsyncGenerators = options->enable_async_generators;
    }
    // The parser reads the NUL that std::string keeps past the end.
    std::string src(source, source_len);
    std::string url(source_url, source_url_len);
    std::optional<std::string_view> map;
    // compileJS reads the last byte of a source map, so an empty one is
    // passed as none.
    if (source_map && source_map_len) {
      map = std::string_view(source_map, source_map_len);
    }
    ForwardingHandler handler(on_diagnostic, user_data);
    std::string bytecode;
    if (!hermes::compileJS(src, url, bytecode, opts, &handler, map)) {
      return nullptr;
    }
    // Never a zero-sized allocation: a bytecode file is never empty, but
    // NULL is reserved for failure.
    auto* out = static_cast<uint8_t*>(malloc(bytecode.size() ? bytecode.size() : 1));
    if (!out) throw std::bad_alloc();
    memcpy(out, bytecode.data(), bytecode.size());
    *out_len = bytecode.size();
    return out;
  } catch (const std::exception& e) {
    if (on_diagnostic) {
      size_t len = strlen(e.what());
      on_diagnostic(HermesDiagnosticKind_Error, 0, 0, e.what(), len, user_data);
    }
  } catch (...) {
    if (on_diagnostic) {
      static const char msg[] = "the compiler failed with an unknown exception";
      on_diagnostic(
          HermesDiagnosticKind_Error, 0, 0, msg, sizeof(msg) - 1, user_data);
    }
  }
#endif
  return nullptr;
}

} // extern "C"
