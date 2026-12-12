use std::ffi::c_void;

use libhermes_sys::*;

use crate::error::Result;
use crate::{JsString, PropNameId, Runtime, Symbol, Value, same_runtime};

/// A key for [`Object`](crate::Object) property access, accepted by
/// [`Object::get`](crate::Object::get), [`set`](crate::Object::set),
/// [`has`](crate::Object::has) and [`delete`](crate::Object::delete).
///
/// Implemented for:
///
/// - `str` and `String`: a property name given as UTF-8 text;
/// - [`PropNameId`]: a prepared property name, the cheapest key to reuse
///   on hot paths because no JS string is made per access;
/// - [`JsString`] and [`Symbol`]: a string or symbol key that already
///   lives in the engine;
/// - [`Value`]: a computed key (`obj[key]`), converted with the usual JS
///   rules, so a number value accesses the property named by its string form;
/// - `u32`: an index, as in `obj[0]`;
/// - references to any of these.
///
/// Engine-backed keys must belong to the object's runtime; using one from
/// another runtime fails with [`Error::WrongRuntime`](crate::Error::WrongRuntime).
///
/// This trait is sealed: it cannot be implemented outside this crate.
pub trait PropertyKey: sealed::Sealed {}

pub(crate) mod sealed {
    use super::*;

    /// A key as the binding takes it, borrowed from the [`PropertyKey`].
    pub enum RawKey<'a> {
        /// UTF-8 text; a temporary JS string is made for the access.
        Utf8(&'a str),
        /// A JS string handle.
        String(*mut c_void),
        /// A property name handle.
        PropName(*mut c_void),
        /// A computed key. Any pointer is borrowed, not owned.
        Value(HermesValue),
    }

    pub trait Sealed {
        /// The key in the form the binding takes. Fails if the key belongs
        /// to a runtime other than `rt`.
        fn raw_key(&self, rt: &Runtime) -> Result<RawKey<'_>>;
    }
}

use sealed::{RawKey, Sealed};

impl<T: PropertyKey + ?Sized> Sealed for &T {
    fn raw_key(&self, rt: &Runtime) -> Result<RawKey<'_>> {
        (**self).raw_key(rt)
    }
}
impl<T: PropertyKey + ?Sized> PropertyKey for &T {}

impl Sealed for str {
    fn raw_key(&self, _rt: &Runtime) -> Result<RawKey<'_>> {
        Ok(RawKey::Utf8(self))
    }
}
impl PropertyKey for str {}

impl Sealed for String {
    fn raw_key(&self, _rt: &Runtime) -> Result<RawKey<'_>> {
        Ok(RawKey::Utf8(self))
    }
}
impl PropertyKey for String {}

impl Sealed for PropNameId<'_> {
    fn raw_key(&self, rt: &Runtime) -> Result<RawKey<'_>> {
        same_runtime(rt, self.rt)?;
        Ok(RawKey::PropName(self.pv))
    }
}
impl PropertyKey for PropNameId<'_> {}

impl Sealed for JsString<'_> {
    fn raw_key(&self, rt: &Runtime) -> Result<RawKey<'_>> {
        same_runtime(rt, self.rt)?;
        Ok(RawKey::String(self.pv))
    }
}
impl PropertyKey for JsString<'_> {}

impl Sealed for Symbol<'_> {
    fn raw_key(&self, rt: &Runtime) -> Result<RawKey<'_>> {
        same_runtime(rt, self.rt)?;
        Ok(RawKey::Value(HermesValue {
            kind: HermesValueKind_Symbol,
            data: HermesValueData { pointer: self.pv },
        }))
    }
}
impl PropertyKey for Symbol<'_> {}

impl Sealed for Value<'_> {
    fn raw_key(&self, rt: &Runtime) -> Result<RawKey<'_>> {
        same_runtime(rt, self.rt)?;
        Ok(RawKey::Value(self.raw))
    }
}
impl PropertyKey for Value<'_> {}

impl Sealed for u32 {
    fn raw_key(&self, _rt: &Runtime) -> Result<RawKey<'_>> {
        Ok(RawKey::Value(HermesValue {
            kind: HermesValueKind_Number,
            data: HermesValueData {
                number: f64::from(*self),
            },
        }))
    }
}
impl PropertyKey for u32 {}
