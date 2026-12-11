//! Structured clone between runtimes (`jsi-unstable` feature).
#![cfg(feature = "jsi-unstable")]

use std::cell::RefCell;
use std::rc::Rc;

use rusty_hermes::{
    Array, ArrayBuffer, Error, Function, HostObject, MutableBuffer, Object, PropNameId, Result,
    Runtime, Serialized, Value,
};

/// Bind `value` to the global `v` and evaluate `js`, which must yield `true`.
fn assert_js<'rt>(rt: &'rt Runtime, value: impl Into<Value<'rt>>, js: &str) {
    rt.global().set("v", value.into()).unwrap();
    let ok = rt
        .eval(js)
        .unwrap_or_else(|e| panic!("`{js}` threw: {e}"))
        .as_bool();
    assert_eq!(ok, Some(true), "`{js}` was not true");
}

fn message(err: Error) -> String {
    err.to_string()
}

/// A one-element JS array holding `buf`, for use as a transfer list.
fn transfer_list<'rt>(rt: &'rt Runtime, buf: &ArrayBuffer<'rt>) -> Array<'rt> {
    let list = Array::new(rt, 0).unwrap();
    list.push(&[Value::from(buf.duplicate())]).unwrap();
    list
}

#[test]
fn serialized_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<Serialized>();
}

#[test]
fn primitives_round_trip() {
    let rt = Runtime::new().unwrap();
    for (src, check) in [
        ("undefined", "v === undefined"),
        ("null", "v === null"),
        ("true", "v === true"),
        ("-1.5", "v === -1.5"),
        ("NaN", "Number.isNaN(v)"),
        ("-0", "Object.is(v, -0)"),
        ("'h\\u00e9llo \\u{1F600}'", "v === 'h\\u00e9llo \\u{1F600}'"),
        ("2n ** 70n", "v === 2n ** 70n"),
    ] {
        let serialized = rt.serialize(&rt.eval(src).unwrap()).unwrap();
        assert!(!serialized.is_transfer());
        assert_js(&rt, rt.deserialize(&serialized).unwrap(), check);
    }
}

#[test]
fn nested_values_cycles_and_builtins_arrive_in_a_second_runtime() {
    let source = Runtime::new().unwrap();
    let value = source
        .eval(
            "const o = {
                 list: [1, 'two', {three: 3}, [4]],
                 date: new Date(86400000),
                 map: new Map([['k', {n: 1}]]),
                 set: new Set(['a', 2]),
                 re: /ab+c/gi,
                 err: new RangeError('boom'),
                 bytes: new Uint8Array([1, 2, 3]),
                 boxed: new String('s'),
             };
             o.self = o;
             o.same = o.list;
             o.map.set('back', o);
             o",
        )
        .unwrap();
    let serialized = source.serialize(&value).unwrap();

    let target = Runtime::new().unwrap();
    let copy = target.deserialize(&serialized).unwrap();
    for check in [
        "JSON.stringify(v.list) === JSON.stringify([1, 'two', {three: 3}, [4]])",
        "Array.isArray(v.list) && v.list.length === 4",
        "v.date instanceof Date && v.date.getTime() === 86400000",
        "v.map instanceof Map && v.map.size === 2 && v.map.get('k').n === 1",
        "v.set instanceof Set && v.set.has('a') && v.set.has(2) && v.set.size === 2",
        "v.re instanceof RegExp && v.re.source === 'ab+c' && v.re.flags === 'gi'",
        "v.err instanceof RangeError && v.err.message === 'boom'",
        "v.bytes instanceof Uint8Array && v.bytes.join() === '1,2,3'",
        "v.boxed instanceof String && v.boxed.valueOf() === 's'",
        // Cycles and shared references keep their shape.
        "v.self === v && v.same === v.list && v.map.get('back') === v",
        "Object.getPrototypeOf(v) === Object.prototype",
    ] {
        assert_js(&target, copy.duplicate(), check);
    }
}

#[test]
fn a_serialized_value_can_be_deserialized_repeatedly_and_outlives_its_runtime() {
    let serialized = {
        let source = Runtime::new().unwrap();
        let value = source.eval("({n: 1, buf: new ArrayBuffer(2)})").unwrap();
        source.serialize(&value).unwrap()
    };
    let rt = Runtime::new().unwrap();
    let first = rt.deserialize(&serialized).unwrap().into_object().unwrap();
    let second = rt.deserialize(&serialized).unwrap().into_object().unwrap();
    // Independent copies: changing one leaves the other alone.
    assert!(!first.strict_equals(&second));
    first.set("n", 2.0).unwrap();
    assert_eq!(second.get("n").unwrap().as_number(), Some(1.0));
    // An ArrayBuffer that is not transferred is copied each time.
    let a = first.get("buf").unwrap().into_array_buffer().unwrap();
    let b = second.get("buf").unwrap().into_array_buffer().unwrap();
    a.write(0, &[9, 9]).unwrap();
    assert_eq!(b.to_vec(), [0, 0]);

    let other = Runtime::new().unwrap();
    assert_js(&other, other.deserialize(&serialized).unwrap(), "v.n === 1");
}

#[test]
fn serializing_copies_and_leaves_the_source_alone() {
    let rt = Runtime::new().unwrap();
    let value = rt.eval("globalThis.src = {n: 1}; src").unwrap();
    let serialized = rt.serialize(&value).unwrap();
    rt.eval("src.n = 2").unwrap();
    let copy = rt.deserialize(&serialized).unwrap();
    assert_js(&rt, copy, "v.n === 1 && v !== src && src.n === 2");
}

#[test]
fn a_serialized_value_can_be_deserialized_on_another_thread() {
    let source = Runtime::new().unwrap();
    let value = source.eval("({from: 'main', list: [1, 2, 3]})").unwrap();
    let serialized = source.serialize(&value).unwrap();

    let reply = std::thread::spawn(move || {
        let worker = Runtime::new().unwrap();
        let copy = worker.deserialize(&serialized).unwrap();
        assert_js(
            &worker,
            copy,
            "v.from === 'main' && v.list.join() === '1,2,3'",
        );
        let answer = worker.eval("({from: 'worker', sum: 6})").unwrap();
        worker.serialize(&answer).unwrap()
    })
    .join()
    .unwrap();

    let answer = source.deserialize(&reply).unwrap();
    assert_js(&source, answer, "v.from === 'worker' && v.sum === 6");
}

#[test]
fn transfer_moves_an_array_buffer_between_runtimes() {
    let source = Runtime::new().unwrap();
    let value = source
        .eval(
            "globalThis.buf = new ArrayBuffer(4);
             new Uint8Array(buf).set([1, 2, 3, 4]);
             globalThis.copied = new Uint8Array([7, 8]).buffer;
             ({buf, view: new Uint8Array(buf, 1, 2), copied})",
        )
        .unwrap();
    let buf = source.eval("buf").unwrap().into_array_buffer().unwrap();
    let list = transfer_list(&source, &buf);

    let serialized = source.serialize_with_transfer(&value, &list).unwrap();
    assert!(serialized.is_transfer());
    // The transferred buffer is detached in the source; the other is not.
    assert!(buf.is_detached().unwrap());
    assert_eq!(buf.size(), 0);
    assert_js(
        &source,
        Value::undefined(&source),
        "buf.byteLength === 0 && copied.byteLength === 2",
    );

    let target = Runtime::new().unwrap();
    let result = target.deserialize_with_transfer(serialized).unwrap();
    assert_eq!(result.len().unwrap(), 2);
    let moved = result.get(1).unwrap().into_array_buffer().unwrap();
    assert!(!moved.is_detached().unwrap());
    assert_eq!(moved.to_vec(), [1, 2, 3, 4]);
    assert_js(
        &target,
        result,
        "const [value, moved] = v;
         value.buf === moved
             && value.view.buffer === moved
             && value.view.join() === '2,3'
             && value.copied !== moved
             && new Uint8Array(value.copied).join() === '7,8'",
    );
}

#[test]
fn transfer_works_across_threads_and_back() {
    let main = Runtime::new().unwrap();
    // One buffer allocated by the engine, one backed by native memory.
    let js_buf = main
        .eval("const b = new ArrayBuffer(3); new Uint8Array(b).set([1, 2, 3]); b")
        .unwrap()
        .into_array_buffer()
        .unwrap();
    let native_buf = ArrayBuffer::new(&main, 2).unwrap();
    native_buf.write(0, &[10, 20]).unwrap();
    let list = Array::new(&main, 0).unwrap();
    list.push(&[
        Value::from(js_buf.duplicate()),
        Value::from(native_buf.duplicate()),
    ])
    .unwrap();

    let outgoing = main
        .serialize_with_transfer(&Value::from(list.duplicate()), &list)
        .unwrap();
    assert!(js_buf.is_detached().unwrap());
    assert!(native_buf.is_detached().unwrap());
    assert!(native_buf.try_get_mutable_buffer().unwrap().is_none());

    let incoming = std::thread::spawn(move || {
        let worker = Runtime::new().unwrap();
        let result = worker.deserialize_with_transfer(outgoing).unwrap();
        assert_eq!(result.len().unwrap(), 3);
        assert_js(
            &worker,
            result.duplicate(),
            "const [value, a, b] = v;
             value[0] === a && value[1] === b
                 && new Uint8Array(a).join() === '1,2,3'
                 && new Uint8Array(b).join() === '10,20'
                 && (new Uint8Array(a)[0] = 100, new Uint8Array(b)[0] = 200, true)",
        );
        // The native memory arrives as native memory.
        let b = result.get(2).unwrap().into_array_buffer().unwrap();
        let handle = b.try_get_mutable_buffer().unwrap().unwrap();
        assert_eq!(handle.to_vec(), [200, 20]);
        drop(handle);
        // Send both straight back.
        let list = Array::new(&worker, 0).unwrap();
        list.push(&[result.get(1).unwrap(), result.get(2).unwrap()])
            .unwrap();
        worker
            .serialize_with_transfer(&Value::undefined(&worker), &list)
            .unwrap()
    })
    .join()
    .unwrap();

    let result = main.deserialize_with_transfer(incoming).unwrap();
    assert!(result.get(0).unwrap().is_undefined());
    let a = result.get(1).unwrap().into_array_buffer().unwrap();
    let b = result.get(2).unwrap().into_array_buffer().unwrap();
    assert_eq!(a.to_vec(), [100, 2, 3]);
    assert_eq!(b.to_vec(), [200, 20]);
    main.collect_garbage("test").unwrap();
}

#[test]
fn an_undelivered_transfer_can_be_dropped_anywhere() {
    let rt = Runtime::new().unwrap();
    let js_buf = rt
        .eval("new ArrayBuffer(1024)")
        .unwrap()
        .into_array_buffer()
        .unwrap();
    let native_buf = ArrayBuffer::new(&rt, 1024).unwrap();
    let list = Array::new(&rt, 0).unwrap();
    list.push(&[
        Value::from(js_buf.duplicate()),
        Value::from(native_buf.duplicate()),
    ])
    .unwrap();
    let serialized = rt
        .serialize_with_transfer(&Value::null(&rt), &list)
        .unwrap();
    std::thread::spawn(move || drop(serialized)).join().unwrap();
    assert!(js_buf.is_detached().unwrap());
    rt.collect_garbage("test").unwrap();
}

struct Host;

impl HostObject for Host {
    fn get<'a>(&self, rt: &'a Runtime, _name: &PropNameId<'a>) -> Result<Value<'a>> {
        Ok(Value::undefined(rt))
    }
}

#[test]
fn uncloneable_values_are_errors() {
    let rt = Runtime::new().unwrap();
    rt.global()
        .set("host", Object::from_host_object(&rt, Host).unwrap())
        .unwrap();
    for (src, expected) in [
        ("(function f() {})", "Functions are not serializable"),
        ("Symbol('s')", "Symbols are not serializable"),
        ("host", "Host Objects are not serializable"),
        ("({deep: [{f: () => 1}]})", "Functions are not serializable"),
        (
            "new Map([[1, Symbol.iterator]])",
            "Symbols are not serializable",
        ),
        ("new Proxy({}, {})", "Unserializable object type"),
        (
            "(function () { return arguments; })(1)",
            "Unserializable object type",
        ),
        (
            "({get x() { throw new TypeError('getter threw'); }})",
            "getter threw",
        ),
    ] {
        let value = rt.eval(src).unwrap();
        let err = message(rt.serialize(&value).unwrap_err());
        assert!(err.contains(expected), "{src}: {err}");

        let list = Array::new(&rt, 0).unwrap();
        let err = message(rt.serialize_with_transfer(&value, &list).unwrap_err());
        assert!(err.contains(expected), "{src} (transfer): {err}");
    }
    // The runtime is still usable afterwards.
    let ok = rt.serialize(&rt.eval("[1]").unwrap()).unwrap();
    assert_js(&rt, rt.deserialize(&ok).unwrap(), "v[0] === 1");
}

#[test]
fn invalid_transfer_lists_are_errors_and_detach_nothing() {
    let rt = Runtime::new().unwrap();
    let buf = rt
        .eval("globalThis.buf = new ArrayBuffer(8); buf")
        .unwrap()
        .into_array_buffer()
        .unwrap();
    let value = Value::from(buf.duplicate());
    for (list, expected) in [
        ("[buf, 1]", "non-transferable"),
        ("[buf, {}]", "non-transferable"),
        ("[buf, new Uint8Array(1)]", "non-transferable"),
        ("[buf, buf]", "same value twice"),
        ("[buf, , ]", "non-transferable"),
        (
            "(() => { const l = [buf]; l.length = 3; return l; })()",
            "non-transferable",
        ),
        (
            "[buf, (() => { const d = new ArrayBuffer(1); d.transfer(); return d; })()]",
            "Detached",
        ),
    ] {
        let list = rt.eval(list).unwrap().into_array().unwrap();
        let err = message(rt.serialize_with_transfer(&value, &list).unwrap_err());
        assert!(err.contains(expected), "{err}");
        assert!(!buf.is_detached().unwrap());
        assert_eq!(buf.size(), 8);
    }
    // A function in the value fails before anything is detached, too.
    let list = transfer_list(&rt, &buf);
    let bad = rt.eval("({buf, f() {}})").unwrap();
    assert!(rt.serialize_with_transfer(&bad, &list).is_err());
    assert!(!buf.is_detached().unwrap());
}

#[test]
fn the_two_kinds_cannot_be_mixed() {
    let rt = Runtime::new().unwrap();
    let value = rt.eval("({a: 1})").unwrap();

    let plain = rt.serialize(&value).unwrap();
    let err = message(rt.deserialize_with_transfer(plain).unwrap_err());
    assert!(err.contains("without a transfer list"), "{err}");

    let buf = rt
        .eval("new ArrayBuffer(4)")
        .unwrap()
        .into_array_buffer()
        .unwrap();
    let list = transfer_list(&rt, &buf);
    let transfer = rt.serialize_with_transfer(&value, &list).unwrap();
    let err = message(rt.deserialize(&transfer).unwrap_err());
    assert!(err.contains("with a transfer list"), "{err}");
    // The failed attempt did not consume it.
    let result = rt.deserialize_with_transfer(transfer).unwrap();
    assert_eq!(result.len().unwrap(), 2);
    assert_js(&rt, result, "v[0].a === 1 && v[1].byteLength === 4");
}

#[test]
fn an_empty_transfer_list_still_needs_deserialize_with_transfer() {
    let rt = Runtime::new().unwrap();
    let list = Array::new(&rt, 0).unwrap();
    let serialized = rt
        .serialize_with_transfer(&rt.eval("'only'").unwrap(), &list)
        .unwrap();
    assert!(serialized.is_transfer());
    let result = rt.deserialize_with_transfer(serialized).unwrap();
    assert_eq!(result.len().unwrap(), 1);
    assert_eq!(result.get(0).unwrap().to_rust_string().unwrap(), "only");
}

#[test]
fn values_of_another_runtime_are_rejected() {
    let a = Runtime::new().unwrap();
    let b = Runtime::new().unwrap();
    let value = a.eval("({})").unwrap();
    let err = message(b.serialize(&value).unwrap_err());
    assert!(err.contains("different runtime"), "{err}");

    let list_a = Array::new(&a, 0).unwrap();
    let list_b = Array::new(&b, 0).unwrap();
    assert!(b.serialize_with_transfer(&value, &list_b).is_err());
    assert!(a.serialize_with_transfer(&value, &list_b).is_err());
    assert!(a.serialize_with_transfer(&value, &list_a).is_ok());
}

#[test]
fn a_buffer_with_a_live_mutable_buffer_is_not_transferred() {
    let rt = Runtime::new().unwrap();
    let buf = ArrayBuffer::new(&rt, 4).unwrap();
    buf.write(0, &[1, 2, 3, 4]).unwrap();
    let list = transfer_list(&rt, &buf);
    let value = Value::from(buf.duplicate());

    let handle = buf.try_get_mutable_buffer().unwrap().unwrap();
    let err = message(rt.serialize_with_transfer(&value, &list).unwrap_err());
    assert!(err.contains("MutableBuffer"), "{err}");
    // Nothing was detached, and copying is still fine.
    assert!(!buf.is_detached().unwrap());
    assert_eq!(handle.to_vec(), [1, 2, 3, 4]);
    let copy = rt.serialize(&value).unwrap();
    assert_js(&rt, rt.deserialize(&copy).unwrap(), "v.byteLength === 4");

    // Once the handle is gone the transfer goes through.
    drop(handle);
    let serialized = rt.serialize_with_transfer(&value, &list).unwrap();
    assert!(buf.is_detached().unwrap());
    let result = rt.deserialize_with_transfer(serialized).unwrap();
    let moved = result.get(1).unwrap().into_array_buffer().unwrap();
    assert_eq!(moved.to_vec(), [1, 2, 3, 4]);
}

#[test]
fn a_mutable_buffer_taken_during_serialization_blocks_delivery() {
    let rt = Runtime::new().unwrap();
    let buf = ArrayBuffer::new(&rt, 4).unwrap();
    rt.global().set("buf", buf.duplicate()).unwrap();

    // A host function that grabs a MutableBuffer, called from a getter that
    // runs while the value is being serialized: after the up-front check,
    // before the buffer is detached.
    let slot: Rc<RefCell<Option<MutableBuffer>>> = Rc::new(RefCell::new(None));
    let grab = {
        let slot = Rc::clone(&slot);
        Function::from_closure(&rt, "grab", 1, move |rt, _this, args| {
            let buf = args[0].duplicate().into_array_buffer()?;
            *slot.borrow_mut() = buf.try_get_mutable_buffer()?;
            Ok(Value::undefined(rt))
        })
        .unwrap()
    };
    rt.global().set("grab", grab).unwrap();
    let value = rt
        .eval("({get sneaky() { grab(buf); return 1; }})")
        .unwrap();
    let list = transfer_list(&rt, &buf);

    let serialized = rt.serialize_with_transfer(&value, &list).unwrap();
    assert!(slot.borrow().is_some());
    assert!(buf.is_detached().unwrap());

    // The memory is still shared with the handle, so no runtime gets it.
    let target = Runtime::new().unwrap();
    let err = message(target.deserialize_with_transfer(serialized).unwrap_err());
    assert!(err.contains("MutableBuffer"), "{err}");
    let handle = slot.borrow_mut().take().unwrap();
    handle.write(0, &[5, 6, 7, 8]).unwrap();
    assert_eq!(handle.to_vec(), [5, 6, 7, 8]);
    drop(handle);
    target.collect_garbage("test").unwrap();
    assert_js(&target, Value::undefined(&target), "1 + 1 === 2");
}
