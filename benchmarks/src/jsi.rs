//! The baseline engine: Hermes through JSI from C++ (`cpp/jsi_bench.cpp`).

use std::ffi::{c_char, c_void};
use std::time::Duration;

use crate::{Case, JS_WARMUP_ITERS, Kind, js_loop_source};

unsafe extern "C" {
    fn rhb_jsi_new() -> *mut c_void;
    fn rhb_jsi_free(bench: *mut c_void);
    fn rhb_jsi_time_js(
        bench: *mut c_void,
        src: *const c_char,
        len: usize,
        warmup: u64,
        iters: u64,
    ) -> i64;
    fn rhb_jsi_time_native(bench: *mut c_void, op: i32, iters: u64) -> i64;
    fn rhb_jsi_time_runtime_new(iters: u64) -> i64;
    fn rhb_jsi_eval_file(
        data: *const u8,
        len: usize,
        url: *const c_char,
        url_len: usize,
        eval_ns: *mut i64,
    ) -> bool;
}

fn duration(ns: i64) -> Option<Duration> {
    u64::try_from(ns).ok().map(Duration::from_nanos)
}

/// Run `case` with `iters` operations in a fresh runtime.
pub fn run(case: &Case, iters: u64) -> Option<Duration> {
    if let Kind::RuntimeNew = case.kind {
        return duration(unsafe { rhb_jsi_time_runtime_new(iters) });
    }
    let bench = unsafe { rhb_jsi_new() };
    if bench.is_null() {
        return None;
    }
    let ns = match case.kind {
        Kind::JsLoop { body } => {
            let src = js_loop_source(body);
            unsafe {
                rhb_jsi_time_js(
                    bench,
                    src.as_ptr().cast(),
                    src.len(),
                    JS_WARMUP_ITERS,
                    iters,
                )
            }
        }
        Kind::Native(op) => unsafe { rhb_jsi_time_native(bench, op as i32, iters) },
        Kind::RuntimeNew => unreachable!(),
    };
    unsafe { rhb_jsi_free(bench) };
    duration(ns)
}

/// Evaluate a script or bytecode file with a global `print`; the time spent
/// evaluating, or `None` if it threw (the error is printed).
pub fn eval_file(data: &[u8], url: &str) -> Option<Duration> {
    let mut ns = 0;
    let ok = unsafe {
        rhb_jsi_eval_file(
            data.as_ptr(),
            data.len(),
            url.as_ptr().cast(),
            url.len(),
            &mut ns,
        )
    };
    if ok { duration(ns) } else { None }
}
