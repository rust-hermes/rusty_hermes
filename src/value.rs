use libhermes_sys::*;

use crate::error::{Error, Result, check_error};
use crate::{
    Array, ArrayBuffer, BigInt, Function, JsString, Object, Runtime, Symbol, TypedArray, Uint8Array,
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
        Self::primitive(
            rt,
            HermesValueKind_Undefined,
            HermesValueData { number: 0.0 },
        )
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

    /// Clone a borrowed raw `HermesValue` and wrap it as an owned `Value`.
    ///
    /// # Safety
    /// `raw` must belong to `rt` and be valid for the duration of the call.
    pub unsafe fn from_raw_clone(rt: &'rt Runtime, raw: &HermesValue) -> Result<Self> {
        if is_pointer_kind(raw.kind) {
            let cloned = unsafe { hermes__Value__Clone(rt.raw, raw) };
            check_error(rt.raw)?;
            Ok(Value { raw: cloned, rt })
        } else {
            Ok(Value { raw: *raw, rt })
        }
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

    fn take_pointer(self) -> (*mut std::ffi::c_void, &'rt Runtime) {
        let this = std::mem::ManuallyDrop::new(self);
        (unsafe { this.raw.data.pointer }, this.rt)
    }

    fn type_error(&self, expected: &'static str) -> Error {
        Error::TypeError {
            expected,
            got: self.kind().name(),
        }
    }

    /// Convert to [`JsString`], consuming `self`. Returns `Err` if the value is
    /// not a string.
    pub fn into_string(self) -> Result<JsString<'rt>> {
        if !self.is_string() {
            return Err(self.type_error("string"));
        }
        let (pv, rt) = self.take_pointer();
        Ok(JsString { pv, rt })
    }

    /// Convert to [`Object`], consuming `self`.
    pub fn into_object(self) -> Result<Object<'rt>> {
        if !self.is_object() {
            return Err(self.type_error("object"));
        }
        let (pv, rt) = self.take_pointer();
        Ok(Object { pv, rt })
    }

    /// Convert to [`Function`], consuming `self`.
    /// Checks that the value is an object **and** is callable.
    pub fn into_function(self) -> Result<Function<'rt>> {
        if !self.is_object() {
            return Err(self.type_error("function"));
        }
        let ptr = unsafe { self.raw.data.pointer };
        if !unsafe { hermes__Object__IsFunction(self.rt.raw, ptr) } {
            return Err(Error::TypeError {
                expected: "function",
                got: "object",
            });
        }
        let (pv, rt) = self.take_pointer();
        Ok(Function { pv, rt })
    }

    /// Convert to [`Array`], consuming `self`.
    pub fn into_array(self) -> Result<Array<'rt>> {
        if !self.is_object() {
            return Err(self.type_error("array"));
        }
        let ptr = unsafe { self.raw.data.pointer };
        if !unsafe { hermes__Object__IsArray(self.rt.raw, ptr) } {
            return Err(Error::TypeError {
                expected: "array",
                got: "object",
            });
        }
        let (pv, rt) = self.take_pointer();
        Ok(Array { pv, rt })
    }

    /// Convert to [`Symbol`], consuming `self`.
    pub fn into_symbol(self) -> Result<Symbol<'rt>> {
        if !self.is_symbol() {
            return Err(self.type_error("symbol"));
        }
        let (pv, rt) = self.take_pointer();
        Ok(Symbol { pv, rt })
    }

    /// Convert to [`BigInt`], consuming `self`.
    pub fn into_bigint(self) -> Result<BigInt<'rt>> {
        if !self.is_bigint() {
            return Err(self.type_error("bigint"));
        }
        let (pv, rt) = self.take_pointer();
        Ok(BigInt { pv, rt })
    }

    /// Convert to [`ArrayBuffer`], consuming `self`.
    pub fn into_array_buffer(self) -> Result<ArrayBuffer<'rt>> {
        if !self.is_object() {
            return Err(self.type_error("arraybuffer"));
        }
        let ptr = unsafe { self.raw.data.pointer };
        if !unsafe { hermes__Object__IsArrayBuffer(self.rt.raw, ptr) } {
            return Err(Error::TypeError {
                expected: "arraybuffer",
                got: "object",
            });
        }
        let (pv, rt) = self.take_pointer();
        Ok(ArrayBuffer { pv, rt })
    }

    /// Convert to [`TypedArray`], consuming `self`.
    pub fn into_typed_array(self) -> Result<TypedArray<'rt>> {
        if !self.is_object() {
            return Err(self.type_error("typedarray"));
        }
        let ptr = unsafe { self.raw.data.pointer };
        if !unsafe { hermes__Object__IsTypedArray(self.rt.raw, ptr) } {
            return Err(Error::TypeError {
                expected: "typedarray",
                got: "object",
            });
        }
        let (pv, rt) = self.take_pointer();
        Ok(TypedArray { pv, rt })
    }

    /// Convert to [`Uint8Array`], consuming `self`.
    pub fn into_uint8_array(self) -> Result<Uint8Array<'rt>> {
        if !self.is_object() {
            return Err(self.type_error("uint8array"));
        }
        let ptr = unsafe { self.raw.data.pointer };
        if !unsafe { hermes__Object__IsUint8Array(self.rt.raw, ptr) } {
            return Err(Error::TypeError {
                expected: "uint8array",
                got: "object",
            });
        }
        let (pv, rt) = self.take_pointer();
        Ok(Uint8Array { pv, rt })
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
    pub fn duplicate(&self) -> Value<'rt> {
        if is_pointer_kind(self.raw.kind) {
            let raw = unsafe { hermes__Value__Clone(self.rt.raw, &self.raw) };
            if let Err(e) = check_error(self.rt.raw) {
                panic!("rusty_hermes: failed to clone a JS value handle: {e}");
            }
            Value { raw, rt: self.rt }
        } else {
            Value {
                raw: self.raw,
                rt: self.rt,
            }
        }
    }

    /// Consume this `Value` and return the underlying `HermesValue` without
    /// running the destructor. The caller takes ownership of any pointer value.
    pub fn into_raw(self) -> HermesValue {
        let this = std::mem::ManuallyDrop::new(self);
        this.raw
    }

    // -- comparison ------------------------------------------------------------

    /// JS `===`. Values from different runtimes are never equal.
    pub fn strict_equals(&self, other: &Value<'rt>) -> bool {
        if self.raw.kind != other.raw.kind {
            return false;
        }
        match self.raw.kind {
            HermesValueKind_Undefined | HermesValueKind_Null => true,
            HermesValueKind_Boolean => self.as_bool() == other.as_bool(),
            HermesValueKind_Number => self.as_number() == other.as_number(),
            _ => {
                if !std::ptr::eq(self.rt.raw, other.rt.raw) {
                    return false;
                }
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

/// Clone a pointer handle of the given kind, panicking on out-of-memory.
pub(crate) fn clone_pv(
    rt: &Runtime,
    kind: i32,
    pv: *mut std::ffi::c_void,
) -> *mut std::ffi::c_void {
    let raw = HermesValue {
        kind,
        data: HermesValueData { pointer: pv },
    };
    let cloned = unsafe { hermes__Value__Clone(rt.raw, &raw) };
    if let Err(e) = check_error(rt.raw) {
        panic!("rusty_hermes: failed to clone a JS handle: {e}");
    }
    unsafe { cloned.data.pointer }
}
