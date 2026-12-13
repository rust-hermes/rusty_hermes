//! Advanced features demo — RuntimeConfig, JSON, PreparedJS, ArrayBuffer,
//! BigInt, GC, time limits, microtask queue, unique IDs, and code coverage.
//!
//! Run with:
//!   cargo run --example advanced

use rusty_hermes::{
    ArrayBuffer, BigInt, JsString, Object, PropNameId, Runtime, RuntimeConfig, Value,
};

fn main() {
    // -- Custom runtime configuration ----------------------------------------
    let config = RuntimeConfig::builder()
        .enable_eval(false) // disable eval() inside JS
        .max_heap_size(256 << 20) // cap the JS heap at 256 MiB
        .build();
    let rt = Runtime::with_config(config).unwrap();

    println!("Runtime: {}", rt.description());
    println!("Bytecode version: {}", Runtime::bytecode_version());

    // -- Parse JSON ----------------------------------------------------------
    let val = rt
        .create_value_from_json(r#"{"name": "Hermes", "version": 1}"#)
        .unwrap();
    let obj = val.into_object().unwrap();
    let name = obj.get("name").unwrap().into_string().unwrap();
    println!("Parsed JSON: name = {}", name.to_rust_string().unwrap());

    // -- PropNameId-based property access ------------------------------------
    let key = PropNameId::from_utf8(&rt, "version").unwrap();
    let version = obj.get(&key).unwrap();
    println!(
        "version (via PropNameId) = {}",
        version.as_number().unwrap()
    );

    // -- Delete property -----------------------------------------------------
    obj.set("temp", 99.0).unwrap();
    assert!(obj.has("temp").unwrap());
    obj.delete("temp").unwrap();
    assert!(!obj.has("temp").unwrap());
    println!("Delete property: OK");

    // -- Computed property access (Value key) ---------------------------------
    let arr_val = rt.create_value_from_json("[10, 20, 30]").unwrap();
    let arr_obj = arr_val.into_object().unwrap();
    let idx = Value::from_number(&rt, 1.0);
    let elem = arr_obj.get(&idx).unwrap();
    println!("arr[1] via Value key = {}", elem.as_number().unwrap());

    // -- Unique IDs ----------------------------------------------------------
    let obj1 = Object::new(&rt).unwrap();
    let obj2 = Object::new(&rt).unwrap();
    println!(
        "Unique IDs: obj1={}, obj2={} (different={})",
        obj1.unique_id(),
        obj2.unique_id(),
        obj1.unique_id() != obj2.unique_id()
    );

    let s1 = JsString::new(&rt, "hello").unwrap();
    println!("String unique ID: {}", s1.unique_id());

    let pn = PropNameId::from_utf8(&rt, "test").unwrap();
    println!("PropNameId unique ID: {}", pn.unique_id());

    // -- PreparedJavaScript (compile once, run many) -------------------------
    let prepared = rt.prepare_javascript("1 + 2 + 3", "compiled.js").unwrap();
    let r1 = rt.evaluate_prepared_javascript(&prepared).unwrap();
    let r2 = rt.evaluate_prepared_javascript(&prepared).unwrap();
    println!(
        "PreparedJS: first={}, second={}",
        r1.as_number().unwrap(),
        r2.as_number().unwrap()
    );

    // -- ArrayBuffer ---------------------------------------------------------
    let buf = ArrayBuffer::new(&rt, 4).unwrap();
    buf.write(0, &[0xDE, 0xAD, 0xBE, 0xEF]).unwrap();
    let bytes = buf.to_vec();
    println!(
        "ArrayBuffer: [{:#04X}, {:#04X}, {:#04X}, {:#04X}]",
        bytes[0], bytes[1], bytes[2], bytes[3]
    );

    // Pass ArrayBuffer to JS and read it back
    let global = rt.global();
    global.set("myBuf", buf).unwrap();
    let size = rt
        .eval("new Uint8Array(myBuf).length")
        .unwrap()
        .as_number()
        .unwrap();
    println!("ArrayBuffer size from JS: {}", size);

    // -- BigInt --------------------------------------------------------------
    let big = BigInt::from_i64(&rt, 9_007_199_254_740_993).unwrap(); // 2^53 + 1
    let s = big.to_js_string(10).unwrap();
    println!("BigInt: {}", s.to_rust_string().unwrap());

    let hex = big.to_js_string(16).unwrap();
    println!("BigInt (hex): 0x{}", hex.to_rust_string().unwrap());

    // BigInt i64 round-trip
    let neg = BigInt::from_i64(&rt, -42).unwrap();
    assert_eq!(neg.truncate_to_i64(), -42);
    println!("BigInt i64 round-trip: -42 = {}", neg.truncate_to_i64());

    // -- Value cloning -------------------------------------------------------
    let original = rt.eval("'hello world'").unwrap();
    let cloned = original.duplicate().unwrap();
    assert!(original.strict_equals(&cloned));
    println!("Value clone: strict_equals = true");

    // -- Value to string -----------------------------------------------------
    let num = rt.eval("3.14").unwrap();
    println!(
        "Value::to_rust_string(3.14) = {}",
        num.to_rust_string().unwrap()
    );

    // -- Time limit ----------------------------------------------------------
    rt.watch_time_limit(5000); // 5 second limit
    let val = rt.eval("42").unwrap();
    println!("With time limit: {}", val.as_number().unwrap());
    rt.unwatch_time_limit();

    // -- Interrupt from another thread ---------------------------------------
    let handle = rt.interrupt_handle();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        handle.trigger_timeout();
    });
    let err = rt.eval("while (true) {}").unwrap_err();
    println!("Interrupted infinite loop: {err}");

    // -- Queue microtask & drain ---------------------------------------------
    rt.eval("var microtaskResult = 0").unwrap();
    let func = rt
        .eval("(function() { microtaskResult = 123; })")
        .unwrap()
        .into_function()
        .unwrap();
    rt.queue_microtask(&func).unwrap();
    let drained = rt.drain_microtasks().unwrap();
    let result = rt.eval("microtaskResult").unwrap();
    println!(
        "Microtask: drained={drained}, result={}",
        result.as_number().unwrap()
    );

    // -- GC ------------------------------------------------------------------
    rt.eval("var junk = []; for (let i = 0; i < 10000; i++) junk.push({i}); junk = null")
        .unwrap();
    let before = rt.heap_info(false).unwrap()["hermes_allocatedBytes"];
    rt.collect_garbage("example").unwrap();
    let after = rt.heap_info(false).unwrap()["hermes_allocatedBytes"];
    println!("GC: allocated bytes {before} -> {after}");

    // -- Code coverage profiler ----------------------------------------------
    // The profiler records functions as they run, so enable it before the
    // runtime you want to cover evaluates anything. Results are keyed by
    // the runtime's GC name; give it one to find its entry.
    Runtime::enable_code_coverage_profiler();
    println!(
        "Code coverage profiler enabled: {}",
        Runtime::is_code_coverage_profiler_enabled()
    );
    let covered = Runtime::with_config(RuntimeConfig::builder().gc_name("coverage").build())
        .unwrap();
    covered
        .eval_with_url(
            "function used() { return 1; }\nfunction unused() { return 2; }\nused();",
            "coverage.js",
        )
        .unwrap();
    Runtime::disable_code_coverage_profiler();

    let executed = Runtime::executed_functions().unwrap();
    let ran: Vec<_> = executed["coverage"]
        .iter()
        .filter(|f| f.source == "coverage.js")
        .collect();
    // The top-level script counts as a function, so this is 2: the script
    // and used(). unused() never ran and is not listed.
    println!("Executed functions in coverage.js: {}", ran.len());
    for f in &ran {
        println!("  segment {} offset {}", f.segment_id, f.virtual_offset);
    }

    // -- Profiling registration ----------------------------------------------
    rt.register_for_profiling();
    rt.unregister_for_profiling();
    println!("Profiling register/unregister: OK");

    // -- Reset timezone cache ------------------------------------------------
    rt.reset_timezone_cache();
    println!("Reset timezone cache: OK");

    println!("\nAll advanced features working!");
}
