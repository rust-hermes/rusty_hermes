use std::ffi::c_void;
use std::ops::Deref;

use libhermes_sys::*;

use crate::error::{Error, Result};
use crate::value::{Value, impl_handle};
use crate::{ArrayBuffer, Runtime, handle_result, same_runtime};

/// Call a `hermes__TypedArray__*` size accessor and surface any pending error.
fn size_prop(
    rt: &Runtime,
    pv: *const c_void,
    f: unsafe extern "C" fn(*mut HermesRt, *const c_void, *mut usize) -> bool,
) -> Result<usize> {
    let mut out = 0;
    crate::error::check_ok(rt.raw, unsafe { f(rt.raw, pv, &mut out) }, "size_prop")?;
    Ok(out)
}

/// A JavaScript TypedArray handle (`Uint8Array`, `Int32Array`,
/// `Float64Array`, ...).
pub struct TypedArray<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> TypedArray<'rt> {
    /// The `ArrayBuffer` this TypedArray views.
    pub fn buffer(&self) -> Result<ArrayBuffer<'rt>> {
        let buf = unsafe { hermes__TypedArray__Buffer(self.rt.raw, self.pv) };
        Ok(ArrayBuffer {
            pv: handle_result(self.rt, buf, "TypedArray::buffer")?,
            rt: self.rt,
        })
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
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__Object__IsUint8Array(self.rt.raw, self.pv)
        })
    }

    /// Copy the viewed bytes into a `Vec`.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let buf = self.buffer()?;
        let offset = self.byte_offset()?;
        let len = self.byte_length()?;
        // Nothing runs JavaScript while `data` is in use.
        let data = buf.bytes();
        data.get(offset..offset.saturating_add(len))
            .filter(|s| s.len() == len)
            .map(|s| s.iter().map(std::cell::Cell::get).collect())
            .ok_or_else(|| Error::RuntimeError("TypedArray view is out of bounds".into()))
    }
}

impl_handle!(
    TypedArray,
    "array",
    HermesValueKind_Object,
    hermes__Object__Release,
    into_typed_array,
    strict_equals = hermes__Object__StrictEquals,
    unique_id = hermes__Object__GetUniqueID,
    debug = pointer
);

/// A JavaScript `Uint8Array` handle.
///
/// Dereferences to [`TypedArray`], so every TypedArray method (such as
/// [`buffer`](TypedArray::buffer) or [`to_bytes`](TypedArray::to_bytes)) is
/// available on it directly.
pub struct Uint8Array<'rt>(pub(crate) TypedArray<'rt>);

impl<'rt> Uint8Array<'rt> {
    /// Create a zero-filled `Uint8Array` with `length` elements.
    pub fn new(rt: &'rt Runtime, length: usize) -> Result<Self> {
        let pv = unsafe { hermes__Uint8Array__New(rt.raw, length) };
        Ok(Uint8Array(TypedArray {
            pv: handle_result(rt, pv, "Uint8Array::new")?,
            rt,
        }))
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
        Ok(Uint8Array(TypedArray {
            pv: handle_result(rt, pv, "Uint8Array::with_buffer")?,
            rt,
        }))
    }

    /// Create a `Uint8Array` holding a copy of `bytes`.
    pub fn from_bytes(rt: &'rt Runtime, bytes: &[u8]) -> Result<Self> {
        let arr = Self::new(rt, bytes.len())?;
        arr.write(0, bytes)?;
        Ok(arr)
    }

    /// Create a second handle to the same array.
    ///
    /// Fails only if the engine cannot allocate the handle.
    pub fn duplicate(&self) -> Result<Uint8Array<'rt>> {
        Ok(Uint8Array(self.0.duplicate()?))
    }

    /// Copy the viewed bytes into a `Vec`. The same as
    /// [`to_bytes`](TypedArray::to_bytes).
    pub fn to_vec(&self) -> Result<Vec<u8>> {
        self.0.to_bytes()
    }

    /// Copy `bytes` into the array at element `offset`.
    pub fn write(&self, offset: usize, bytes: &[u8]) -> Result<()> {
        let len = self.byte_length()?;
        if offset.checked_add(bytes.len()).is_none_or(|end| end > len) {
            return Err(Error::InvalidArgument(
                "write is outside the Uint8Array".into(),
            ));
        }
        let buf = self.buffer()?;
        buf.write(self.byte_offset()? + offset, bytes)
    }
}

impl<'rt> Deref for Uint8Array<'rt> {
    type Target = TypedArray<'rt>;
    fn deref(&self) -> &TypedArray<'rt> {
        &self.0
    }
}

impl<'rt> From<Uint8Array<'rt>> for TypedArray<'rt> {
    fn from(arr: Uint8Array<'rt>) -> TypedArray<'rt> {
        arr.0
    }
}

impl<'rt> From<Uint8Array<'rt>> for Value<'rt> {
    fn from(arr: Uint8Array<'rt>) -> Value<'rt> {
        arr.0.into()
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
