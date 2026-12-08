use std::ffi::c_void;
use std::mem::ManuallyDrop;

use libhermes_sys::*;

use crate::error::{Error, Result, check_error};
use crate::value::Value;
use crate::{ArrayBuffer, Runtime, handle_result, same_runtime};

/// Call a `hermes__TypedArray__*` size accessor and surface any pending error.
fn size_prop(
    rt: &Runtime,
    pv: *const c_void,
    f: unsafe extern "C" fn(*mut HermesRt, *const c_void, *mut usize) -> bool,
) -> Result<usize> {
    let mut out = 0;
    if !unsafe { f(rt.raw, pv, &mut out) } {
        check_error(rt.raw)?;
    }
    Ok(out)
}

fn buffer_of<'rt>(rt: &'rt Runtime, pv: *const c_void) -> Result<ArrayBuffer<'rt>> {
    let buf = unsafe { hermes__TypedArray__Buffer(rt.raw, pv) };
    Ok(ArrayBuffer {
        pv: handle_result(rt, buf, "TypedArray::buffer")?,
        rt,
    })
}

/// A JavaScript TypedArray handle (`Uint8Array`, `Int32Array`,
/// `Float64Array`, ...).
pub struct TypedArray<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> TypedArray<'rt> {
    /// The runtime this array belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    /// Create a second handle to the same array.
    pub fn duplicate(&self) -> TypedArray<'rt> {
        TypedArray {
            pv: crate::value::clone_pv(self.rt, HermesValueKind_Object, self.pv),
            rt: self.rt,
        }
    }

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
        unsafe { hermes__Object__IsUint8Array(self.rt.raw, self.pv) }
    }

    /// Copy the viewed bytes into a `Vec`.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let buf = self.buffer()?;
        let offset = self.byte_offset()?;
        let len = self.byte_length()?;
        let data = buf.data();
        data.get(offset..offset.saturating_add(len))
            .filter(|s| s.len() == len)
            .map(|s| s.iter().map(std::cell::Cell::get).collect())
            .ok_or_else(|| Error::RuntimeError("TypedArray view is out of bounds".into()))
    }
}

impl Drop for TypedArray<'_> {
    fn drop(&mut self) {
        unsafe { hermes__Object__Release(self.pv) }
    }
}

impl<'rt> From<TypedArray<'rt>> for Value<'rt> {
    fn from(ta: TypedArray<'rt>) -> Value<'rt> {
        let ta = ManuallyDrop::new(ta);
        Value {
            raw: HermesValue {
                kind: HermesValueKind_Object,
                data: HermesValueData { pointer: ta.pv },
            },
            rt: ta.rt,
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
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> Uint8Array<'rt> {
    /// Create a zero-filled `Uint8Array` with `length` elements.
    pub fn new(rt: &'rt Runtime, length: usize) -> Result<Self> {
        let pv = unsafe { hermes__Uint8Array__New(rt.raw, length) };
        Ok(Uint8Array {
            pv: handle_result(rt, pv, "Uint8Array::new")?,
            rt,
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
        same_runtime(rt, buffer.rt)?;
        let pv = unsafe { hermes__Uint8Array__NewWithBuffer(rt.raw, buffer.pv, offset, length) };
        Ok(Uint8Array {
            pv: handle_result(rt, pv, "Uint8Array::with_buffer")?,
            rt,
        })
    }

    /// Create a `Uint8Array` holding a copy of `bytes`.
    pub fn from_bytes(rt: &'rt Runtime, bytes: &[u8]) -> Result<Self> {
        let arr = Self::new(rt, bytes.len())?;
        let buf = arr.buffer()?;
        let offset = arr.byte_offset()?;
        buf.write(offset, bytes)?;
        Ok(arr)
    }

    /// The runtime this array belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    /// Create a second handle to the same array.
    pub fn duplicate(&self) -> Uint8Array<'rt> {
        Uint8Array {
            pv: crate::value::clone_pv(self.rt, HermesValueKind_Object, self.pv),
            rt: self.rt,
        }
    }

    /// Copy the viewed bytes into a `Vec`.
    pub fn to_vec(&self) -> Result<Vec<u8>> {
        let buf = self.buffer()?;
        let offset = self.byte_offset()?;
        let len = self.byte_length()?;
        let data = buf.data();
        data.get(offset..offset.saturating_add(len))
            .filter(|s| s.len() == len)
            .map(|s| s.iter().map(std::cell::Cell::get).collect())
            .ok_or_else(|| Error::RuntimeError("Uint8Array view is out of bounds".into()))
    }

    /// Copy `bytes` into the array at element `offset`.
    pub fn write(&self, offset: usize, bytes: &[u8]) -> Result<()> {
        let len = self.byte_length()?;
        if offset.checked_add(bytes.len()).is_none_or(|end| end > len) {
            return Err(Error::RuntimeError(
                "write is outside the Uint8Array".into(),
            ));
        }
        let buf = self.buffer()?;
        buf.write(self.byte_offset()? + offset, bytes)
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
        let arr = ManuallyDrop::new(arr);
        TypedArray {
            pv: arr.pv,
            rt: arr.rt,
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
