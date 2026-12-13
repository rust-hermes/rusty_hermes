// The baseline the benchmarks compare rusty_hermes with: Hermes used
// directly from C++ through JSI, the way a C++ embedder would. Each entry
// point does the same work as its counterpart in src/wrapper.rs, and returns
// the elapsed time of the measured part only.

#include <hermes/hermes.h>
#include <jsi/jsi.h>

#include <chrono>
#include <cstdint>
#include <cstdio>
#include <memory>
#include <string>

using namespace facebook;
using Clock = std::chrono::steady_clock;

namespace {

// Defeats dead-code elimination of benchmark results, portably.
volatile double g_sink;

int64_t elapsed_ns(Clock::time_point start) {
  return std::chrono::duration_cast<std::chrono::nanoseconds>(
             Clock::now() - start)
      .count();
}

jsi::Function host_fn(
    jsi::Runtime& rt,
    const char* name,
    unsigned params,
    jsi::HostFunctionType f) {
  return jsi::Function::createFromHostFunction(
      rt, jsi::PropNameID::forAscii(rt, name), params, std::move(f));
}

jsi::Value eval(jsi::Runtime& rt, const std::string& src) {
  return rt.evaluateJavaScript(std::make_shared<jsi::StringBuffer>(src), "");
}

void report(const std::exception& e) {
  std::fprintf(stderr, "jsi: %s\n", e.what());
}

// A runtime with the same globals the Rust side installs (see
// wrapper::Bench::new).
struct Bench {
  std::unique_ptr<facebook::hermes::HermesRuntime> runtime;

  Bench() : runtime(facebook::hermes::makeHermesRuntime()) {
    jsi::Runtime& rt = *runtime;
    jsi::Object global = rt.global();
    // Like a #[hermes_op] fn add(a: f64, b: f64): checked, typed arguments.
    global.setProperty(
        rt,
        "add",
        host_fn(
            rt,
            "add",
            2,
            [](jsi::Runtime& rt,
               const jsi::Value&,
               const jsi::Value* args,
               size_t count) {
              if (count < 2 || !args[0].isNumber() || !args[1].isNumber()) {
                throw jsi::JSError(rt, "add: expected two numbers");
              }
              return jsi::Value(args[0].getNumber() + args[1].getNumber());
            }));
    // Like Function::from_closure reading untyped arguments.
    global.setProperty(
        rt,
        "addClosure",
        host_fn(
            rt,
            "addClosure",
            2,
            [](jsi::Runtime&,
               const jsi::Value&,
               const jsi::Value* args,
               size_t count) {
              double a = count > 0 && args[0].isNumber() ? args[0].getNumber()
                                                         : 0;
              double b = count > 1 && args[1].isNumber() ? args[1].getNumber()
                                                         : 0;
              return jsi::Value(a + b);
            }));
    global.setProperty(
        rt,
        "noop",
        host_fn(
            rt,
            "noop",
            0,
            [](jsi::Runtime&, const jsi::Value&, const jsi::Value*, size_t) {
              return jsi::Value::undefined();
            }));
    // Like a #[hermes_op] fn strlen(s: String) -> f64.
    global.setProperty(
        rt,
        "strlen",
        host_fn(
            rt,
            "strlen",
            1,
            [](jsi::Runtime& rt,
               const jsi::Value&,
               const jsi::Value* args,
               size_t count) {
              if (count < 1 || !args[0].isString()) {
                throw jsi::JSError(rt, "strlen: expected a string");
              }
              return jsi::Value(
                  static_cast<double>(args[0].getString(rt).utf8(rt).size()));
            }));
    global.setProperty(rt, "jsAdd", eval(rt, "(function (a, b) { return a + b; })"));
  }
};

} // namespace

extern "C" {

void* rhb_jsi_new() {
  try {
    return new Bench();
  } catch (const std::exception& e) {
    report(e);
    return nullptr;
  }
}

void rhb_jsi_free(void* bench) {
  delete static_cast<Bench*>(bench);
}

// Evaluate `src`, a loop function taking its iteration count, run it
// `warmup` times, then time a run of `iters`.
int64_t rhb_jsi_time_js(
    void* bench,
    const char* src,
    size_t len,
    uint64_t warmup,
    uint64_t iters) {
  try {
    jsi::Runtime& rt = *static_cast<Bench*>(bench)->runtime;
    jsi::Function f = eval(rt, std::string(src, len)).asObject(rt).asFunction(rt);
    f.call(rt, static_cast<double>(warmup));
    Clock::time_point start = Clock::now();
    f.call(rt, static_cast<double>(iters));
    return elapsed_ns(start);
  } catch (const std::exception& e) {
    report(e);
    return -1;
  }
}

// Operations driven from the host. `op` numbers match wrapper::NativeOp.
int64_t rhb_jsi_time_native(void* bench, int op, uint64_t iters) {
  try {
    jsi::Runtime& rt = *static_cast<Bench*>(bench)->runtime;
    jsi::Object global = rt.global();
    double acc = 0;
    Clock::time_point start;
    switch (op) {
      case 0: { // call a JS function
        jsi::Function js_add = global.getPropertyAsFunction(rt, "jsAdd");
        start = Clock::now();
        for (uint64_t i = 0; i < iters; ++i) {
          acc = js_add.call(rt, acc, static_cast<double>(i)).getNumber();
        }
        break;
      }
      case 1: { // set a property
        jsi::Object obj(rt);
        start = Clock::now();
        for (uint64_t i = 0; i < iters; ++i) {
          obj.setProperty(rt, "x", static_cast<double>(i));
        }
        break;
      }
      case 2: { // get a property
        jsi::Object obj(rt);
        obj.setProperty(rt, "x", 1.0);
        start = Clock::now();
        for (uint64_t i = 0; i < iters; ++i) {
          acc += obj.getProperty(rt, "x").getNumber();
        }
        break;
      }
      case 3: { // create a string
        start = Clock::now();
        for (uint64_t i = 0; i < iters; ++i) {
          // A virtual call into the runtime: not optimized away.
          jsi::String s = jsi::String::createFromUtf8(rt, "hello world");
          acc += 1;
        }
        break;
      }
      case 4: { // read a string
        jsi::String s = jsi::String::createFromUtf8(rt, "hello world");
        start = Clock::now();
        for (uint64_t i = 0; i < iters; ++i) {
          acc += static_cast<double>(s.utf8(rt).size());
        }
        break;
      }
      case 5: { // evaluate a small script
        start = Clock::now();
        for (uint64_t i = 0; i < iters; ++i) {
          acc += eval(rt, "1 + 2").getNumber();
        }
        break;
      }
      default:
        return -1;
    }
    int64_t ns = elapsed_ns(start);
    g_sink = acc;
    return ns;
  } catch (const std::exception& e) {
    report(e);
    return -1;
  }
}

// Create and destroy `iters` runtimes.
int64_t rhb_jsi_time_runtime_new(uint64_t iters) {
  try {
    Clock::time_point start = Clock::now();
    for (uint64_t i = 0; i < iters; ++i) {
      auto rt = facebook::hermes::makeHermesRuntime();
      g_sink = rt ? 1 : 0;
    }
    return elapsed_ns(start);
  } catch (const std::exception& e) {
    report(e);
    return -1;
  }
}

// Evaluate a script or Hermes bytecode with a global `print`, as the
// `hermes` tool does. Stores the time spent evaluating in `*eval_ns`.
bool rhb_jsi_eval_file(
    const uint8_t* data,
    size_t len,
    const char* url,
    size_t url_len,
    int64_t* eval_ns) {
  try {
    auto runtime = facebook::hermes::makeHermesRuntime();
    jsi::Runtime& rt = *runtime;
    rt.global().setProperty(
        rt,
        "print",
        host_fn(
            rt,
            "print",
            1,
            [](jsi::Runtime& rt,
               const jsi::Value&,
               const jsi::Value* args,
               size_t count) {
              std::string line = count > 0 ? args[0].toString(rt).utf8(rt) : "";
              std::printf("%s\n", line.c_str());
              return jsi::Value::undefined();
            }));
    auto buffer = std::make_shared<jsi::StringBuffer>(
        std::string(reinterpret_cast<const char*>(data), len));
    Clock::time_point start = Clock::now();
    rt.evaluateJavaScript(buffer, std::string(url, url_len));
    *eval_ns = elapsed_ns(start);
    std::fflush(stdout);
    return true;
  } catch (const std::exception& e) {
    report(e);
    return false;
  }
}

} // extern "C"
