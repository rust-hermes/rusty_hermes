// Runtime configuration, lifecycle, runtime data, pending errors,
// evaluation and time limits.

#include "binding_internal.hpp"

#include <hermes/VM/VMExperiments.h>

#include <cerrno>
#include <cstring>
#include <stdexcept>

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

using namespace hermes_binding;

struct HermesPreparedJs {
  std::shared_ptr<const jsi::PreparedJavaScript> prepared;
};

struct HermesInterruptHandle {
  std::shared_ptr<InterruptState> state;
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
// C++ linkage for this helper, which can throw: MSVC's /EHsc assumes that
// functions with C linkage never do, and drops the handlers around them.
extern "C++" {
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
} // extern "C++"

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

// C++ linkage for this helper, which can throw: MSVC's /EHsc assumes that
// functions with C linkage never do, and drops the handlers around them.
extern "C++" {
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
} // extern "C++"

HermesRt* hermes__Runtime__New(void) {
  hermes_binding::clear_create_error();
  try {
    return finish_new_runtime(facebook::hermes::makeHermesRuntime());
  } catch (...) {
    // Classified in common.cc, like every other error of the binding.
    hermes_binding::record_create_exception();
    return nullptr;
  }
}

} // extern "C"

// The binding's own checks on the configuration. They report without
// throwing: on macOS, a std::invalid_argument thrown here was not matched by
// `catch (const std::exception&)`, so the reason was lost.
static const char* invalid_config_reason(const HermesRuntimeConfig* cfg) {
  switch (cfg->gc_should_release_unused) {
    case HermesReleaseUnused_None:
    case HermesReleaseUnused_Old:
    case HermesReleaseUnused_YoungOnFull:
    case HermesReleaseUnused_YoungAlways:
      break;
    default:
      return "invalid gc_should_release_unused";
  }
  switch (cfg->compilation_mode) {
    case HermesCompilationMode_Smart:
    case HermesCompilationMode_ForceEager:
    case HermesCompilationMode_ForceLazy:
      break;
    default:
      return "invalid compilation_mode";
  }
  return nullptr;
}

extern "C" {

HermesRt* hermes__Runtime__NewWithConfig(const HermesRuntimeConfig* cfg) {
  hermes_binding::clear_create_error();
  if (const char* reason = invalid_config_reason(cfg)) {
    hermes_binding::set_create_error(reason);
    if (cfg->gc_tripwire_finalizer) {
      cfg->gc_tripwire_finalizer(cfg->gc_tripwire_user_data);
    }
    return nullptr;
  }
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
    // Classified in common.cc, like every other error of the binding.
    hermes_binding::record_create_exception();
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
    // Classified in common.cc, like every other error of the binding.
    hermes_binding::record_create_exception();
    return nullptr;
  }
}

char* hermes__Runtime__TakeCreateError(size_t* out_len) {
  return hermes_binding::take_create_error(out_len);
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
// C++ linkage for this helper, which can throw: MSVC's /EHsc assumes that
// functions with C linkage never do, and drops the handlers around them.
extern "C++" {
static bool runtime_data_key_is_reserved(uint64_t hi, uint64_t lo) {
  return (hi == 0 && lo == 0) ||
      (hi == UINT64_MAX && lo == 0xFFFF0FFFFFFFFFFFull);
}
} // extern "C++"

// C++ linkage for this helper, which can throw: MSVC's /EHsc assumes that
// functions with C linkage never do, and drops the handlers around them.
extern "C++" {
static jsi::UUID runtime_data_uuid(uint64_t hi, uint64_t lo) {
  return jsi::UUID(
      static_cast<uint32_t>(hi >> 32),
      static_cast<uint16_t>(hi >> 16),
      static_cast<uint16_t>(hi),
      static_cast<uint16_t>(lo >> 48),
      lo & 0xFFFFFFFFFFFFull);
}
} // extern "C++"

// The slot stored under the key, or null. Every entry in the map was put
// there by hermes__Runtime__SetData: nothing else can reach the jsi::Runtime.
// C++ linkage for this helper, which can throw: MSVC's /EHsc assumes that
// functions with C linkage never do, and drops the handlers around them.
extern "C++" {
static CRuntimeData* runtime_data_slot(HermesRt* hrt, uint64_t hi, uint64_t lo) {
  if (hrt->deleting || runtime_data_key_is_reserved(hi, lo)) return nullptr;
  return static_cast<CRuntimeData*>(const_cast<void*>(
      rt(hrt).getRuntimeDataImpl(runtime_data_uuid(hi, lo))));
}
} // extern "C++"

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
  return guard(hrt, [&] {
    CRuntimeData* slot = runtime_data_slot(hrt, hi, lo);
    return slot ? slot->data : nullptr;
  });
}

void* hermes__Runtime__GetDataIf(
    HermesRt* hrt,
    uint64_t hi,
    uint64_t lo,
    HermesRuntimeDataDeleter expected_deleter) {
  return guard(hrt, [&]() -> void* {
    CRuntimeData* slot = runtime_data_slot(hrt, hi, lo);
    if (!slot || slot->deleter != expected_deleter) return nullptr;
    return slot->data;
  });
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
  return guard(hrt, [&] {
    jsi::Object global = hrt->runtime->global();
    return steal_pointer(std::move(global));
  });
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
  return guard(hrt, [&] {
    std::string url(source_url, source_url_len);
    auto buf = std::make_shared<jsi::StringBuffer>(
        std::string(reinterpret_cast<const char*>(data), len));
    jsi::Value result = hrt->runtime->evaluateJavaScript(buf, url);
    return jsi_value_to_c(rt(hrt), std::move(result));
  });
}

int hermes__Runtime__DrainMicrotasks(HermesRt* hrt, int max_hint) {
  return guard_or(hrt, -1, [&] {
    bool drained = hrt->runtime->drainMicrotasks(max_hint);
    return drained ? 1 : 0;
  });
}

bool hermes__Runtime__QueueMicrotask(HermesRt* hrt, const void* func) {
  return guard(hrt, func, [&](jsi::Function& f) {
    hrt->runtime->queueMicrotask(f);
    return true;
  });
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

struct HermesValue hermes__Runtime__CreateValueFromJsonUtf8(
    HermesRt* hrt,
    const uint8_t* json,
    size_t len) {
  return guard(hrt, [&] {
    jsi::Value v = jsi::Value::createFromJsonUtf8(rt(hrt), json, len);
    return jsi_value_to_c(rt(hrt), std::move(v));
  });
}

// ---------------------------------------------------------------------------
// PreparedJavaScript
// ---------------------------------------------------------------------------

HermesPreparedJs* hermes__Runtime__PrepareJavaScript(
    HermesRt* hrt,
    const uint8_t* data,
    size_t len,
    const char* url,
    size_t url_len) {
  return guard(hrt, [&] {
    std::string source_url(url, url_len);
    auto buf = std::make_shared<jsi::StringBuffer>(
        std::string(reinterpret_cast<const char*>(data), len));
    // Hermes stores a bytecode buffer as is and only validates it when the
    // script is evaluated. Check it here, so that a bad buffer is reported by
    // the call that supplied it. The copy above is aligned for bytecode.
    if (root_api()->isHermesBytecode(buf->data(), buf->size())) {
      std::string error;
      if (!root_api()->hermesBytecodeSanityCheck(
              buf->data(), buf->size(), &error)) {
        throw jsi::JSINativeException("Invalid Hermes bytecode: " + error);
      }
    }
    auto prepared = hrt->runtime->prepareJavaScript(buf, std::move(source_url));
    auto result = new HermesPreparedJs();
    result->prepared = std::move(prepared);
    return result;
  });
}

struct HermesValue hermes__Runtime__EvaluatePreparedJavaScript(
    HermesRt* hrt,
    const HermesPreparedJs* prepared) {
  return guard(hrt, [&] {
    jsi::Value result =
        hrt->runtime->evaluatePreparedJavaScript(prepared->prepared);
    return jsi_value_to_c(rt(hrt), std::move(result));
  });
}

void hermes__PreparedJavaScript__Delete(HermesPreparedJs* prepared) {
  delete prepared;
}

// ---------------------------------------------------------------------------
// Runtime info
// ---------------------------------------------------------------------------

char* hermes__Runtime__DescriptionAlloc(HermesRt* hrt, size_t* out_len) {
  return guard(hrt, [&] {
    return alloc_string(hrt->runtime->description(), out_len);
  });
}

bool hermes__Runtime__IsInspectable(HermesRt* hrt) {
  return guard(hrt, [&] {
    return hrt->runtime->isInspectable();
  });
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
  return guard(hrt, [&] {
    std::string source_url(url, url_len);
    auto code_buf = std::make_shared<jsi::StringBuffer>(
        std::string(reinterpret_cast<const char*>(data), len));
    auto map_buf = std::make_shared<jsi::StringBuffer>(
        std::string(reinterpret_cast<const char*>(source_map), source_map_len));
    jsi::Value result = hrt->runtime->evaluateJavaScriptWithSourceMap(
        code_buf, map_buf, source_url);
    return jsi_value_to_c(rt(hrt), std::move(result));
  });
}

// ---------------------------------------------------------------------------
// Time limits and interrupts
// ---------------------------------------------------------------------------

void hermes__Runtime__WatchTimeLimit(HermesRt* hrt, uint32_t timeout_ms) {
#ifdef __wasi__
  wasi_time_limit_set(hrt, timeout_ms);
#else
  guard(hrt, [&] {
    hrt->runtime->watchTimeLimit(timeout_ms);
  });
#endif
}

void hermes__Runtime__UnwatchTimeLimit(HermesRt* hrt) {
#ifdef __wasi__
  wasi_time_limit_clear(hrt);
#else
  guard(hrt, [&] {
    hrt->runtime->unwatchTimeLimit();
  });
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

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

void* hermes__Runtime__CreateError(
    HermesRt* hrt,
    enum HermesErrorKind kind,
    const void* message) {
  return guard(hrt, message, [&](jsi::String& msg) {
    jsi::Runtime& r = rt(hrt);
    jsi::Value err;
    switch (kind) {
      case HermesErrorKind_Error:
        err = r.createError(msg);
        break;
      case HermesErrorKind_EvalError:
        err = r.createEvalError(msg);
        break;
      case HermesErrorKind_RangeError:
        err = r.createRangeError(msg);
        break;
      case HermesErrorKind_ReferenceError:
        err = r.createReferenceError(msg);
        break;
      case HermesErrorKind_SyntaxError:
        err = r.createSyntaxError(msg);
        break;
      case HermesErrorKind_TypeError:
        err = r.createTypeError(msg);
        break;
      case HermesErrorKind_URIError:
        err = r.createURIError(msg);
        break;
      default:
        throw std::invalid_argument("unknown HermesErrorKind");
    }
    return steal_pointer(std::move(err).getObject(r));
  });
}

} // extern "C"
