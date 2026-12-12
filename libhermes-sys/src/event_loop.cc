// Event loop control and scheduled tasks.

#include "binding_internal.hpp"

using namespace hermes_binding;

struct HermesTask {
  std::function<void()> fn;
  HermesRt* owner;
  std::weak_ptr<bool> owner_alive;
};

// True on a thread while it is inside a schedule callback, so tasks cannot
// be run re-entrantly from it.
static thread_local bool t_in_schedule_callback = false;

void CEventLoopControl::scheduleTask(const std::function<void()>& task) {
  auto* t = new HermesTask{task, hrt_, hrt_->alive};
  t_in_schedule_callback = true;
  schedule_cb_(t, user_data_);
  t_in_schedule_callback = false;
}

extern "C" {

// ---------------------------------------------------------------------------
// Event loop control
// ---------------------------------------------------------------------------

bool hermes__Runtime__SetEventLoopControl(
    HermesRt* hrt,
    HermesScheduleTaskCallback schedule_cb,
    HermesRegisterTaskQueueSourceCallback register_cb,
    HermesUnregisterTaskQueueSourceCallback unregister_cb,
    void* user_data,
    HermesEventLoopControlFinalizer finalizer) {
  return guard(hrt, [&]() -> bool {
    auto control = std::make_unique<CEventLoopControl>(
        hrt, schedule_cb, register_cb, unregister_cb, user_data, finalizer);
    auto* setter = jsi::castInterface<facebook::hermes::ISetEventLoopControl>(
        hrt->runtime.get());
    if (!setter || !schedule_cb) {
      set_native_error(
          hrt,
          !setter ? "runtime does not support event loop control"
                  : "schedule callback must not be null");
      // `control` is destroyed here and runs the finalizer.
      return false;
    }
    setter->setEventLoopControl(control.get());
    if (hrt->event_loop) {
      hrt->retired_event_loops.push_back(std::move(hrt->event_loop));
    }
    hrt->event_loop = std::move(control);
    return true;
  });
}

void hermes__Runtime__ClearEventLoopControl(HermesRt* hrt) {
  if (!hrt->event_loop) return;
  auto* setter = jsi::castInterface<facebook::hermes::ISetEventLoopControl>(
      hrt->runtime.get());
  if (setter) setter->setEventLoopControl(nullptr);
  hrt->retired_event_loops.push_back(std::move(hrt->event_loop));
}

void* hermes__Runtime__GetEventLoopControl(
    HermesRt* hrt,
    HermesEventLoopControlFinalizer* out_finalizer) {
  *out_finalizer = nullptr;
  auto* setter = jsi::castInterface<facebook::hermes::ISetEventLoopControl>(
      hrt->runtime.get());
  // Only a control installed through this binding has user data to return.
  if (!setter || !hrt->event_loop ||
      setter->getEventLoopControl() != hrt->event_loop.get()) {
    return nullptr;
  }
  *out_finalizer = hrt->event_loop->finalizer();
  return hrt->event_loop->userData();
}

bool hermes__Task__Run(HermesRt* hrt, HermesTask* task) {
  const char* reject = nullptr;
  if (task->owner_alive.expired() || task->owner != hrt) {
    reject = "task belongs to a different or destroyed runtime";
  } else if (t_in_schedule_callback) {
    reject = "tasks cannot run inside the schedule callback";
  }
  if (reject) {
    set_native_error(hrt, reject);
    return false;
  }
  return guard(hrt, [&] {
    task->fn();
    return true;
  });
}

void hermes__Task__Delete(HermesTask* task) {
  delete task;
}

} // extern "C"
