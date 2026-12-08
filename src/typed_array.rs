use std::marker::PhantomData;

use libhermes_sys::*;

use crate::error::{Error, Result, check_error};
use crate::value::Value;
use crate::{ArrayBuffer, Runtime};

/// Call a `hermes__TypedArray__*` size accessor and surface any pending error.
fn size_prop(
    rt: *mut HermesRt,
    pv: *const std::ffi::c_void,
    f: unsafe extern "C" fn(*mut HermesRt, *const std::ffi::c_void, *mut usize) -> bool,
) -> Result<usize> {
    let mut out = 0;
    if !unsafe { f(rt, pv, &mut out) } {
        check_error(rt)?;
    }
    Ok(out)
}

fn buffer_of<'rt>(rt: *mut HermesRt, pv: *const std::ffi::c_void) -> Result<ArrayBuffer<'rt>> {
    let buf = unsafe { hermes__TypedArray__Buffer(rt, pv) };
    check_error(rt)?;
    Ok(ArrayBuffer {
        pv: buf,
        rt,
        _marker: PhantomData,
    })
}

/// A JavaScript TypedArray handle (`Uint8Array`, `Int32Array`,
/// `Float64Array`, ...).
pub struct TypedArray<'rt> {
    pub(crate) pv: *mut std::ffi::c_void,
    pub(crate) rt: *mut HermesRt,
    pub(crate) _marker: PhantomData<&'rt ()>,
}

impl<'rt> TypedArray<'rt> {
    /// The `ArrayBuffer` this TypedArray views.
    pub fn buffer(&self) -> Result<ArrayBuffer<'rt>> {
        buffer_of(self.rt, self.pv)
    }

    /// Offset of the view into its buffer, in bytes.
    pub fn byte_offset(&self) -> Result<usize> {
        size_prop(self.rt, self.pv, hermes__TypedArray__ByteOffset)
    }

    /// Length of the view, in bytes.
    pub fn byte_length(&self) -> Result<usize> {
        size_prop(self.rt, self.pv, hermes__TypedArray__ByteLength)
    }

    /// Number of elements (JS `ta.length`).
    pub fn length(&self) -> Result<usize> {
        size_prop(self.rt, self.pv, hermes__TypedArray__Length)
    }

    /// Check whether this TypedArray is a `Uint8Array`.
    pub fn is_uint8_array(&self) -> bool {
        unsafe { hermes__Object__IsUint8Array(self.rt, self.pv) }
    }
}

impl Drop for TypedArray<'_> {
    fn drop(&mut self) {
        unsafe { hermes__Object__Release(self.pv) }
    }
}

impl<'rt> From<TypedArray<'rt>> for Value<'rt> {
    fn from(ta: TypedArray<'rt>) -> Value<'rt> {
        let ta = std::mem::ManuallyDrop::new(ta);
        Value {
            raw: HermesValue {
                kind: HermesValueKind_Object,
                data: HermesValueData { pointer: ta.pv },
            },
            rt: ta.rt,
            _marker: PhantomData,
        }
    }
}

impl<'rt> TryFrom<Value<'rt>> for TypedArray<'rt> {
    type Error = Error;
    fn try_from(val: Value<'rt>) -> Result<Self> {
        val.into_typed_array()
    }
}

impl std::fmt::Debug for TypedArray<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TypedArray({:?})", self.pv)
    }
}

/// A JavaScript `Uint8Array` handle.
pub struct Uint8Array<'rt> {
    pub(crate) pv: *mut std::ffi::c_void,
    pub(crate) rt: *mut HermesRt,
    pub(crate) _marker: PhantomData<&'rt ()>,
}

impl<'rt> Uint8Array<'rt> {
    /// Create a zero-filled `Uint8Array` with `length` elements.
    pub fn new(rt: &'rt Runtime, length: usize) -> Result<Self> {
        let pv = unsafe { hermes__Uint8Array__New(rt.raw, length) };
        check_error(rt.raw)?;
        Ok(Uint8Array {
            pv,
            rt: rt.raw,
            _marker: PhantomData,
        })
    }

    /// Create a `Uint8Array` viewing `length` bytes of `buffer`, starting at
    /// `offset`.
    pub fn with_buffer(
        rt: &'rt Runtime,
        buffer: &ArrayBuffer<'rt>,
        offset: usize,
        length: usize,
    ) -> Result<Self> {
        let pv = unsafe { hermes__Uint8Array__NewWithBuffer(rt.raw, buffer.pv, offset, length) };
        check_error(rt.raw)?;
        Ok(Uint8Array {
            pv,
            rt: rt.raw,
            _marker: PhantomData,
        })
    }

    /// Create a `Uint8Array` holding a copy of `bytes`.
    pub fn from_bytes(rt: &'rt Runtime, bytes: &[u8]) -> Result<Self> {
        let arr = Self::new(rt, bytes.len())?;
        let mut buf = arr.buffer()?;
        let offset = arr.byte_offset()?;
        buf.data_mut()[offset..offset + bytes.len()].copy_from_slice(bytes);
        Ok(arr)
    }

    /// Copy the viewed bytes into a `Vec`.
    pub fn to_vec(&self) -> Result<Vec<u8>> {
        let buf = self.buffer()?;
        let offset = self.byte_offset()?;
        let len = self.byte_length()?;
        buf.data()
            .get(offset..offset + len)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| Error::RuntimeError("Uint8Array view is out of bounds".into()))
    }

    /// The `ArrayBuffer` this array views.
    pub fn buffer(&self) -> Result<ArrayBuffer<'rt>> {
        buffer_of(self.rt, self.pv)
    }

    /// Offset of the view into its buffer, in bytes.
    pub fn byte_offset(&self) -> Result<usize> {
        size_prop(self.rt, self.pv, hermes__TypedArray__ByteOffset)
    }

    /// Length of the view, in bytes.
    pub fn byte_length(&self) -> Result<usize> {
        size_prop(self.rt, self.pv, hermes__TypedArray__ByteLength)
    }

    /// Number of elements (JS `arr.length`).
    pub fn length(&self) -> Result<usize> {
        size_prop(self.rt, self.pv, hermes__TypedArray__Length)
    }
}

impl Drop for Uint8Array<'_> {
    fn drop(&mut self) {
        unsafe { hermes__Object__Release(self.pv) }
    }
}

impl<'rt> From<Uint8Array<'rt>> for TypedArray<'rt> {
    fn from(arr: Uint8Array<'rt>) -> TypedArray<'rt> {
        let arr = std::mem::ManuallyDrop::new(arr);
        TypedArray {
            pv: arr.pv,
            rt: arr.rt,
            _marker: PhantomData,
        }
    }
}

impl<'rt> From<Uint8Array<'rt>> for Value<'rt> {
    fn from(arr: Uint8Array<'rt>) -> Value<'rt> {
        TypedArray::from(arr).into()
    }
}

impl<'rt> TryFrom<Value<'rt>> for Uint8Array<'rt> {
    type Error = Error;
    fn try_from(val: Value<'rt>) -> Result<Self> {
        val.into_uint8_array()
    }
}

impl std::fmt::Debug for Uint8Array<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.length() {
            Ok(len) => write!(f, "Uint8Array(len={len})"),
            Err(_) => write!(f, "Uint8Array(<error>)"),
        }
    }
}
