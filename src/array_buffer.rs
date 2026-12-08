use std::marker::PhantomData;

use libhermes_sys::*;

use crate::Runtime;
use crate::error::{Error, Result, check_error};
use crate::value::Value;

/// A JavaScript ArrayBuffer handle.
///
/// Provides access to the raw byte buffer backing an `ArrayBuffer`.
pub struct ArrayBuffer<'rt> {
    pub(crate) pv: *mut std::ffi::c_void,
    pub(crate) rt: *mut HermesRt,
    pub(crate) _marker: PhantomData<&'rt ()>,
}

impl<'rt> ArrayBuffer<'rt> {
    /// Create a new `ArrayBuffer` with the given size in bytes.
    pub fn new(rt: &'rt Runtime, size: usize) -> Self {
        let pv = unsafe { hermes__ArrayBuffer__New(rt.raw, size) };
        ArrayBuffer {
            pv,
            rt: rt.raw,
            _marker: PhantomData,
        }
    }

    /// Size of the buffer in bytes.
    pub fn size(&self) -> usize {
        unsafe { hermes__ArrayBuffer__Size(self.rt, self.pv) }
    }

    /// Check whether the buffer has been detached (e.g. transferred).
    pub fn is_detached(&self) -> Result<bool> {
        let mut detached = false;
        if !unsafe { hermes__ArrayBuffer__IsDetached(self.rt, self.pv, &mut detached) } {
            check_error(self.rt)?;
        }
        Ok(detached)
    }

    /// Get the [`MutableBuffer`] backing this ArrayBuffer, if it has one.
    ///
    /// Only buffers created from native memory (such as with
    /// [`ArrayBuffer::new`]) have one; buffers created in JS, and detached
    /// buffers, return `None`.
    pub fn try_get_mutable_buffer(&self) -> Result<Option<MutableBuffer>> {
        let raw = unsafe { hermes__ArrayBuffer__TryGetMutableBuffer(self.rt, self.pv) };
        check_error(self.rt)?;
        Ok((!raw.is_null()).then_some(MutableBuffer {
            raw,
            _not_send_sync: PhantomData,
        }))
    }

    /// Get a slice to the underlying data.
    ///
    /// # Safety
    /// The returned slice borrows the ArrayBuffer. Do not call into JS
    /// while holding this reference, as the buffer could be detached.
    pub fn data(&self) -> &[u8] {
        let ptr = unsafe { hermes__ArrayBuffer__Data(self.rt, self.pv) };
        let len = self.size();
        if ptr.is_null() || len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(ptr, len) }
        }
    }

    /// Get a mutable slice to the underlying data.
    ///
    /// # Safety
    /// The returned slice borrows the ArrayBuffer mutably. Do not call into JS
    /// while holding this reference.
    pub fn data_mut(&mut self) -> &mut [u8] {
        let ptr = unsafe { hermes__ArrayBuffer__Data(self.rt, self.pv) };
        let len = self.size();
        if ptr.is_null() || len == 0 {
            &mut []
        } else {
            unsafe { std::slice::from_raw_parts_mut(ptr, len) }
        }
    }
}

/// Native memory backing an [`ArrayBuffer`], obtained with
/// [`ArrayBuffer::try_get_mutable_buffer`].
///
/// Shares the memory with the ArrayBuffer and keeps it alive on its own, even
/// after the ArrayBuffer is garbage collected or the runtime is dropped.
pub struct MutableBuffer {
    raw: *mut HermesMutableBuffer,
    // JS may still write to the memory on the runtime's thread.
    _not_send_sync: PhantomData<*mut ()>,
}

impl MutableBuffer {
    /// Size of the buffer in bytes.
    pub fn size(&self) -> usize {
        unsafe { hermes__MutableBuffer__Size(self.raw) }
    }

    /// Get a slice to the data. Do not call into JS while holding it, since
    /// JS can write to the same memory.
    pub fn data(&self) -> &[u8] {
        let ptr = unsafe { hermes__MutableBuffer__Data(self.raw) };
        let len = self.size();
        if ptr.is_null() || len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(ptr, len) }
        }
    }

    /// Get a mutable slice to the data. Do not call into JS while holding it.
    pub fn data_mut(&mut self) -> &mut [u8] {
        let ptr = unsafe { hermes__MutableBuffer__Data(self.raw) };
        let len = self.size();
        if ptr.is_null() || len == 0 {
            &mut []
        } else {
            unsafe { std::slice::from_raw_parts_mut(ptr, len) }
        }
    }
}

impl Drop for MutableBuffer {
    fn drop(&mut self) {
        unsafe { hermes__MutableBuffer__Delete(self.raw) }
    }
}

impl std::fmt::Debug for MutableBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MutableBuffer(size={})", self.size())
    }
}

impl Drop for ArrayBuffer<'_> {
    fn drop(&mut self) {
        // ArrayBuffer is an Object; release with Object release.
        unsafe { hermes__Object__Release(self.pv) }
    }
}

impl<'rt> From<ArrayBuffer<'rt>> for Value<'rt> {
    fn from(buf: ArrayBuffer<'rt>) -> Value<'rt> {
        let buf = std::mem::ManuallyDrop::new(buf);
        Value {
            raw: HermesValue {
                kind: HermesValueKind_Object,
                data: HermesValueData { pointer: buf.pv },
            },
            rt: buf.rt,
            _marker: PhantomData,
        }
    }
}

impl<'rt> TryFrom<Value<'rt>> for ArrayBuffer<'rt> {
    type Error = Error;
    fn try_from(val: Value<'rt>) -> Result<Self> {
        val.into_array_buffer()
    }
}

impl std::fmt::Debug for ArrayBuffer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ArrayBuffer(size={})", self.size())
    }
}
