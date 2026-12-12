//! Helpers shared by several test files. Each test file compiles this
//! module on its own and uses only some of it.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use rusty_hermes::{EventLoopControl, Runtime, Task, Value};

#[derive(Clone, Default)]
pub struct QueueingLoop {
    pub tasks: Arc<Mutex<Vec<Task>>>,
}

impl EventLoopControl for QueueingLoop {
    fn schedule_task(&self, task: Task) {
        self.tasks.lock().unwrap().push(task);
    }
}

/// Enter the runtime enough times for Hermes to schedule an idle GC.
pub fn enter_runtime_many_times(rt: &Runtime) {
    for _ in 0..20_000 {
        drop(rt.global());
    }
}

/// Busy-loop in JavaScript for about `ms` milliseconds.
pub fn spin(rt: &Runtime, ms: u32) -> rusty_hermes::Result<Value<'_>> {
    rt.eval(&format!(
        "var start = Date.now(); while (Date.now() - start < {ms}) {{}} 42"
    ))
}
