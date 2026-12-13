//! The cases on rusty_hermes, doing the same work as `cpp/jsi_bench.cpp`.

use std::hint::black_box;
use std::time::{Duration, Instant};

use rusty_hermes::{Error, Function, JsString, Object, Runtime, Value, hermes_op};

use crate::{Case, JS_WARMUP_ITERS, Kind, NativeOp, js_loop_source};

#[hermes_op]
fn add(a: f64, b: f64) -> f64 {
    a + b
}

#[hermes_op]
fn noop() {}

#[hermes_op]
fn strlen(s: String) -> f64 {
    s.len() as f64
}

#[hermes_op]
fn print(line: String) {
    println!("{line}");
}

/// A runtime with the globals the cases use, matching `Bench` in
/// `cpp/jsi_bench.cpp`.
fn bench_runtime() -> rusty_hermes::Result<Runtime> {
    let rt = Runtime::new()?;
    add::register(&rt)?;
    noop::register(&rt)?;
    strlen::register(&rt)?;
    let add_closure = Function::from_closure(&rt, "addClosure", 2, |rt, _this, args| {
        let arg = |i: usize| args.get(i).and_then(Value::as_number).unwrap_or(0.0);
        Ok(Value::from_number(rt, arg(0) + arg(1)))
    })?;
    rt.global().set("addClosure", add_closure)?;
    let js_add = rt.eval("(function (a, b) { return a + b; })")?;
    rt.global().set("jsAdd", js_add)?;
    Ok(rt)
}

/// Run `case` with `iters` operations in a fresh runtime.
pub fn run(case: &Case, iters: u64) -> Option<Duration> {
    let result = match case.kind {
        Kind::RuntimeNew => time_runtime_new(iters),
        kind => bench_runtime().and_then(|rt| match kind {
            Kind::JsLoop { body } => time_js(&rt, &js_loop_source(body), iters),
            Kind::Native(op) => time_native(&rt, op, iters),
            Kind::RuntimeNew => unreachable!(),
        }),
    };
    result.map_err(|e| eprintln!("rust: {e}")).ok()
}

/// Evaluate `src`, a loop function from [`js_loop_source`], run it
/// [`JS_WARMUP_ITERS`] times to warm up, then time a run of `iters`.
fn time_js(rt: &Runtime, src: &str, iters: u64) -> rusty_hermes::Result<Duration> {
    let f = rt.eval(src)?.into_function()?;
    f.call(&[Value::from_number(rt, JS_WARMUP_ITERS as f64)])?;
    let n = Value::from_number(rt, iters as f64);
    let start = Instant::now();
    f.call(&[n])?;
    Ok(start.elapsed())
}

fn time_native(rt: &Runtime, op: NativeOp, iters: u64) -> rusty_hermes::Result<Duration> {
    let mut acc = 0.0;
    let start;
    match op {
        NativeOp::CallJs => {
            let js_add = rt.global().get("jsAdd")?.into_function()?;
            start = Instant::now();
            for i in 0..iters {
                let args = [
                    Value::from_number(rt, acc),
                    Value::from_number(rt, i as f64),
                ];
                acc = number(js_add.call(&args)?)?;
            }
        }
        NativeOp::SetProperty => {
            let obj = Object::new(rt)?;
            start = Instant::now();
            for i in 0..iters {
                obj.set("x", i as f64)?;
            }
        }
        NativeOp::GetProperty => {
            let obj = Object::new(rt)?;
            obj.set("x", 1.0)?;
            start = Instant::now();
            for _ in 0..iters {
                acc += number(obj.get("x")?)?;
            }
        }
        NativeOp::NewString => {
            start = Instant::now();
            for _ in 0..iters {
                black_box(JsString::new(rt, "hello world")?);
            }
        }
        NativeOp::ReadString => {
            let s = JsString::new(rt, "hello world")?;
            start = Instant::now();
            for _ in 0..iters {
                acc += s.to_rust_string()?.len() as f64;
            }
        }
        NativeOp::EvalSmall => {
            start = Instant::now();
            for _ in 0..iters {
                acc += number(rt.eval("1 + 2")?)?;
            }
        }
    }
    let elapsed = start.elapsed();
    black_box(acc);
    Ok(elapsed)
}

fn time_runtime_new(iters: u64) -> rusty_hermes::Result<Duration> {
    let start = Instant::now();
    for _ in 0..iters {
        black_box(Runtime::new()?);
    }
    Ok(start.elapsed())
}

fn number(v: Value<'_>) -> rusty_hermes::Result<f64> {
    v.as_number().ok_or(Error::TypeError {
        expected: "number",
        got: "another value",
    })
}

/// Evaluate a script or bytecode file with a global `print`; the time spent
/// evaluating, or `None` if it threw (the error is printed).
pub fn eval_file(rt: &Runtime, data: &[u8], url: &str) -> Option<Duration> {
    let installed = print::register(rt);
    if let Err(e) = installed {
        eprintln!("rust: {e}");
        return None;
    }
    let start = Instant::now();
    match rt.eval_bytes(data, url) {
        Ok(_) => Some(start.elapsed()),
        Err(e) => {
            eprintln!("rust: {e}");
            None
        }
    }
}
