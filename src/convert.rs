use crate::error::{Error, Result};
use crate::value::Value;
use crate::{
    Array, ArrayBuffer, BigInt, Function, JsString, Object, Runtime, Symbol, TypedArray, Uint8Array,
};

/// Convert a Rust value into a JS [`Value`].
pub trait IntoJs<'rt> {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>>;
}

/// Extract a Rust value from a JS [`Value`].
pub trait FromJs<'rt>: Sized {
    fn from_js(rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self>;
}

// -- IntoJs impls -------------------------------------------------------------

impl<'rt> IntoJs<'rt> for Value<'rt> {
    fn into_js(self, _rt: &'rt Runtime) -> Result<Value<'rt>> {
        Ok(self)
    }
}

impl<'rt> IntoJs<'rt> for &Value<'rt> {
    fn into_js(self, _rt: &'rt Runtime) -> Result<Value<'rt>> {
        self.duplicate()
    }
}

/// Convert `val` for use on `rt`, rejecting values that belong to another
/// runtime.
pub(crate) fn into_js_checked<'rt>(rt: &'rt Runtime, val: impl IntoJs<'rt>) -> Result<Value<'rt>> {
    let v = val.into_js(rt)?;
    crate::same_runtime(rt, v.rt)?;
    Ok(v)
}

// Handles convert by value (moving the handle) and by reference (duplicating
// it).
macro_rules! impl_into_js_for_handles {
    ($($ty:ident),*) => { $(
        impl<'rt> IntoJs<'rt> for $ty<'rt> {
            fn into_js(self, _rt: &'rt Runtime) -> Result<Value<'rt>> {
                Ok(self.into())
            }
        }

        impl<'rt> IntoJs<'rt> for &$ty<'rt> {
            fn into_js(self, _rt: &'rt Runtime) -> Result<Value<'rt>> {
                Ok(self.duplicate()?.into())
            }
        }
    )* };
}

impl_into_js_for_handles!(
    Object,
    Function,
    Array,
    JsString,
    Symbol,
    BigInt,
    ArrayBuffer,
    TypedArray,
    Uint8Array
);

impl<'rt> IntoJs<'rt> for () {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        Ok(Value::undefined(rt))
    }
}

impl<'rt> IntoJs<'rt> for bool {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        Ok(Value::from_bool(rt, self))
    }
}

impl<'rt> IntoJs<'rt> for f64 {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        Ok(Value::from_number(rt, self))
    }
}

// Every value of these types is exactly representable as an `f64`.
macro_rules! impl_into_js_via_f64 {
    ($($ty:ty),*) => { $(
        impl<'rt> IntoJs<'rt> for $ty {
            fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
                f64::from(self).into_js(rt)
            }
        }
    )* };
}

impl_into_js_via_f64!(f32, i8, u8, i16, u16, i32, u32);

// 64-bit integers convert to a JS number only when that number is exactly
// the same integer: every value up to 2^53 in magnitude, and above that the
// ones that happen to be representable. Anything else is a `RangeError`
// rather than a silently different value; use `BigInt` for the full range.
macro_rules! impl_into_js_checked {
    ($($ty:ty),*) => { $(
        impl<'rt> IntoJs<'rt> for $ty {
            fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
                let n = self as f64;
                // Compare in i128, where both sides are exact: `n as $ty`
                // would saturate and hide a rounding up to 2^64 or 2^63.
                if n as i128 != self as i128 {
                    return Err(Error::js_named(
                        "RangeError",
                        format!(
                            "{} cannot be represented exactly as a JS number; \
                             convert it to a BigInt instead",
                            self
                        ),
                    ));
                }
                n.into_js(rt)
            }
        }
    )* };
}

impl_into_js_checked!(i64, u64, isize, usize);

impl<'rt> IntoJs<'rt> for String {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        Ok(JsString::new(rt, &self)?.into())
    }
}

impl<'rt> IntoJs<'rt> for &String {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        Ok(JsString::new(rt, self)?.into())
    }
}

impl<'rt> IntoJs<'rt> for &str {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        Ok(JsString::new(rt, self)?.into())
    }
}

impl<'rt, T: IntoJs<'rt>> IntoJs<'rt> for Option<T> {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        match self {
            Some(v) => v.into_js(rt),
            None => Ok(Value::null(rt)),
        }
    }
}

fn array_from_iter<'rt, T: IntoJs<'rt>>(
    rt: &'rt Runtime,
    len: usize,
    items: impl IntoIterator<Item = T>,
) -> Result<Value<'rt>> {
    let arr = Array::new(rt, len)?;
    for (i, v) in items.into_iter().enumerate() {
        arr.set(i, v)?;
    }
    Ok(arr.into())
}

impl<'rt, T: IntoJs<'rt>> IntoJs<'rt> for Vec<T> {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        array_from_iter(rt, self.len(), self)
    }
}

fn object_from_iter<'rt, T: IntoJs<'rt>>(
    rt: &'rt Runtime,
    items: impl IntoIterator<Item = (String, T)>,
) -> Result<Value<'rt>> {
    let obj = Object::new(rt)?;
    for (key, val) in items {
        obj.set(&key, val)?;
    }
    Ok(obj.into())
}

impl<'rt, T: IntoJs<'rt>> IntoJs<'rt> for std::collections::HashMap<String, T> {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        object_from_iter(rt, self)
    }
}

impl<'rt, T: IntoJs<'rt>> IntoJs<'rt> for std::collections::BTreeMap<String, T> {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        object_from_iter(rt, self)
    }
}

impl<'rt, T: IntoJs<'rt>> IntoJs<'rt> for std::collections::HashSet<T> {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        array_from_iter(rt, self.len(), self)
    }
}

impl<'rt, T: IntoJs<'rt>> IntoJs<'rt> for std::collections::BTreeSet<T> {
    fn into_js(self, rt: &'rt Runtime) -> Result<Value<'rt>> {
        array_from_iter(rt, self.len(), self)
    }
}

// -- FromJs impls -------------------------------------------------------------

impl<'rt> FromJs<'rt> for Value<'rt> {
    fn from_js(_rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        value.duplicate()
    }
}

macro_rules! impl_from_js_for_handles {
    ($($ty:ident => $conv:ident),*) => { $(
        impl<'rt> FromJs<'rt> for $ty<'rt> {
            fn from_js(_rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
                value.duplicate()?.$conv()
            }
        }
    )* };
}

impl_from_js_for_handles!(
    Object => into_object,
    Function => into_function,
    Array => into_array,
    JsString => into_string,
    Symbol => into_symbol,
    BigInt => into_bigint,
    ArrayBuffer => into_array_buffer,
    TypedArray => into_typed_array,
    Uint8Array => into_uint8_array
);

impl<'rt> FromJs<'rt> for () {
    fn from_js(_rt: &'rt Runtime, _value: &Value<'rt>) -> Result<Self> {
        Ok(())
    }
}

impl<'rt> FromJs<'rt> for bool {
    fn from_js(_rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        value.as_bool().ok_or_else(|| Error::TypeError {
            expected: "boolean",
            got: value.kind().name(),
        })
    }
}

impl<'rt> FromJs<'rt> for f64 {
    fn from_js(_rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        value.as_number().ok_or_else(|| Error::TypeError {
            expected: "number",
            got: value.kind().name(),
        })
    }
}

/// Narrows to `f32`, rounding to the nearest representable value as an `as`
/// cast does. Numbers beyond the `f32` range become infinite.
impl<'rt> FromJs<'rt> for f32 {
    fn from_js(rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        f64::from_js(rt, value).map(|n| n as f32)
    }
}

fn not_an_integer(n: f64, ty: &'static str) -> Error {
    let problem = if n.is_finite() && n.fract() == 0.0 {
        "is out of range for"
    } else {
        "is not an integer and cannot be converted to"
    };
    Error::js_named("RangeError", format!("{n} {problem} {ty}"))
}

// Integers convert from a JS number only when the number is an integer in
// range for the type, so the Rust value is always the one JavaScript passed.
// A fraction, `NaN`, an infinity or an out-of-range value is a `RangeError`;
// a value that is not a number is a `TypeError`.
macro_rules! impl_from_js_integer {
    ($($ty:ident),*) => { $(
        impl<'rt> FromJs<'rt> for $ty {
            fn from_js(rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
                integer_from_js::<$ty>(rt, value)
            }
        }

        impl JsInteger for $ty {
            const NAME: &'static str = stringify!($ty);
            const MIN: f64 = <$ty>::MIN as f64;
            // 2^BITS for unsigned types and 2^(BITS-1) for signed ones.
            // `MAX as f64` would round up to this value for 64-bit types.
            const END: f64 = if <$ty>::MIN == 0 {
                (1u128 << <$ty>::BITS) as f64
            } else {
                (1u128 << (<$ty>::BITS - 1)) as f64
            };
            fn from_f64_exact(n: f64) -> Self {
                n as $ty
            }
            fn from_bigint(big: &BigInt<'_>) -> Option<Result<Self>> {
                impl_from_js_integer!(@bigint $ty, big)
            }
        }
    )* };
    (@bigint i64, $big:ident) => { Some($big.as_i64()) };
    (@bigint u64, $big:ident) => { Some($big.as_u64()) };
    (@bigint $ty:ident, $big:ident) => { { let _ = $big; None } };
}

trait JsInteger: Sized {
    const NAME: &'static str;
    /// Smallest value, which is exact as an `f64` for every integer type.
    const MIN: f64;
    /// One past the largest value, likewise exact.
    const END: f64;
    /// `n` is an integer in `MIN..END`, so the cast is exact.
    fn from_f64_exact(n: f64) -> Self;
    /// `i64` and `u64` also accept a BigInt that fits.
    fn from_bigint(big: &BigInt<'_>) -> Option<Result<Self>>;
}

fn integer_from_js<'rt, T: JsInteger>(_rt: &'rt Runtime, value: &Value<'rt>) -> Result<T> {
    if let Some(n) = value.as_number() {
        // `fract` is NaN for NaN and the infinities.
        return if n.fract() == 0.0 && n >= T::MIN && n < T::END {
            Ok(T::from_f64_exact(n))
        } else {
            Err(not_an_integer(n, T::NAME))
        };
    }
    if value.is_bigint()
        && let Ok(big) = value.duplicate().and_then(Value::into_bigint)
        && let Some(result) = T::from_bigint(&big)
    {
        return result.map_err(|_| {
            Error::js_named(
                "RangeError",
                format!("BigInt is out of range for {}", T::NAME),
            )
        });
    }
    Err(Error::TypeError {
        expected: "number",
        got: value.kind().name(),
    })
}

impl_from_js_integer!(i8, u8, i16, u16, i32, u32, i64, u64, isize, usize);

impl<'rt> FromJs<'rt> for String {
    fn from_js(_rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        if !value.is_string() {
            return Err(Error::TypeError {
                expected: "string",
                got: value.kind().name(),
            });
        }
        crate::string::pv_to_rust_string(value.rt.raw, unsafe { value.raw.data.pointer })
    }
}

impl<'rt, T: FromJs<'rt>> FromJs<'rt> for Option<T> {
    fn from_js(rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        if value.is_null() || value.is_undefined() {
            Ok(None)
        } else {
            T::from_js(rt, value).map(Some)
        }
    }
}

fn collect_array<'rt, T: FromJs<'rt>, C: Extend<T> + Default>(
    rt: &'rt Runtime,
    value: &Value<'rt>,
) -> Result<C> {
    let arr = value.duplicate()?.into_array()?;
    let len = arr.len()?;
    let mut out = C::default();
    for i in 0..len {
        out.extend(std::iter::once(T::from_js(rt, &arr.get(i)?)?));
    }
    Ok(out)
}

fn collect_object<'rt, T: FromJs<'rt>, C: Extend<(String, T)> + Default>(
    rt: &'rt Runtime,
    value: &Value<'rt>,
) -> Result<C> {
    let obj = value.duplicate()?.into_object()?;
    // Own keys only: inherited enumerable properties are not entries.
    let names = obj.keys()?;
    let len = names.len()?;
    let mut out = C::default();
    for i in 0..len {
        let name = names.get(i)?;
        // Look the value up by the name itself; a key with an unpaired
        // surrogate would not survive a round trip through a Rust `String`.
        let val = obj.get(&name)?;
        let key = String::from_js(rt, &name)?;
        out.extend(std::iter::once((key, T::from_js(rt, &val)?)));
    }
    Ok(out)
}

impl<'rt, T: FromJs<'rt>> FromJs<'rt> for Vec<T> {
    fn from_js(rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        collect_array(rt, value)
    }
}

impl<'rt, T: FromJs<'rt>> FromJs<'rt> for std::collections::HashMap<String, T> {
    fn from_js(rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        collect_object(rt, value)
    }
}

impl<'rt, T: FromJs<'rt>> FromJs<'rt> for std::collections::BTreeMap<String, T> {
    fn from_js(rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        collect_object(rt, value)
    }
}

impl<'rt, T: FromJs<'rt> + Eq + std::hash::Hash> FromJs<'rt> for std::collections::HashSet<T> {
    fn from_js(rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        collect_array(rt, value)
    }
}

impl<'rt, T: FromJs<'rt> + Ord> FromJs<'rt> for std::collections::BTreeSet<T> {
    fn from_js(rt: &'rt Runtime, value: &Value<'rt>) -> Result<Self> {
        collect_array(rt, value)
    }
}
