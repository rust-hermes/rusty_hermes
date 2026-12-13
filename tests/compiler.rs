//! Tests for compiling JavaScript to bytecode in-process with `compile`.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{CompileOptions, DiagnosticKind, Error, Runtime, RuntimeConfig, compile};

fn run(rt: &Runtime, bytecode: &[u8], url: &str) -> rusty_hermes::Result<f64> {
    let prepared = rt.prepare_javascript_bytes(bytecode, url)?;
    let value = rt.evaluate_prepared_javascript(&prepared)?;
    Ok(value.as_number().expect("a number"))
}

#[test]
fn compiles_bytecode_the_runtime_runs() {
    let source = "function add(a, b) { return a + b; } add(40, 2)";
    for options in [
        CompileOptions::default(),
        CompileOptions::default().optimize(false),
        CompileOptions::default().emit_async_break_check(true),
        CompileOptions::default().inline_max_size(0),
    ] {
        let bytecode = compile(source, "add.js", &options).unwrap();
        assert!(Runtime::is_hermes_bytecode(&bytecode));
        assert_eq!(Runtime::bytecode_sanity_check_detailed(&bytecode), Ok(()));
        let rt = Runtime::new().unwrap();
        assert_eq!(run(&rt, &bytecode, "add.js").unwrap(), 42.0);
        // Also through eval_bytes.
        let val = rt.eval_bytes(&bytecode, "add.js").unwrap();
        assert_eq!(val.as_number(), Some(42.0));
    }
}

#[test]
fn compiles_empty_source() {
    let bytecode = compile("", "empty.js", &CompileOptions::default()).unwrap();
    let rt = Runtime::new().unwrap();
    let prepared = rt.prepare_javascript_bytes(&bytecode, "empty.js").unwrap();
    assert!(
        rt.evaluate_prepared_javascript(&prepared)
            .unwrap()
            .is_undefined()
    );
}

#[test]
fn reports_syntax_errors_with_their_location() {
    let err = compile(
        "var a = 1;\nvar = 2;\n",
        "broken.js",
        &CompileOptions::default(),
    )
    .unwrap_err();
    assert_eq!(err.source_url(), "broken.js");
    let errors: Vec<_> = err.errors().collect();
    assert!(!errors.is_empty(), "{err:?}");
    assert_eq!(errors[0].kind, DiagnosticKind::Error);
    assert_eq!((errors[0].line, errors[0].column), (2, 5), "{err:?}");
    assert!(!errors[0].message.is_empty());
    let text = err.to_string();
    assert!(text.starts_with("broken.js:2:5: error: "), "{text}");
}

#[test]
fn reports_every_error() {
    let err = compile(
        "'use strict';\nwith (a) {}\ndelete b;\n",
        "strict.js",
        &CompileOptions::default(),
    )
    .unwrap_err();
    let lines: Vec<_> = err.errors().map(|d| d.line).collect();
    assert_eq!(lines, [2, 3], "{err:?}");
    assert_eq!(err.to_string().lines().count(), 2, "{err}");
}

#[test]
fn warnings_do_not_fail_compilation() {
    // Hermes warns about undefined variables, like `hermesc` without
    // `-Wno-undefined-variable`, but compiles the code all the same.
    let source = "function f() { return typeof notDefinedAnywhere; } f()";
    let bytecode = compile(source, "warn.js", &CompileOptions::default()).unwrap();
    let rt = Runtime::new().unwrap();
    let prepared = rt.prepare_javascript_bytes(&bytecode, "warn.js").unwrap();
    let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(
        val.into_string().unwrap().to_rust_string().unwrap(),
        "undefined"
    );
}

#[test]
fn compiled_code_keeps_throw_locations() {
    let source = "function fail() {\n  throw new Error('boom');\n}\nfail();\n";
    for options in [
        CompileOptions::default(),
        CompileOptions::default().optimize(false),
    ] {
        let bytecode = compile(source, "app.js", &options).unwrap();
        let rt = Runtime::new().unwrap();
        let prepared = rt.prepare_javascript_bytes(&bytecode, "app.js").unwrap();
        match rt.evaluate_prepared_javascript(&prepared) {
            Err(Error::JsException { message, stack, .. }) => {
                assert_eq!(message, "boom");
                let stack = stack.expect("a stack");
                assert!(stack.contains("fail (app.js:2:"), "{stack}");
                assert!(stack.contains("app.js:4:"), "{stack}");
            }
            other => panic!("expected a JS exception, got {other:?}"),
        }
    }
}

#[test]
fn source_map_locations_reach_stack_traces() {
    // Generated line 2 comes from line 10 of `original.ts`.
    let map = r#"{"version":3,"sources":["original.ts"],"names":[],"mappings":"AAAA;AASA"}"#;
    let source = "var x = 1;\nthrow new Error('mapped');\n";
    let options = CompileOptions::default().source_map(map);
    let bytecode = compile(source, "bundle.js", &options).unwrap();
    let rt = Runtime::new().unwrap();
    let prepared = rt.prepare_javascript_bytes(&bytecode, "bundle.js").unwrap();
    match rt.evaluate_prepared_javascript(&prepared) {
        Err(Error::JsException { stack, .. }) => {
            let stack = stack.expect("a stack");
            assert!(stack.contains("original.ts:10:"), "{stack}");
        }
        other => panic!("expected a JS exception, got {other:?}"),
    }
}

#[test]
fn language_extensions_follow_the_options() {
    // Block scoping: each iteration gets its own `i`.
    let scoping = "var fs = []; for (let i = 0; i < 3; i++) fs.push(() => i); fs[0]() + fs[2]()";
    let rt =
        Runtime::with_config(RuntimeConfig::builder().enable_block_scoping(true).build()).unwrap();
    let bytecode = compile(
        scoping,
        "scoping.js",
        &CompileOptions::default().es6_block_scoping(true),
    )
    .unwrap();
    assert_eq!(run(&rt, &bytecode, "scoping.js").unwrap(), 2.0);

    // Async generators are rejected unless enabled.
    let generators = "async function* g() { yield 1; } typeof g";
    let err = compile(generators, "gen.js", &CompileOptions::default()).unwrap_err();
    assert_eq!(err.errors().next().unwrap().line, 1, "{err:?}");
    let bytecode = compile(
        generators,
        "gen.js",
        &CompileOptions::default().async_generators(true),
    )
    .unwrap();
    let rt = Runtime::with_config(
        RuntimeConfig::builder()
            .enable_async_generators(true)
            .build(),
    )
    .unwrap();
    let prepared = rt.prepare_javascript_bytes(&bytecode, "gen.js").unwrap();
    let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(
        val.into_string().unwrap().to_rust_string().unwrap(),
        "function"
    );
}

// WebAssembly targets have no threads.
#[cfg(not(target_os = "wasi"))]
#[test]
fn compiles_on_many_threads_at_once() {
    let handles: Vec<_> = (0..8)
        .map(|n| {
            std::thread::spawn(move || {
                let source =
                    format!("var total = 0; for (var i = 0; i <= {n}; i++) total += i; total");
                compile(&source, "sum.js", &CompileOptions::default()).unwrap()
            })
        })
        .collect();
    let rt = Runtime::new().unwrap();
    for (n, handle) in handles.into_iter().enumerate() {
        let bytecode = handle.join().unwrap();
        assert_eq!(
            run(&rt, &bytecode, "sum.js").unwrap(),
            (n * (n + 1) / 2) as f64
        );
    }
}
