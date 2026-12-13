use libhermes_sys::*;

unsafe fn eval(rt: *mut HermesRt, script: &[u8]) -> HermesValue {
    let url = b"test.js";
    unsafe {
        hermes__Runtime__EvaluateJavaScript(
            rt,
            script.as_ptr(),
            script.len(),
            url.as_ptr().cast(),
            url.len(),
        )
    }
}

unsafe fn take_message(rt: *mut HermesRt) -> Option<String> {
    unsafe {
        let msg = hermes__Runtime__GetAndClearErrorMessage(rt, std::ptr::null_mut());
        if msg.is_null() {
            return None;
        }
        let s = std::ffi::CStr::from_ptr(msg).to_string_lossy().into_owned();
        hermes__Free(msg.cast());
        Some(s)
    }
}

#[test]
fn eval_simple_expression() {
    unsafe {
        let rt = hermes__Runtime__New();
        assert!(!rt.is_null());

        let result = eval(rt, b"1 + 2");

        assert!(!hermes__Runtime__HasPendingError(rt));
        assert_eq!(result.kind, HermesValueKind_Number);
        assert_eq!(result.data.number, 3.0);

        hermes__Runtime__Delete(rt);
    }
}

#[test]
fn eval_string_result() {
    unsafe {
        let rt = hermes__Runtime__New();

        let result = eval(rt, b"'hello' + ' ' + 'world'");
        assert_eq!(result.kind, HermesValueKind_String);

        let mut len = 0usize;
        let owned = hermes__String__ToUtf8Alloc(rt, result.data.pointer, &mut len);
        assert!(!owned.is_null());
        assert_eq!(len, 11); // "hello world"
        let bytes = std::slice::from_raw_parts(owned.cast::<u8>(), len);
        assert_eq!(std::str::from_utf8(bytes).unwrap(), "hello world");
        hermes__Free(owned.cast());

        let mut result = result;
        hermes__Value__Release(&mut result);
        hermes__Runtime__Delete(rt);
    }
}

#[test]
fn global_object_property() {
    unsafe {
        let rt = hermes__Runtime__New();

        let result = eval(rt, b"var x = 42; x");
        assert_eq!(result.kind, HermesValueKind_Number);
        assert_eq!(result.data.number, 42.0);

        // Read x from global object.
        let global = hermes__Runtime__Global(rt);
        assert!(!global.is_null());
        let prop_name = hermes__PropNameID__ForAscii(rt, b"x".as_ptr().cast(), 1);
        let val = hermes__Object__GetProperty__PropNameID(rt, global, prop_name);
        assert_eq!(val.kind, HermesValueKind_Number);
        assert_eq!(val.data.number, 42.0);

        hermes__PropNameID__Release(prop_name);
        hermes__Object__Release(global);
        hermes__Runtime__Delete(rt);
    }
}

#[test]
fn js_error_sets_value_message_and_stack() {
    unsafe {
        let rt = hermes__Runtime__New();

        let result = eval(rt, b"function f() { throw new TypeError('bad') } f()");
        assert_eq!(result.kind, HermesValueKind_Undefined);
        assert!(hermes__Runtime__HasPendingError(rt));

        assert_eq!(take_message(rt).as_deref(), Some("bad"));

        let stack = hermes__Runtime__GetAndClearErrorStack(rt, std::ptr::null_mut());
        assert!(!stack.is_null());
        let stack_s = std::ffi::CStr::from_ptr(stack)
            .to_string_lossy()
            .into_owned();
        assert!(stack_s.contains("f"), "stack: {stack_s}");
        hermes__Free(stack.cast());

        let mut err = hermes__Runtime__GetAndClearError(rt);
        assert_eq!(err.kind, HermesValueKind_Object);
        hermes__Value__Release(&mut err);

        assert!(!hermes__Runtime__HasPendingError(rt));
        hermes__Runtime__Delete(rt);
    }
}

#[test]
fn non_error_throw_has_string_message() {
    unsafe {
        let rt = hermes__Runtime__New();
        let _ = eval(rt, b"throw 42");
        assert!(hermes__Runtime__HasPendingError(rt));
        assert_eq!(take_message(rt).as_deref(), Some("42"));
        let mut err = hermes__Runtime__GetAndClearError(rt);
        assert_eq!(err.kind, HermesValueKind_Number);
        hermes__Value__Release(&mut err);
        hermes__Runtime__Delete(rt);
    }
}

#[test]
fn default_config_matches_engine_defaults() {
    unsafe {
        let mut cfg = std::mem::MaybeUninit::<HermesRuntimeConfig>::uninit();
        hermes__RuntimeConfig__Default(cfg.as_mut_ptr());
        let cfg = cfg.assume_init();
        assert!(cfg.enable_eval);
        assert!(cfg.es6_proxy);
        assert_eq!(cfg.max_num_registers, 128 * 1024);
        assert!(cfg.gc_max_heap_size > 0);
        assert!(cfg.gc_name.is_null());

        let rt = hermes__Runtime__NewWithConfig(&cfg);
        assert!(!rt.is_null());
        let result = eval(rt, b"6 * 7");
        assert_eq!(result.data.number, 42.0);
        hermes__Runtime__Delete(rt);
    }
}

unsafe fn take_create_error() -> Option<String> {
    unsafe {
        let mut len = 0;
        let ptr = hermes__Runtime__TakeCreateError(&mut len);
        if ptr.is_null() {
            assert_eq!(len, 0);
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len);
        let message = String::from_utf8(bytes.to_vec()).unwrap();
        hermes__Free(ptr.cast());
        Some(message)
    }
}

#[test]
fn failed_creation_reports_why() {
    unsafe {
        let mut cfg = std::mem::MaybeUninit::<HermesRuntimeConfig>::uninit();
        hermes__RuntimeConfig__Default(cfg.as_mut_ptr());
        let mut cfg = cfg.assume_init();
        cfg.gc_should_release_unused = 99;

        assert!(hermes__Runtime__NewWithConfig(&cfg).is_null());
        assert_eq!(
            take_create_error().as_deref(),
            Some("invalid gc_should_release_unused")
        );
        // Taking the reason clears it.
        assert_eq!(take_create_error(), None);

        // A later success clears an untaken reason.
        assert!(hermes__Runtime__NewWithConfig(&cfg).is_null());
        let rt = hermes__Runtime__New();
        assert!(!rt.is_null());
        assert_eq!(take_create_error(), None);
        hermes__Runtime__Delete(rt);

        // The reason belongs to the thread whose creation failed.
        assert!(hermes__Runtime__NewWithConfig(&cfg).is_null());
        let other = std::thread::spawn(|| take_create_error()).join().unwrap();
        assert_eq!(other, None);
        assert!(take_create_error().is_some());
    }
}

#[test]
fn interrupt_handle_survives_runtime_deletion() {
    unsafe {
        let rt = hermes__Runtime__New();
        let handle = hermes__Runtime__CreateInterruptHandle(rt);
        assert!(hermes__InterruptHandle__TriggerTimeout(handle));
        hermes__Runtime__Delete(rt);
        assert!(!hermes__InterruptHandle__TriggerTimeout(handle));
        hermes__InterruptHandle__Delete(handle);
    }
}
