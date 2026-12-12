use std::any::Any;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::ptr::NonNull;
use std::rc::Rc;

use libhermes_sys::*;

use crate::convert::into_js_checked;
use crate::error::{Error, Result, check_error};
use crate::propnameid::PropNameId;
use crate::value::{Value, impl_handle};
use crate::{Array, IntoJs, Runtime, expect_handle, handle_result, same_runtime};

/// A JavaScript object handle.
pub struct Object<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

/// A Rust object exposed to JavaScript with custom property semantics.
///
/// Implement this trait and pass the value to [`Object::from_host_object`].
/// Errors returned from the methods are thrown into JavaScript. Methods take
/// `&self`; use interior mutability (`RefCell`) for mutable state.
pub trait HostObject: Any {
    /// Called for property reads (`obj.name`, `obj[name]`).
    fn get<'a>(&self, rt: &'a Runtime, name: &PropNameId<'a>) -> Result<Value<'a>>;

    /// Called for property writes. The default throws a `TypeError`, matching
    /// JSI's default host object behavior.
    fn set<'a>(&self, _rt: &'a Runtime, name: &PropNameId<'a>, _value: &Value<'a>) -> Result<()> {
        Err(Error::js_named(
            "TypeError",
            format!(
                "Cannot assign to property '{}' of a host object",
                name.to_rust_string().unwrap_or_default()
            ),
        ))
    }

    /// Called for enumeration (`Object.keys`, `for...in`). Defaults to none.
    fn property_names<'a>(&self, _rt: &'a Runtime) -> Result<Vec<PropNameId<'a>>> {
        Ok(Vec::new())
    }
}

type BoxedHost = Box<dyn HostObject>;

unsafe extern "C" fn host_get_trampoline(
    rt: *mut HermesRt,
    name: *const c_void,
    user_data: *mut c_void,
) -> HermesValue {
    let host = unsafe { &**(user_data as *const BoxedHost) };
    let rt_ref = unsafe { Runtime::borrow_raw(rt) };
    let name = ManuallyDrop::new(PropNameId {
        pv: name as *mut c_void,
        rt: &rt_ref,
    });
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| host.get(&rt_ref, &name))) {
        Ok(Ok(v)) => match same_runtime(&rt_ref, v.rt) {
            Ok(()) => v.into_raw(),
            // Release a value of another runtime there and report the error.
            Err(e) => {
                drop(v);
                unsafe { crate::__private::throw_error(rt, &e) }
            }
        },
        Ok(Err(e)) => unsafe { crate::__private::throw_error(rt, &e) },
        Err(p) => unsafe { crate::__private::throw_panic(rt, p) },
    }
}

unsafe extern "C" fn host_set_trampoline(
    rt: *mut HermesRt,
    name: *const c_void,
    value: *const HermesValue,
    user_data: *mut c_void,
) {
    let host = unsafe { &**(user_data as *const BoxedHost) };
    let rt_ref = unsafe { Runtime::borrow_raw(rt) };
    let name = ManuallyDrop::new(PropNameId {
        pv: name as *mut c_void,
        rt: &rt_ref,
    });
    let value = ManuallyDrop::new(Value {
        raw: unsafe { *value },
        rt: &rt_ref,
    });
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        host.set(&rt_ref, &name, &value)
    })) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => unsafe {
            crate::__private::throw_error(rt, &e);
        },
        Err(p) => unsafe {
            crate::__private::throw_panic(rt, p);
        },
    }
}

unsafe extern "C" fn host_names_trampoline(
    rt: *mut HermesRt,
    out_count: *mut usize,
    user_data: *mut c_void,
) -> *mut *mut c_void {
    let host = unsafe { &**(user_data as *const BoxedHost) };
    let rt_ref = unsafe { Runtime::borrow_raw(rt) };
    unsafe { *out_count = 0 };
    let names = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        host.property_names(&rt_ref)
    })) {
        Ok(Ok(names)) => names,
        Ok(Err(e)) => {
            unsafe { crate::__private::throw_error(rt, &e) };
            return std::ptr::null_mut();
        }
        Err(p) => {
            unsafe { crate::__private::throw_panic(rt, p) };
            return std::ptr::null_mut();
        }
    };
    if let Some(err) = names.iter().find_map(|n| same_runtime(&rt_ref, n.rt).err()) {
        // Release every name on its own runtime before reporting.
        drop(names);
        unsafe { crate::__private::throw_error(rt, &err) };
        return std::ptr::null_mut();
    }
    if names.is_empty() {
        return std::ptr::null_mut();
    }
    let array = unsafe { hermes__Alloc(names.len() * std::mem::size_of::<*mut c_void>()) }
        as *mut *mut c_void;
    if array.is_null() {
        unsafe { crate::__private::throw_error(rt, &Error::RuntimeError("out of memory".into())) };
        return std::ptr::null_mut();
    }
    let count = names.len();
    for (i, name) in names.into_iter().enumerate() {
        unsafe { *array.add(i) = name.into_raw() };
    }
    unsafe { *out_count = count };
    array
}

unsafe extern "C" fn host_finalizer(user_data: *mut c_void) {
    // May run on the collector's thread; the host object need not be `Send`.
    unsafe { crate::deferred::release::<BoxedHost>(user_data) };
}

// -- typed native state -------------------------------------------------------

type TypedState = Rc<dyn Any>;

unsafe extern "C" fn typed_state_finalizer(data: *mut c_void) {
    // May run on the collector's thread; the state is not `Send`.
    unsafe { crate::deferred::release::<TypedState>(data) };
}

impl<'rt> Object<'rt> {
    /// Create a new empty JS object.
    ///
    /// # Panics
    /// Only if the engine cannot allocate the object.
    pub fn new(rt: &'rt Runtime) -> Self {
        let pv = unsafe { hermes__Object__New(rt.raw) };
        Object {
            pv: expect_handle(rt, pv, "Object::new"),
            rt,
        }
    }

    fn with_key<R>(&self, key: &str, f: impl FnOnce(*mut c_void) -> R) -> Result<R> {
        let key_pv =
            unsafe { hermes__String__CreateFromUtf8(self.rt.raw, key.as_ptr(), key.len()) };
        let key_pv = handle_result(self.rt, key_pv, "create property key")?;
        let out = f(key_pv);
        unsafe { hermes__String__Release(key_pv) };
        Ok(out)
    }

    // -- property access (string keys) -----------------------------------------

    /// Get a property by name.
    pub fn get(&self, key: &str) -> Result<Value<'rt>> {
        let raw = self.with_key(key, |k| unsafe {
            hermes__Object__GetProperty__String(self.rt.raw, self.pv, k)
        })?;
        check_error(self.rt.raw)?;
        Ok(unsafe { Value::from_raw(self.rt, raw) })
    }

    /// Set a property by name. Accepts anything convertible with [`IntoJs`].
    pub fn set(&self, key: &str, val: impl IntoJs<'rt>) -> Result<()> {
        let v = into_js_checked(self.rt, val)?;
        let ok = self.with_key(key, |k| unsafe {
            hermes__Object__SetProperty__String(self.rt.raw, self.pv, k, &v.raw)
        })?;
        crate::error::check_ok(self.rt.raw, ok, "set")?;
        Ok(())
    }

    /// Check whether a property exists (JS `key in obj`).
    pub fn has(&self, key: &str) -> Result<bool> {
        let mut out = false;
        let ok = self.with_key(key, |k| unsafe {
            hermes__Object__HasProperty__String(self.rt.raw, self.pv, k, &mut out)
        })?;
        crate::error::check_ok(self.rt.raw, ok, "has")?;
        Ok(out)
    }

    /// Delete a property by name.
    pub fn delete(&self, key: &str) -> Result<()> {
        let ok = self.with_key(key, |k| unsafe {
            hermes__Object__DeleteProperty__String(self.rt.raw, self.pv, k)
        })?;
        crate::error::check_ok(self.rt.raw, ok, "delete")?;
        Ok(())
    }

    // -- property access (PropNameID keys) ------------------------------------

    /// Get a property using a [`PropNameId`] key.
    pub fn get_with_propname(&self, key: &PropNameId<'rt>) -> Result<Value<'rt>> {
        same_runtime(self.rt, key.rt)?;
        let raw = unsafe { hermes__Object__GetProperty__PropNameID(self.rt.raw, self.pv, key.pv) };
        check_error(self.rt.raw)?;
        Ok(unsafe { Value::from_raw(self.rt, raw) })
    }

    /// Set a property using a [`PropNameId`] key.
    pub fn set_with_propname(&self, key: &PropNameId<'rt>, val: impl IntoJs<'rt>) -> Result<()> {
        same_runtime(self.rt, key.rt)?;
        let v = into_js_checked(self.rt, val)?;
        let ok = unsafe {
            hermes__Object__SetProperty__PropNameID(self.rt.raw, self.pv, key.pv, &v.raw)
        };
        crate::error::check_ok(self.rt.raw, ok, "set_with_propname")?;
        Ok(())
    }

    /// Check whether a property exists using a [`PropNameId`] key.
    pub fn has_with_propname(&self, key: &PropNameId<'rt>) -> Result<bool> {
        same_runtime(self.rt, key.rt)?;
        let mut out = false;
        let ok = unsafe {
            hermes__Object__HasProperty__PropNameID(self.rt.raw, self.pv, key.pv, &mut out)
        };
        crate::error::check_ok(self.rt.raw, ok, "has_with_propname")?;
        Ok(out)
    }

    /// Delete a property using a [`PropNameId`] key.
    pub fn delete_with_propname(&self, key: &PropNameId<'rt>) -> Result<()> {
        same_runtime(self.rt, key.rt)?;
        let ok =
            unsafe { hermes__Object__DeleteProperty__PropNameID(self.rt.raw, self.pv, key.pv) };
        crate::error::check_ok(self.rt.raw, ok, "delete_with_propname")?;
        Ok(())
    }

    // -- computed property access (Value key) ----------------------------------

    /// Get a property using a [`Value`] key (computed property access).
    pub fn get_with_value(&self, key: &Value<'rt>) -> Result<Value<'rt>> {
        same_runtime(self.rt, key.rt)?;
        let raw = unsafe { hermes__Object__GetProperty__Value(self.rt.raw, self.pv, &key.raw) };
        check_error(self.rt.raw)?;
        Ok(unsafe { Value::from_raw(self.rt, raw) })
    }

    /// Set a property using a [`Value`] key (computed property access).
    pub fn set_with_value(&self, key: &Value<'rt>, val: impl IntoJs<'rt>) -> Result<()> {
        same_runtime(self.rt, key.rt)?;
        let v = into_js_checked(self.rt, val)?;
        let ok =
            unsafe { hermes__Object__SetProperty__Value(self.rt.raw, self.pv, &key.raw, &v.raw) };
        crate::error::check_ok(self.rt.raw, ok, "set_with_value")?;
        Ok(())
    }

    /// Check whether a property exists using a [`Value`] key.
    pub fn has_with_value(&self, key: &Value<'rt>) -> Result<bool> {
        same_runtime(self.rt, key.rt)?;
        let mut out = false;
        let ok =
            unsafe { hermes__Object__HasProperty__Value(self.rt.raw, self.pv, &key.raw, &mut out) };
        crate::error::check_ok(self.rt.raw, ok, "has_with_value")?;
        Ok(out)
    }

    /// Delete a property using a [`Value`] key (computed property access).
    pub fn delete_with_value(&self, key: &Value<'rt>) -> Result<()> {
        same_runtime(self.rt, key.rt)?;
        let ok = unsafe { hermes__Object__DeleteProperty__Value(self.rt.raw, self.pv, &key.raw) };
        crate::error::check_ok(self.rt.raw, ok, "delete_with_value")?;
        Ok(())
    }

    /// Get all enumerable string-keyed property names as an [`Array`],
    /// including those inherited from the prototype chain (the names a
    /// `for...in` loop visits).
    ///
    /// Use [`keys`](Self::keys) for the object's own properties only.
    pub fn property_names(&self) -> Result<Array<'rt>> {
        let pv = unsafe { hermes__Object__GetPropertyNames(self.rt.raw, self.pv) };
        Ok(Array {
            pv: handle_result(self.rt, pv, "property_names")?,
            rt: self.rt,
        })
    }

    /// Get the object's own enumerable string-keyed property names as an
    /// [`Array`] of strings, like `Object.keys`.
    ///
    /// Unlike [`property_names`](Self::property_names), inherited properties
    /// are not included. The engine's original `Object.keys` is used, so
    /// replacing the global from JavaScript does not affect this method. A
    /// `Proxy` still runs its `ownKeys` and `getOwnPropertyDescriptor` traps.
    pub fn keys(&self) -> Result<Array<'rt>> {
        let pv = unsafe { hermes__Object__GetOwnKeys(self.rt.raw, self.pv) };
        Ok(Array {
            pv: handle_result(self.rt, pv, "keys")?,
            rt: self.rt,
        })
    }

    // -- type checks -----------------------------------------------------------

    pub fn is_array(&self) -> bool {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__IsArray(self.rt.raw, self.pv)
        })
    }

    pub fn is_function(&self) -> bool {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__IsFunction(self.rt.raw, self.pv)
        })
    }

    pub fn is_array_buffer(&self) -> bool {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__IsArrayBuffer(self.rt.raw, self.pv)
        })
    }

    /// Check whether this object is a TypedArray (`Uint8Array`, `Int32Array`,
    /// `Float64Array`, ...).
    pub fn is_typed_array(&self) -> bool {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__IsTypedArray(self.rt.raw, self.pv)
        })
    }

    pub fn is_uint8_array(&self) -> bool {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__IsUint8Array(self.rt.raw, self.pv)
        })
    }

    /// Check if this object is a HostObject.
    pub fn is_host_object(&self) -> bool {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__IsHostObject(self.rt.raw, self.pv)
        })
    }

    /// JS `===` on object identity. Objects from different runtimes are never
    /// equal.
    pub fn strict_equals(&self, other: &Object<'rt>) -> bool {
        std::ptr::eq(self.rt.raw, other.rt.raw)
            && crate::error::clear_pending(self.rt.raw, unsafe {
                hermes__Object__StrictEquals(self.rt.raw, self.pv, other.pv)
            })
    }

    /// JS `obj instanceof func`. Fails if `func` is not callable.
    pub fn instance_of(&self, func: &Object<'rt>) -> Result<bool> {
        same_runtime(self.rt, func.rt)?;
        let mut out = false;
        let ok = unsafe { hermes__Object__InstanceOf(self.rt.raw, self.pv, func.pv, &mut out) };
        crate::error::check_ok(self.rt.raw, ok, "instance_of")?;
        Ok(out)
    }

    /// Hint to the GC about external memory associated with this object.
    pub fn set_external_memory_pressure(&self, amount: usize) -> Result<()> {
        let ok = unsafe { hermes__Object__SetExternalMemoryPressure(self.rt.raw, self.pv, amount) };
        crate::error::check_ok(self.rt.raw, ok, "set_external_memory_pressure")?;
        Ok(())
    }

    // -- native state ------------------------------------------------------------

    /// Check if this object has attached native state.
    pub fn has_native_state(&self) -> bool {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__HasNativeState(self.rt.raw, self.pv)
        })
    }

    /// Attach a Rust value to this object. It is dropped when the object is
    /// garbage collected, or, if the state is replaced, at the next GC.
    ///
    /// The value is always dropped on the runtime's thread, so it does not
    /// have to be `Send`. When the collector frees the object on its
    /// background thread, the drop is put off until this thread next
    /// evaluates code, drains microtasks, calls
    /// [`Runtime::collect_garbage`], creates another native state, host
    /// object or closure, or drops the runtime.
    pub fn set_native_state<T: 'static>(&self, state: T) -> Result<()> {
        let state: TypedState = Rc::new(state);
        let ok = unsafe {
            hermes__Object__SetNativeState(
                self.rt.raw,
                self.pv,
                crate::deferred::into_raw(self.rt.raw, state),
                typed_state_finalizer,
            )
        };
        crate::error::check_ok(self.rt.raw, ok, "set_native_state")?;
        Ok(())
    }

    /// Get the Rust value attached with [`set_native_state`](Self::set_native_state),
    /// if it exists and has type `T`.
    pub fn native_state<T: 'static>(&self) -> Option<Rc<T>> {
        let data = crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__GetNativeStateIf(self.rt.raw, self.pv, typed_state_finalizer)
        });
        if data.is_null() {
            return None;
        }
        let state = unsafe { &*(data as *const TypedState) };
        state.clone().downcast::<T>().ok()
    }

    /// Attach raw native state with a custom finalizer.
    ///
    /// # Safety
    /// `data` must remain valid until `finalizer` is called. The garbage
    /// collector may call `finalizer` from its background thread, so it must
    /// be safe to run there, must not unwind and must not use the runtime.
    pub unsafe fn set_native_state_raw(
        &self,
        data: *mut c_void,
        finalizer: HermesNativeStateFinalizer,
    ) -> Result<()> {
        let ok = unsafe { hermes__Object__SetNativeState(self.rt.raw, self.pv, data, finalizer) };
        crate::error::check_ok(self.rt.raw, ok, "set_native_state_raw")?;
        Ok(())
    }

    /// Get the raw native state pointer, or `None` if there is none.
    pub fn native_state_raw(&self) -> Option<NonNull<c_void>> {
        NonNull::new(crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__GetNativeState(self.rt.raw, self.pv)
        }))
    }

    // -- host objects ----------------------------------------------------------

    /// Create a JS object whose property access is implemented by `host`.
    ///
    /// `host` is dropped after the object is garbage collected, always on
    /// the runtime's thread (see [`set_native_state`](Self::set_native_state)
    /// for when exactly).
    pub fn from_host_object(rt: &'rt Runtime, host: impl HostObject) -> Result<Self> {
        let boxed: BoxedHost = Box::new(host);
        let user_data = crate::deferred::into_raw(rt.raw, boxed);
        let pv = unsafe {
            hermes__Object__CreateFromHostObject(
                rt.raw,
                host_get_trampoline,
                Some(host_set_trampoline),
                Some(host_names_trampoline),
                user_data,
                Some(host_finalizer),
            )
        };
        // The binding owns `user_data` from here on and runs the finalizer
        // exactly once, also when creation fails.
        Ok(Object {
            pv: handle_result(rt, pv, "from_host_object")?,
            rt,
        })
    }

    /// Borrow the [`HostObject`] behind this object, if it was created with
    /// [`from_host_object`](Self::from_host_object) and has type `T`.
    pub fn host_object<T: HostObject>(&self) -> Option<&T> {
        let data = crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__GetHostObjectIf(self.rt.raw, self.pv, host_get_trampoline)
        });
        if data.is_null() {
            return None;
        }
        let host: &dyn HostObject = unsafe { &**(data as *const BoxedHost) };
        (host as &dyn Any).downcast_ref::<T>()
    }

    /// Create a JS object backed by raw C callbacks.
    ///
    /// # Safety
    /// The callback function pointers and `user_data` must remain valid until
    /// `finalizer` is called. The garbage collector may call `finalizer` from
    /// its background thread, so it must be safe to run there, must not
    /// unwind and must not use the runtime.
    pub unsafe fn create_host_object(
        rt: &'rt Runtime,
        get_cb: HermesHostObjectGetCallback,
        set_cb: Option<HermesHostObjectSetCallback>,
        get_names_cb: Option<HermesHostObjectGetPropertyNamesCallback>,
        user_data: *mut c_void,
        finalizer: Option<HermesHostObjectFinalizer>,
    ) -> Result<Self> {
        let pv = unsafe {
            hermes__Object__CreateFromHostObject(
                rt.raw,
                get_cb,
                set_cb,
                get_names_cb,
                user_data,
                finalizer,
            )
        };
        Ok(Object {
            pv: handle_result(rt, pv, "create_host_object")?,
            rt,
        })
    }

    /// Get the opaque `user_data` of a host object created with
    /// [`create_host_object`](Self::create_host_object), or `None` if this is
    /// not such an object.
    pub fn host_object_data(&self) -> Option<NonNull<c_void>> {
        NonNull::new(crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__GetHostObject(self.rt.raw, self.pv)
        }))
    }

    // -- prototype operations --------------------------------------------------

    /// Create a new object with the given prototype.
    pub fn create_with_prototype(rt: &'rt Runtime, prototype: &Value<'rt>) -> Result<Self> {
        same_runtime(rt, prototype.rt)?;
        let pv = unsafe { hermes__Object__CreateWithPrototype(rt.raw, &prototype.raw) };
        Ok(Object {
            pv: handle_result(rt, pv, "create_with_prototype")?,
            rt,
        })
    }

    /// Set the prototype of this object.
    pub fn set_prototype(&self, prototype: &Value<'rt>) -> Result<()> {
        same_runtime(self.rt, prototype.rt)?;
        let ok = unsafe { hermes__Object__SetPrototype(self.rt.raw, self.pv, &prototype.raw) };
        crate::error::check_ok(self.rt.raw, ok, "set_prototype")?;
        Ok(())
    }

    /// Get the prototype of this object.
    pub fn get_prototype(&self) -> Result<Value<'rt>> {
        let raw = unsafe { hermes__Object__GetPrototype(self.rt.raw, self.pv) };
        check_error(self.rt.raw)?;
        Ok(unsafe { Value::from_raw(self.rt, raw) })
    }

    // -- unique ID (Hermes-specific) -------------------------------------------

    /// Get the unique ID for this object (Hermes-specific).
    pub fn unique_id(&self) -> u64 {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__GetUniqueID(self.rt.raw, self.pv)
        })
    }
}

impl_handle!(
    Object,
    "object",
    HermesValueKind_Object,
    hermes__Object__Release,
    into_object
);

impl std::fmt::Debug for Object<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Object({:?})", self.pv)
    }
}
