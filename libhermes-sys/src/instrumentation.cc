// GC instrumentation: statistics, heap snapshots, sampling and tracking.

#include "binding_internal.hpp"

#include <jsi/instrumentation.h>

#include <chrono>
#include <ostream>
#include <stdexcept>
#include <streambuf>

using namespace hermes_binding;

extern "C" {

// ---------------------------------------------------------------------------
// GC instrumentation
// ---------------------------------------------------------------------------

bool hermes__Runtime__CollectGarbage(
    HermesRt* hrt,
    const char* cause,
    size_t cause_len) {
  return guard(hrt, [&] {
    hrt->runtime->instrumentation().collectGarbage(
        std::string(cause, cause_len));
    return true;
  });
}

bool hermes__Runtime__GetHeapInfo(
    HermesRt* hrt,
    bool include_expensive,
    HermesHeapInfoCallback cb,
    void* user_data) {
  return guard(hrt, [&] {
    auto info = hrt->runtime->instrumentation().getHeapInfo(include_expensive);
    for (const auto& kv : info) {
      cb(kv.first.data(), kv.first.size(), kv.second, user_data);
    }
    return true;
  });
}

// The engine sizes a snapshot with a first pass that writes to the
// process-wide llvh::nulls() stream, which is not thread-safe, so snapshots
// of different runtimes must not be taken at the same time. Recursive, so
// that a write callback may itself take a snapshot of another runtime.
static std::recursive_mutex g_snapshot_mutex;

bool hermes__Runtime__CreateSnapshotToFile(
    HermesRt* hrt,
    const char* path,
    size_t path_len,
    bool capture_numeric_value) {
  return guard(hrt, [&] {
    std::lock_guard<std::recursive_mutex> lock(g_snapshot_mutex);
    hrt->runtime->instrumentation().createSnapshotToFile(
        std::string(path, path_len), {capture_numeric_value});
    return true;
  });
}

char* hermes__Runtime__GetRecordedGCStatsAlloc(HermesRt* hrt, size_t* out_len) {
  return guard(hrt, [&] {
    return alloc_string(
        hrt->runtime->instrumentation().getRecordedGCStats(), out_len);
  });
}

// A std::streambuf that forwards everything written to it to a
// HermesWriteCallback. It does not buffer: the engine writes through an
// llvh::raw_os_ostream, which already does. Once the callback reports a
// failure the rest of the output is dropped.
class CallbackStreambuf final : public std::streambuf {
 public:
  CallbackStreambuf(HermesWriteCallback cb, void* user_data)
      : cb_(cb), user_data_(user_data) {}

  bool failed() const {
    return failed_;
  }

 protected:
  std::streamsize xsputn(const char* s, std::streamsize n) override {
    if (failed_) return 0;
    if (n > 0 && !cb_(s, static_cast<size_t>(n), user_data_)) {
      failed_ = true;
      return 0;
    }
    return n;
  }

  int_type overflow(int_type ch) override {
    if (traits_type::eq_int_type(ch, traits_type::eof())) {
      return traits_type::not_eof(ch);
    }
    char c = traits_type::to_char_type(ch);
    return xsputn(&c, 1) == 1 ? ch : traits_type::eof();
  }

 private:
  HermesWriteCallback cb_;
  void* user_data_;
  bool failed_ = false;
};

// Run `write` against a std::ostream backed by `cb`. Returns false with a
// pending error if the callback reported a failure.
// C++ linkage for this helper, which can throw: MSVC's /EHsc assumes that
// functions with C linkage never do, and drops the handlers around them.
extern "C++" {
static bool write_to_callback(
    HermesRt* hrt,
    HermesWriteCallback cb,
    void* user_data,
    const std::function<void(std::ostream&)>& write) {
  CallbackStreambuf buf(cb, user_data);
  std::ostream os(&buf);
  write(os);
  os.flush();
  if (buf.failed()) {
    set_native_error(hrt, "write callback failed");
    return false;
  }
  return true;
}
} // extern "C++"

bool hermes__Runtime__CreateSnapshotToStream(
    HermesRt* hrt,
    bool capture_numeric_value,
    HermesWriteCallback cb,
    void* user_data) {
  return guard(hrt, [&] {
    std::lock_guard<std::recursive_mutex> lock(g_snapshot_mutex);
    return write_to_callback(hrt, cb, user_data, [&](std::ostream& os) {
      hrt->runtime->instrumentation().createSnapshotToStream(
          os, {capture_numeric_value});
    });
  });
}

bool hermes__Runtime__StartHeapSampling(
    HermesRt* hrt,
    size_t sampling_interval) {
  return guard(hrt, [&] {
    if (hrt->heap_sampling) {
      throw std::logic_error("heap sampling is already active");
    }
    if (hrt->heap_tracker) {
      throw std::logic_error(
          "cannot sample the heap while heap object stack traces are tracked");
    }
    hrt->runtime->instrumentation().startHeapSampling(sampling_interval);
    hrt->heap_sampling = true;
    return true;
  });
}

bool hermes__Runtime__StopHeapSampling(
    HermesRt* hrt,
    HermesWriteCallback cb,
    void* user_data) {
  return guard(hrt, [&] {
    if (!hrt->heap_sampling) {
      throw std::logic_error("heap sampling is not active");
    }
    hrt->heap_sampling = false;
    return write_to_callback(hrt, cb, user_data, [&](std::ostream& os) {
      hrt->runtime->instrumentation().stopHeapSampling(os);
    });
  });
}

// The C callback behind an active heap object tracking session. Shared by the
// HermesRt and the std::function handed to the engine; the finalizer runs
// when the last of them lets go.
struct HeapFragmentTracker {
  HermesHeapFragmentCallback cb;
  void* user_data;
  HermesHeapFragmentFinalizer finalizer;
  bool failed = false;

  HeapFragmentTracker(
      HermesHeapFragmentCallback cb,
      void* user_data,
      HermesHeapFragmentFinalizer finalizer)
      : cb(cb), user_data(user_data), finalizer(finalizer) {}
  HeapFragmentTracker(const HeapFragmentTracker&) = delete;
  HeapFragmentTracker& operator=(const HeapFragmentTracker&) = delete;

  ~HeapFragmentTracker() {
    if (finalizer) finalizer(user_data);
  }
};

bool hermes__Runtime__StartTrackingHeapObjectStackTraces(
    HermesRt* hrt,
    HermesHeapFragmentCallback cb,
    void* user_data,
    HermesHeapFragmentFinalizer finalizer) {
  // Owns `user_data` from here on: every failure path below finalizes it.
  std::shared_ptr<HeapFragmentTracker> tracker;
  try {
    tracker = std::make_shared<HeapFragmentTracker>(cb, user_data, finalizer);
  } catch (...) {
    if (finalizer) finalizer(user_data);
    set_native_error(hrt, "out of memory");
    return false;
  }
  return guard(hrt, [&]() -> bool {
    if (hrt->heap_tracker) {
      throw std::logic_error("heap object stack traces are already tracked");
    }
    if (hrt->heap_sampling) {
      throw std::logic_error(
          "cannot track heap object stack traces while the heap is sampled");
    }
    using Update = jsi::Instrumentation::HeapStatsUpdate;
    std::function<void(uint64_t, std::chrono::microseconds, std::vector<Update>)>
        fn;
    if (cb) {
      fn = [tracker](
               uint64_t last_seen_object_id,
               std::chrono::microseconds timestamp,
               std::vector<Update> stats) {
        if (tracker->failed) return;
        std::vector<HermesHeapStatsUpdate> out;
        out.reserve(stats.size());
        for (const auto& s : stats) {
          out.push_back({std::get<0>(s), std::get<1>(s), std::get<2>(s)});
        }
        if (!tracker->cb(
                last_seen_object_id,
                static_cast<uint64_t>(timestamp.count()),
                out.data(),
                out.size(),
                tracker->user_data)) {
          tracker->failed = true;
        }
      };
    }
    hrt->runtime->instrumentation().startTrackingHeapObjectStackTraces(
        std::move(fn));
    hrt->heap_tracker = std::move(tracker);
    return true;
  });
}

bool hermes__Runtime__StopTrackingHeapObjectStackTraces(HermesRt* hrt) {
  return guard(hrt, [&] {
    if (!hrt->heap_tracker) {
      throw std::logic_error("heap object stack traces are not tracked");
    }
    // Let go of the tracker whether or not the engine throws; the engine drops
    // its copy of the callback when it stops.
    std::shared_ptr<HeapFragmentTracker> tracker = std::move(hrt->heap_tracker);
    hrt->heap_tracker = nullptr;
    hrt->runtime->instrumentation().stopTrackingHeapObjectStackTraces();
    if (tracker->failed) {
      throw std::runtime_error("heap object tracking callback failed");
    }
    return true;
  });
}

char* hermes__Runtime__FlushAndDisableBridgeTrafficTraceAlloc(
    HermesRt* hrt,
    size_t* out_len) {
  return guard(hrt, [&] {
    return alloc_string(
        hrt->runtime->instrumentation().flushAndDisableBridgeTrafficTrace(),
        out_len);
  });
}

bool hermes__Runtime__WriteBasicBlockProfileTraceToFile(
    HermesRt* hrt,
    const char* path,
    size_t path_len) {
  return guard(hrt, [&] {
    hrt->runtime->instrumentation().writeBasicBlockProfileTraceToFile(
        std::string(path, path_len));
    return true;
  });
}

bool hermes__Runtime__DumpOpcodeStats(
    HermesRt* hrt,
    HermesWriteCallback cb,
    void* user_data) {
  return guard(hrt, [&] {
    return write_to_callback(hrt, cb, user_data, [&](std::ostream& os) {
      hrt->runtime->instrumentation().dumpOpcodeStats(os);
    });
  });
}

bool hermes__Runtime__DumpProfilerSymbolsToFile(
    HermesRt* hrt,
    const char* path,
    size_t path_len) {
  return guard(hrt, [&] {
    hrt->runtime->instrumentation().dumpProfilerSymbolsToFile(
        std::string(path, path_len));
    return true;
  });
}

} // extern "C"
