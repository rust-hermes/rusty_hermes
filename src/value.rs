use std::ffi::c_void;

use libhermes_sys::*;
use std::mem::MaybeUninit;

use crate::error::{Error, Result, check_error};
use crate::{
    Array, ArrayBuffer, BigInt, Function, JsString, Object, Runtime, Symbol, TypedArray, Uint8Array,
};

/// The raw `undefined` value.
pub(crate) const UNDEFINED: HermesValue = HermesValue {
    kind: HermesValueKind_Undefined,
    data: HermesValueData { number: 0.0 },
};

/// Kind tag for a [`Value`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Undefined,
    Null,
    Boolean,
    Number,
    Symbol,
    BigInt,
    String,
    Object,
}

impl ValueKind {
    pub(crate) fn from_raw(kind: i32) -> Self {
        match kind {
            HermesValueKind_Null => ValueKind::Null,
            HermesValueKind_Boolean => ValueKind::Boolean,
            HermesValueKind_Number => ValueKind::Number,
            HermesValueKind_Symbol => ValueKind::Symbol,
            HermesValueKind_BigInt => ValueKind::BigInt,
            HermesValueKind_String => ValueKind::String,
            HermesValueKind_Object => ValueKind::Object,
            _ => ValueKind::Undefined,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ValueKind::Undefined => "undefined",
            ValueKind::Null => "null",
            ValueKind::Boolean => "boolean",
            ValueKind::Number => "number",
            ValueKind::Symbol => "symbol",
            ValueKind::BigInt => "bigint",
            ValueKind::String => "string",
            ValueKind::Object => "object",
        }
    }
}

/// Returns `true` if the given raw kind tag represents a pointer type that
/// needs to be explicitly released (String, Object, Symbol, BigInt).
pub(crate) fn is_pointer_kind(kind: i32) -> bool {
    matches!(
        kind,
        HermesValueKind_String
            | HermesValueKind_Object
            | HermesValueKind_Symbol
            | HermesValueKind_BigInt
    )
}

/// A JavaScript value handle tied to the lifetime of a [`Runtime`].
///
/// Owns the underlying `HermesValue`. Pointer-typed values (string, object,
/// symbol, bigint) are released on drop. Every value, including primitives,
/// knows its runtime, so it can never be used against the wrong engine.
pub struct Value<'rt> {
    pub(crate) raw: HermesValue,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> Value<'rt> {
    // -- constructors for primitives ------------------------------------------

    fn primitive(rt: &'rt Runtime, kind: i32, data: HermesValueData) -> Self {
        Value {
            raw: HermesValue { kind, data },
            rt,
        }
    }

    /// Create an `undefined` value.
    pub fn undefined(rt: &'rt Runtime) -> Self {
        Value { raw: UNDEFINED, rt }
    }

    /// Create a `null` value.
    pub fn null(rt: &'rt Runtime) -> Self {
        Self::primitive(rt, HermesValueKind_Null, HermesValueData { number: 0.0 })
    }

    /// Create a boolean value.
    pub fn from_bool(rt: &'rt Runtime, v: bool) -> Self {
        Self::primitive(rt, HermesValueKind_Boolean, HermesValueData { boolean: v })
    }

    /// Create a number value.
    pub fn from_number(rt: &'rt Runtime, v: f64) -> Self {
        Self::primitive(rt, HermesValueKind_Number, HermesValueData { number: v })
    }

    // -- from raw FFI result ---------------------------------------------------

    /// Wrap an owned raw `HermesValue` returned from the FFI layer.
    ///
    /// # Safety
    /// `raw` must be an owned value produced by `rt`.
    pub unsafe fn from_raw(rt: &'rt Runtime, raw: HermesValue) -> Self {
        Value { raw, rt }
    }

    /// The runtime this value belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    // -- kind checks -----------------------------------------------------------

    pub fn kind(&self) -> ValueKind {
        ValueKind::from_raw(self.raw.kind)
    }

    pub fn is_undefined(&self) -> bool {
        self.raw.kind == HermesValueKind_Undefined
    }
    pub fn is_null(&self) -> bool {
        self.raw.kind == HermesValueKind_Null
    }
    pub fn is_boolean(&self) -> bool {
        self.raw.kind == HermesValueKind_Boolean
    }
    pub fn is_number(&self) -> bool {
        self.raw.kind == HermesValueKind_Number
    }
    pub fn is_symbol(&self) -> bool {
        self.raw.kind == HermesValueKind_Symbol
    }
    pub fn is_bigint(&self) -> bool {
        self.raw.kind == HermesValueKind_BigInt
    }
    pub fn is_string(&self) -> bool {
        self.raw.kind == HermesValueKind_String
    }
    pub fn is_object(&self) -> bool {
        self.raw.kind == HermesValueKind_Object
    }

    /// Check whether this value is a number with no fractional part, the same
    /// as JS `Number.isInteger(value)`.
    pub fn is_integer(&self) -> bool {
        unsafe { hermes__Value__IsInteger(&self.raw) }
    }

    // -- primitive extraction --------------------------------------------------

    pub fn as_bool(&self) -> Option<bool> {
        if self.is_boolean() {
            Some(unsafe { self.raw.data.boolean })
        } else {
            None
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        if self.is_number() {
            Some(unsafe { self.raw.data.number })
        } else {
            None
        }
    }

    // -- consuming conversions to typed wrappers --------------------------------

    fn take_pointer(self) -> (*mut c_void, &'rt Runtime) {
        let this = std::mem::ManuallyDrop::new(self);
        (unsafe { this.raw.data.pointer }, this.rt)
    }

    fn type_error(&self, expected: &'static str) -> Error {
        Error::TypeError {
            expected,
            got: self.kind().name(),
        }
    }

    /// Consume `self` as a handle of the pointer kind `kind`.
    fn into_handle<T>(
        self,
        kind: i32,
        expected: &'static str,
        make: fn(*mut c_void, &'rt Runtime) -> T,
    ) -> Result<T> {
        if self.raw.kind != kind {
            return Err(self.type_error(expected));
        }
        let (pv, rt) = self.take_pointer();
        Ok(make(pv, rt))
    }

    /// Consume `self` as an object handle for which the engine predicate `is`
    /// holds.
    fn into_object_handle<T>(
        self,
        expected: &'static str,
        is: unsafe extern "C" fn(*mut HermesRt, *const c_void) -> bool,
        make: fn(*mut c_void, &'rt Runtime) -> T,
    ) -> Result<T> {
        if !self.is_object()
            || !crate::error::clear_pending(self.rt.raw, unsafe {
                is(self.rt.raw, self.raw.data.pointer)
            })
        {
            return Err(self.type_error(expected));
        }
        let (pv, rt) = self.take_pointer();
        Ok(make(pv, rt))
    }

    /// Convert to [`JsString`], consuming `self`. Returns `Err` if the value is
    /// not a string.
    pub fn into_string(self) -> Result<JsString<'rt>> {
        self.into_handle(HermesValueKind_String, "string", |pv, rt| JsString {
            pv,
            rt,
        })
    }

    /// Convert to [`Object`], consuming `self`.
    pub fn into_object(self) -> Result<Object<'rt>> {
        self.into_handle(HermesValueKind_Object, "object", |pv, rt| Object { pv, rt })
    }

    /// Convert to [`Function`], consuming `self`.
    /// Checks that the value is an object **and** is callable.
    pub fn into_function(self) -> Result<Function<'rt>> {
        self.into_object_handle("function", hermes__Object__IsFunction, |pv, rt| Function {
            pv,
            rt,
        })
    }

    /// Convert to [`Array`], consuming `self`.
    pub fn into_array(self) -> Result<Array<'rt>> {
        self.into_object_handle("array", hermes__Object__IsArray, |pv, rt| Array { pv, rt })
    }

    /// Convert to [`Symbol`], consuming `self`.
    pub fn into_symbol(self) -> Result<Symbol<'rt>> {
        self.into_handle(HermesValueKind_Symbol, "symbol", |pv, rt| Symbol { pv, rt })
    }

    /// Convert to [`BigInt`], consuming `self`.
    pub fn into_bigint(self) -> Result<BigInt<'rt>> {
        self.into_handle(HermesValueKind_BigInt, "bigint", |pv, rt| BigInt { pv, rt })
    }

    /// Convert to [`ArrayBuffer`], consuming `self`.
    pub fn into_array_buffer(self) -> Result<ArrayBuffer<'rt>> {
        self.into_object_handle("arraybuffer", hermes__Object__IsArrayBuffer, |pv, rt| {
            ArrayBuffer { pv, rt }
        })
    }

    /// Convert to [`TypedArray`], consuming `self`.
    pub fn into_typed_array(self) -> Result<TypedArray<'rt>> {
        self.into_object_handle("typedarray", hermes__Object__IsTypedArray, |pv, rt| {
            TypedArray { pv, rt }
        })
    }

    /// Convert to [`Uint8Array`], consuming `self`.
    pub fn into_uint8_array(self) -> Result<Uint8Array<'rt>> {
        self.into_object_handle("uint8array", hermes__Object__IsUint8Array, |pv, rt| {
            Uint8Array(TypedArray { pv, rt })
        })
    }

    // -- conversion to string --------------------------------------------------

    /// Convert any value to a JS string (JS `String(value)` semantics).
    pub fn to_js_string(&self) -> Result<JsString<'rt>> {
        let pv = unsafe { hermes__Value__ToString(self.rt.raw, &self.raw) };
        check_error(self.rt.raw)?;
        Ok(JsString { pv, rt: self.rt })
    }

    /// Convert any value to a Rust `String` (JS `String(value)` semantics).
    pub fn to_rust_string(&self) -> Result<String> {
        self.to_js_string()?.to_rust_string()
    }

    /// Create a second handle to the same value. Pointer types get a new
    /// engine handle; primitives are copied inline.
    ///
    /// Fails only if the engine cannot allocate the handle.
    pub fn duplicate(&self) -> Result<Value<'rt>> {
        if is_pointer_kind(self.raw.kind) {
            let raw = unsafe { hermes__Value__Clone(self.rt.raw, &self.raw) };
            check_error(self.rt.raw)?;
            Ok(Value { raw, rt: self.rt })
        } else {
            Ok(Value {
                raw: self.raw,
                rt: self.rt,
            })
        }
    }

    /// Consume this `Value` and return the underlying `HermesValue` without
    /// running the destructor. The caller takes ownership of any pointer value.
    pub fn into_raw(self) -> HermesValue {
        let this = std::mem::ManuallyDrop::new(self);
        this.raw
    }

    // -- comparison ------------------------------------------------------------

    /// JS `===`. Values from different runtimes are never equal, primitives
    /// included.
    pub fn strict_equals(&self, other: &Value<'rt>) -> bool {
        if self.raw.kind != other.raw.kind || !std::ptr::eq(self.rt.raw, other.rt.raw) {
            return false;
        }
        match self.raw.kind {
            HermesValueKind_Undefined | HermesValueKind_Null => true,
            HermesValueKind_Boolean => self.as_bool() == other.as_bool(),
            HermesValueKind_Number => self.as_number() == other.as_number(),
            _ => {
                let eq = unsafe { hermes__Value__StrictEquals(self.rt.raw, &self.raw, &other.raw) };
                unsafe { crate::error::discard_pending_error(self.rt.raw) };
                eq
            }
        }
    }

    /// Get the unique ID for this value (Hermes-specific).
    /// Only meaningful for pointer types (string, object, symbol, bigint).
    pub fn unique_id(&self) -> u64 {
        let id = unsafe { hermes__Value__GetUniqueID(self.rt.raw, &self.raw) };
        unsafe { crate::error::discard_pending_error(self.rt.raw) };
        id
    }
}

impl Drop for Value<'_> {
    fn drop(&mut self) {
        if is_pointer_kind(self.raw.kind) {
            unsafe { hermes__Value__Release(&mut self.raw) };
        }
    }
}

impl std::fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind() {
            ValueKind::Undefined => write!(f, "Value(undefined)"),
            ValueKind::Null => write!(f, "Value(null)"),
            ValueKind::Boolean => write!(f, "Value({})", self.as_bool().unwrap()),
            ValueKind::Number => write!(f, "Value({})", self.as_number().unwrap()),
            ValueKind::String => write!(f, "Value(string)"),
            ValueKind::Object => write!(f, "Value(object)"),
            ValueKind::Symbol => write!(f, "Value(symbol)"),
            ValueKind::BigInt => write!(f, "Value(bigint)"),
        }
    }
}

/// Clone a pointer handle of the given kind.
pub(crate) fn clone_pv(rt: &Runtime, kind: i32, pv: *mut c_void) -> Result<*mut c_void> {
    let raw = HermesValue {
        kind,
        data: HermesValueData { pointer: pv },
    };
    let cloned = unsafe { hermes__Value__Clone(rt.raw, &raw) };
    check_error(rt.raw)?;
    Ok(unsafe { cloned.data.pointer })
}

/// Calls with up to this many arguments pass them without allocating.
const INLINE_ARGS: usize = 8;

/// The raw values of a call's arguments, inline for short lists.
pub(crate) enum RawArgs {
    /// The first `len` slots are initialized.
    Inline([MaybeUninit<HermesValue>; INLINE_ARGS], usize),
    Heap(Vec<HermesValue>),
}

impl std::ops::Deref for RawArgs {
    type Target = [HermesValue];

    fn deref(&self) -> &[HermesValue] {
        match self {
            // SAFETY: `raw_args` initialized the first `len` slots.
            RawArgs::Inline(buf, len) => unsafe {
                std::slice::from_raw_parts(buf.as_ptr().cast::<HermesValue>(), *len)
            },
            RawArgs::Heap(v) => v,
        }
    }
}

/// Borrow the raw values of `args`, checking that each belongs to `rt`.
pub(crate) fn raw_args(rt: &Runtime, args: &[Value<'_>]) -> Result<RawArgs> {
    for a in args {
        crate::same_runtime(rt, a.rt)?;
    }
    if args.len() <= INLINE_ARGS {
        // Only the slots in use are written.
        let mut buf = [const { MaybeUninit::uninit() }; INLINE_ARGS];
        for (slot, a) in buf.iter_mut().zip(args) {
            slot.write(a.raw);
        }
        Ok(RawArgs::Inline(buf, args.len()))
    } else {
        Ok(RawArgs::Heap(args.iter().map(|a| a.raw).collect()))
    }
}

/// Implement the surface shared by every pointer handle type: `runtime()`,
/// `duplicate()`, `strict_equals()`, `unique_id()`, `Drop`, `Debug` and the
/// conversions to and from [`Value`].
///
/// `$what` is the noun used in the generated docs, `$kind` the raw value kind
/// the handle is wrapped as, `$release` the FFI release function and `$into`
/// the [`Value`] method that performs the checked conversion. `strict_equals`
/// and `unique_id` name the FFI functions behind the methods of the same
/// name. `debug = pointer` formats the handle as `Type(0x...)`; otherwise
/// `debug` is a `fn(&Self, &mut Formatter) -> fmt::Result` closure.
macro_rules! impl_handle {
    (
        $ty:ident, $what:literal, $kind:expr, $release:path, $into:ident,
        strict_equals = $eq:path,
        unique_id = $id:path,
        debug = $($debug:tt)+
    ) => {
        impl<'rt> $ty<'rt> {
            #[doc = concat!("The runtime this ", $what, " belongs to.")]
            pub fn runtime(&self) -> &'rt $crate::Runtime {
                self.rt
            }

            #[doc = concat!("Create a second handle to the same ", $what, ".")]
            ///
            /// Fails only if the engine cannot allocate the handle.
            pub fn duplicate(&self) -> $crate::Result<$ty<'rt>> {
                Ok($ty {
                    pv: $crate::value::clone_pv(self.rt, $kind, self.pv)?,
                    rt: self.rt,
                })
            }

            #[doc = concat!("JS `===` with another ", $what, ". Handles from different")]
            /// runtimes are never equal.
            pub fn strict_equals(&self, other: &$ty<'rt>) -> bool {
                ::std::ptr::eq(self.rt.raw, other.rt.raw)
                    && $crate::error::clear_pending(self.rt.raw, unsafe {
                        $eq(self.rt.raw, self.pv, other.pv)
                    })
            }

            #[doc = concat!("Get the unique ID for this ", $what, " (Hermes-specific).")]
            pub fn unique_id(&self) -> u64 {
                $crate::error::clear_pending(self.rt.raw, unsafe { $id(self.rt.raw, self.pv) })
            }
        }

        impl Drop for $ty<'_> {
            fn drop(&mut self) {
                unsafe { $release(self.pv) }
            }
        }

        impl ::std::fmt::Debug for $ty<'_> {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                $crate::value::impl_handle!(@debug $ty, self, f, $($debug)+)
            }
        }

        impl<'rt> From<$ty<'rt>> for $crate::Value<'rt> {
            fn from(handle: $ty<'rt>) -> $crate::Value<'rt> {
                let handle = ::std::mem::ManuallyDrop::new(handle);
                $crate::Value {
                    raw: ::libhermes_sys::HermesValue {
                        kind: $kind,
                        data: ::libhermes_sys::HermesValueData { pointer: handle.pv },
                    },
                    rt: handle.rt,
                }
            }
        }

        impl<'rt> TryFrom<$crate::Value<'rt>> for $ty<'rt> {
            type Error = $crate::Error;
            fn try_from(value: $crate::Value<'rt>) -> $crate::Result<Self> {
                value.$into()
            }
        }
    };
    (@debug $ty:ident, $this:ident, $f:ident, pointer) => {
        write!($f, concat!(stringify!($ty), "({:?})"), $this.pv)
    };
    (@debug $ty:ident, $this:ident, $f:ident, $debug:expr) => {{
        let debug: fn(&$ty<'_>, &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result = $debug;
        debug($this, $f)
    }};
}
pub(crate) use impl_handle;
