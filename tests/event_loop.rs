//! Tests for event loop control, among the JSI APIs added in the 2026 Hermes
//! static_h update.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{EventLoopControl, Runtime, RuntimeConfig, Task};

mod common;
use common::{QueueingLoop, enter_runtime_many_times};

// -- event loop control -------------------------------------------------------

fn idle_gc_runtime() -> Runtime {
    Runtime::with_config(RuntimeConfig::builder().idle_time_gc(true).build()).unwrap()
}

#[test]
fn event_loop_schedules_and_runs_idle_gc() {
    let rt = idle_gc_runtime();
    let event_loop = QueueingLoop::default();
    rt.set_event_loop_control(event_loop.clone()).unwrap();

    enter_runtime_many_times(&rt);
    let tasks: Vec<Task> = std::mem::take(&mut *event_loop.tasks.lock().unwrap());
    assert!(
        !tasks.is_empty(),
        "expected an idle GC task to be scheduled"
    );
    for task in tasks {
        task.run(&rt).unwrap();
    }
    // The runtime still works after the GC ran.
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
}

#[test]
fn event_loop_not_used_without_idle_time_gc() {
    let rt = Runtime::new().unwrap();
    let event_loop = QueueingLoop::default();
    rt.set_event_loop_control(event_loop.clone()).unwrap();
    enter_runtime_many_times(&rt);
    assert!(event_loop.tasks.lock().unwrap().is_empty());
}

#[test]
fn event_loop_cleared_stops_scheduling() {
    let rt = idle_gc_runtime();
    let event_loop = QueueingLoop::default();
    rt.set_event_loop_control(event_loop.clone()).unwrap();
    rt.clear_event_loop_control();
    enter_runtime_many_times(&rt);
    assert!(event_loop.tasks.lock().unwrap().is_empty());
}

#[test]
fn task_refuses_to_run_on_another_runtime() {
    let event_loop = QueueingLoop::default();
    let rt1 = idle_gc_runtime();
    rt1.set_event_loop_control(event_loop.clone()).unwrap();
    // Each round of runtime entries schedules another idle GC.
    enter_runtime_many_times(&rt1);
    enter_runtime_many_times(&rt1);
    let mut tasks = std::mem::take(&mut *event_loop.tasks.lock().unwrap());
    assert!(
        tasks.len() >= 2,
        "expected two scheduled tasks, got {}",
        tasks.len()
    );

    let rt2 = Runtime::new().unwrap();
    assert!(tasks.pop().unwrap().run(&rt2).is_err());

    // Also after the scheduling runtime is gone.
    drop(rt1);
    assert!(tasks.pop().unwrap().run(&rt2).is_err());
}

/// An event loop control that can be told apart by its source IDs.
struct NumberedLoop(u64);

impl EventLoopControl for NumberedLoop {
    fn schedule_task(&self, _task: Task) {}

    fn register_task_queue_source(&self) -> u64 {
        self.0
    }
}

#[test]
fn event_loop_control_returns_the_installed_control() {
    let rt = Runtime::new().unwrap();
    assert!(rt.event_loop_control().is_none());

    rt.set_event_loop_control(NumberedLoop(7)).unwrap();
    let first = rt.event_loop_control().expect("control installed");
    assert_eq!(first.register_task_queue_source(), 7);

    // Replacing it changes what is returned; the old borrow stays valid.
    rt.set_event_loop_control(NumberedLoop(8)).unwrap();
    let second = rt.event_loop_control().expect("control installed");
    assert_eq!(second.register_task_queue_source(), 8);
    assert_eq!(first.register_task_queue_source(), 7);

    rt.clear_event_loop_control();
    assert!(rt.event_loop_control().is_none());
    assert_eq!(second.register_task_queue_source(), 8);
}
