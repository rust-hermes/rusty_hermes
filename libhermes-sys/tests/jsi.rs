use libhermes_sys::*;
use std::ptr;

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

unsafe extern "C" fn add_callback(
    _rt: *mut HermesRt,
    _this_val: *const HermesValue,
    args: *const HermesValue,
    arg_count: usize,
    _user_data: *mut std::ffi::c_void,
) -> HermesValue {
    unsafe {
        assert!(arg_count >= 2);
        let a = &*args;
        let b = &*args.add(1);

        assert_eq!(a.kind, HermesValueKind_Number);
        assert_eq!(b.kind, HermesValueKind_Number);

        HermesValue {
            kind: HermesValueKind_Number,
            data: HermesValueData {
                number: a.data.number + b.data.number,
            },
        }
    }
}

unsafe extern "C" fn failing_callback(
    rt: *mut HermesRt,
    _this_val: *const HermesValue,
    _args: *const HermesValue,
    _arg_count: usize,
    _user_data: *mut std::ffi::c_void,
) -> HermesValue {
    unsafe {
        let msg = b"boom from native";
        hermes__Runtime__SetPendingErrorMessage(rt, msg.as_ptr(), msg.len());
        HermesValue {
            kind: HermesValueKind_Undefined,
            data: HermesValueData { number: 0.0 },
        }
    }
}

unsafe extern "C" fn noop_finalizer(_user_data: *mut std::ffi::c_void) {}

unsafe fn register(rt: *mut HermesRt, name: &[u8], cb: HermesHostFunctionCallback) {
    unsafe {
        let name_pni = hermes__PropNameID__ForAscii(rt, name.as_ptr().cast(), name.len());
        assert!(!name_pni.is_null());
        let func = hermes__Function__CreateFromHostFunction(
            rt,
            name_pni,
            2,
            cb,
            ptr::null_mut(),
            Some(noop_finalizer),
        );
        assert!(!func.is_null());
        let global = hermes__Runtime__Global(rt);
        let func_val = HermesValue {
            kind: HermesValueKind_Object,
            data: HermesValueData { pointer: func },
        };
        assert!(hermes__Object__SetProperty__PropNameID(
            rt, global, name_pni, &func_val
        ));
        hermes__PropNameID__Release(name_pni);
        hermes__Object__Release(global);
        hermes__Function__Release(func);
    }
}

#[test]
fn host_function_add() {
    unsafe {
        let rt = hermes__Runtime__New();
        register(rt, b"add", add_callback);

        let result = eval(rt, b"add(1, 2)");
        assert!(!hermes__Runtime__HasPendingError(rt));
        assert_eq!(result.kind, HermesValueKind_Number);
        assert_eq!(result.data.number, 3.0);

        hermes__Runtime__Delete(rt);
    }
}

#[test]
fn host_function_error_is_a_js_exception() {
    unsafe {
        let rt = hermes__Runtime__New();
        register(rt, b"fail", failing_callback);

        // The error must be catchable from JS and must stop execution.
        let result = eval(
            rt,
            b"var after = 'no'; var caught = 'no'; \
              try { fail(); after = 'yes' } catch (e) { caught = String(e.message) } \
              caught + '/' + after",
        );
        assert!(!hermes__Runtime__HasPendingError(rt));
        assert_eq!(result.kind, HermesValueKind_String);
        let mut len = 0usize;
        let s = hermes__String__ToUtf8Alloc(rt, result.data.pointer, &mut len);
        let text = std::str::from_utf8(std::slice::from_raw_parts(s.cast::<u8>(), len)).unwrap();
        assert_eq!(text, "boom from native/no");
        hermes__Free(s.cast());
        let mut result = result;
        hermes__Value__Release(&mut result);

        // Uncaught, it surfaces as a pending error on the runtime.
        let _ = eval(rt, b"fail()");
        assert!(hermes__Runtime__HasPendingError(rt));
        let msg = hermes__Runtime__GetAndClearErrorMessage(rt, std::ptr::null_mut());
        assert_eq!(
            std::ffi::CStr::from_ptr(msg).to_str().unwrap(),
            "boom from native"
        );
        hermes__Free(msg.cast());
        let mut err = hermes__Runtime__GetAndClearError(rt);
        assert_eq!(err.kind, HermesValueKind_Object);
        hermes__Value__Release(&mut err);

        hermes__Runtime__Delete(rt);
    }
}

#[test]
fn array_access() {
    unsafe {
        let rt = hermes__Runtime__New();

        let result = eval(rt, b"[1, 'hello', true, null]");
        assert_eq!(result.kind, HermesValueKind_Object);
        let obj = result.data.pointer;

        assert!(hermes__Object__IsArray(rt, obj));

        let mut size = 0usize;
        assert!(hermes__Array__Size(rt, obj, &mut size));
        assert_eq!(size, 4);

        let v0 = hermes__Array__GetValueAtIndex(rt, obj, 0);
        assert_eq!(v0.kind, HermesValueKind_Number);
        assert_eq!(v0.data.number, 1.0);

        let mut v1 = hermes__Array__GetValueAtIndex(rt, obj, 1);
        assert_eq!(v1.kind, HermesValueKind_String);

        let v2 = hermes__Array__GetValueAtIndex(rt, obj, 2);
        assert_eq!(v2.kind, HermesValueKind_Boolean);
        assert!(v2.data.boolean);

        let v3 = hermes__Array__GetValueAtIndex(rt, obj, 3);
        assert_eq!(v3.kind, HermesValueKind_Null);

        hermes__Value__Release(&mut v1);
        hermes__Object__Release(obj);
        hermes__Runtime__Delete(rt);
    }
}

#[test]
fn guarded_getters_return_null_for_plain_objects() {
    unsafe {
        let rt = hermes__Runtime__New();
        let result = eval(rt, b"({})");
        let obj = result.data.pointer;
        assert!(hermes__Object__GetHostObject(rt, obj).is_null());
        assert!(hermes__Object__GetNativeState(rt, obj).is_null());
        assert!(!hermes__Runtime__HasPendingError(rt));
        hermes__Object__Release(obj);
        hermes__Runtime__Delete(rt);
    }
}

#[test]
fn failing_predicates_report_errors() {
    unsafe {
        let rt = hermes__Runtime__New();
        let result = eval(rt, b"new Proxy({}, { has() { throw new Error('trap') } })");
        let proxy = result.data.pointer;
        let key = hermes__String__CreateFromUtf8(rt, b"k".as_ptr(), 1);
        let mut out = true;
        assert!(!hermes__Object__HasProperty__String(
            rt, proxy, key, &mut out
        ));
        assert!(hermes__Runtime__HasPendingError(rt));
        let msg = hermes__Runtime__GetAndClearErrorMessage(rt, std::ptr::null_mut());
        assert_eq!(std::ffi::CStr::from_ptr(msg).to_str().unwrap(), "trap");
        hermes__Free(msg.cast());
        let mut err = hermes__Runtime__GetAndClearError(rt);
        hermes__Value__Release(&mut err);
        hermes__String__Release(key);
        hermes__Object__Release(proxy);
        hermes__Runtime__Delete(rt);
    }
}
