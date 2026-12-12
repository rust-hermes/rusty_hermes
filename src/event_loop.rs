use libhermes_sys::*;

use crate::Runtime;
use crate::error::Result;

/// Lets the runtime schedule work on the embedder's event loop (mirrors JSI's
/// `IEventLoopControl`).
///
/// Hermes currently uses this to schedule idle-time garbage collection, which
/// is enabled with
/// [`RuntimeConfigBuilder::idle_time_gc`](crate::RuntimeConfigBuilder::idle_time_gc).
///
/// The runtime may call these methods from any thread, so implementations
/// must be thread-safe and must not touch the runtime. In particular,
/// [`schedule_task`](Self::schedule_task) should only queue the task; run it
/// later from the runtime's thread with [`Task::run`].
///
/// A panic in any of these methods, or in the control's `Drop`, is caught
/// and ignored, since there is no caller to report it to:
/// [`register_task_queue_source`](Self::register_task_queue_source) then
/// returns `0`, and a task passed to a panicking
/// [`schedule_task`](Self::schedule_task) is discarded unless the method
/// stored it before panicking.
pub trait EventLoopControl: Send + Sync + 'static {
    /// Queue `task` to run later on the runtime's thread.
    fn schedule_task(&self, task: Task);

    /// Register a new source of tasks and return an ID for it.
    fn register_task_queue_source(&self) -> u64 {
        0
    }

    /// Unregister a source previously returned by
    /// [`register_task_queue_source`](Self::register_task_queue_source).
    fn unregister_task_queue_source(&self, _source_id: u64) {}
}

/// A unit of work scheduled by the runtime through an [`EventLoopControl`].
///
/// Dropping a task without running it discards it.
pub struct Task {
    raw: *mut HermesTask,
}

// The task can be handed to any thread; it only runs via `run`, which needs
// the (non-`Send`) runtime that scheduled it.
unsafe impl Send for Task {}

impl Task {
    /// Run the task on the runtime that scheduled it.
    ///
    /// Fails if `rt` is not the runtime that scheduled the task, or if called
    /// from inside [`EventLoopControl::schedule_task`].
    pub fn run(self, rt: &Runtime) -> Result<()> {
        crate::error::check_ok(
            rt.raw,
            unsafe { hermes__Task__Run(rt.raw, self.raw) },
            "run",
        )?;
        Ok(())
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        unsafe { hermes__Task__Delete(self.raw) }
    }
}

impl std::fmt::Debug for Task {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Task({:?})", self.raw)
    }
}

type BoxedControl = Box<dyn EventLoopControl>;

// The engine may call these from any thread, and a panic must not unwind
// into it: that would abort the process. There is no runtime to report a
// panic to, so it is dropped; a task being scheduled is discarded with it.

/// Run `f`, swallowing a panic, including one raised while dropping the
/// panic's payload.
fn no_unwind<R>(f: impl FnOnce() -> R) -> Option<R> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => Some(r),
        Err(payload) => {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(payload)));
            None
        }
    }
}

unsafe extern "C" fn schedule_trampoline(task: *mut HermesTask, user_data: *mut std::ffi::c_void) {
    let control = unsafe { &*(user_data as *const BoxedControl) };
    let task = Task { raw: task };
    no_unwind(|| control.schedule_task(task));
}

unsafe extern "C" fn register_trampoline(user_data: *mut std::ffi::c_void) -> u64 {
    let control = unsafe { &*(user_data as *const BoxedControl) };
    no_unwind(|| control.register_task_queue_source()).unwrap_or(0)
}

unsafe extern "C" fn unregister_trampoline(source_id: u64, user_data: *mut std::ffi::c_void) {
    let control = unsafe { &*(user_data as *const BoxedControl) };
    no_unwind(|| control.unregister_task_queue_source(source_id));
}

unsafe extern "C" fn finalize_trampoline(user_data: *mut std::ffi::c_void) {
    let control = unsafe { Box::from_raw(user_data as *mut BoxedControl) };
    no_unwind(|| drop(control));
}

impl Runtime {
    /// Install an event loop control, replacing any previous one.
    ///
    /// A replaced control is kept alive until the runtime is dropped, since
    /// the runtime may still be calling into it from another thread.
    pub fn set_event_loop_control(&self, control: impl EventLoopControl) -> Result<()> {
        let boxed: Box<BoxedControl> = Box::new(Box::new(control));
        let ok = unsafe {
            hermes__Runtime__SetEventLoopControl(
                self.raw,
                schedule_trampoline,
                Some(register_trampoline),
                Some(unregister_trampoline),
                Box::into_raw(boxed) as *mut std::ffi::c_void,
                Some(finalize_trampoline),
            )
        };
        crate::error::check_ok(self.raw, ok, "set_event_loop_control")?;
        Ok(())
    }

    /// The event loop control currently installed with
    /// [`set_event_loop_control`](Self::set_event_loop_control), if any.
    pub fn event_loop_control(&self) -> Option<&dyn EventLoopControl> {
        let mut finalizer = None;
        let user_data = unsafe { hermes__Runtime__GetEventLoopControl(self.raw, &mut finalizer) };
        // Only a control installed by `set_event_loop_control` is known to be
        // a `BoxedControl`; one installed through the raw FFI is not ours.
        let ours = finalizer.is_some_and(|f| {
            std::ptr::fn_addr_eq(f, finalize_trampoline as HermesEventLoopControlFinalizer)
        });
        if user_data.is_null() || !ours {
            return None;
        }
        // The control is kept alive until the runtime is dropped, even after
        // it is replaced or cleared, so it outlives the borrow of `self`.
        Some(unsafe { &**(user_data as *const BoxedControl) })
    }

    /// Remove the event loop control, if any. Like a replaced control, it is
    /// kept alive until the runtime is dropped.
    pub fn clear_event_loop_control(&self) {
        unsafe { hermes__Runtime__ClearEventLoopControl(self.raw) }
    }
}
