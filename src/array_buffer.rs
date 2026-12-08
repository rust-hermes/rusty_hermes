use std::cell::Cell;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;

use libhermes_sys::*;

use crate::error::{Error, Result, check_error};
use crate::value::Value;
use crate::{Runtime, handle_result};

/// A JavaScript ArrayBuffer handle.
///
/// Provides access to the raw bytes backing an `ArrayBuffer`. Because
/// JavaScript can write to the same memory at any time the runtime runs, the
/// bytes are exposed as `[Cell<u8>]` rather than `[u8]`.
pub struct ArrayBuffer<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

/// Build a `[Cell<u8>]` view over `len` bytes at `ptr`.
fn cell_slice<'a>(ptr: *mut u8, len: usize) -> &'a [Cell<u8>] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        // Cell<u8> is repr(transparent) over u8, and shared mutation through
        // Cell is exactly the contract JS imposes on this memory.
        unsafe { std::slice::from_raw_parts(ptr.cast::<Cell<u8>>(), len) }
    }
}

fn copy_out(cells: &[Cell<u8>]) -> Vec<u8> {
    cells.iter().map(Cell::get).collect()
}

fn write_in(cells: &[Cell<u8>], offset: usize, bytes: &[u8]) -> Result<()> {
    let end = offset
        .checked_add(bytes.len())
        .filter(|&end| end <= cells.len())
        .ok_or_else(|| Error::RuntimeError("write is outside the buffer".into()))?;
    for (cell, byte) in cells[offset..end].iter().zip(bytes) {
        cell.set(*byte);
    }
    Ok(())
}

impl<'rt> ArrayBuffer<'rt> {
    /// Create a new zero-filled `ArrayBuffer` with the given size in bytes.
    pub fn new(rt: &'rt Runtime, size: usize) -> Result<Self> {
        let pv = unsafe { hermes__ArrayBuffer__New(rt.raw, size) };
        Ok(ArrayBuffer {
            pv: handle_result(rt, pv, "ArrayBuffer::new")?,
            rt,
        })
    }

    /// The runtime this buffer belongs to.
    pub fn runtime(&self) -> &'rt Runtime {
        self.rt
    }

    /// Create a second handle to the same buffer.
    pub fn duplicate(&self) -> ArrayBuffer<'rt> {
        ArrayBuffer {
            pv: crate::value::clone_pv(self.rt, HermesValueKind_Object, self.pv),
            rt: self.rt,
        }
    }

    /// Size of the buffer in bytes (0 if detached).
    pub fn size(&self) -> usize {
        unsafe { hermes__ArrayBuffer__Size(self.rt.raw, self.pv) }
    }

    /// Check whether the buffer has been detached (e.g. transferred).
    pub fn is_detached(&self) -> Result<bool> {
        let mut detached = false;
        if !unsafe { hermes__ArrayBuffer__IsDetached(self.rt.raw, self.pv, &mut detached) } {
            check_error(self.rt.raw)?;
        }
        Ok(detached)
    }

    /// Get the [`MutableBuffer`] backing this ArrayBuffer, if it has one.
    ///
    /// Only buffers created from native memory (such as with
    /// [`ArrayBuffer::new`]) have one; buffers created in JS, and detached
    /// buffers, return `None`.
    pub fn try_get_mutable_buffer(&self) -> Result<Option<MutableBuffer>> {
        let raw = unsafe { hermes__ArrayBuffer__TryGetMutableBuffer(self.rt.raw, self.pv) };
        check_error(self.rt.raw)?;
        Ok((!raw.is_null()).then_some(MutableBuffer {
            raw,
            _not_send_sync: PhantomData,
        }))
    }

    /// The bytes of the buffer. JavaScript may write to them while the
    /// runtime runs, which is why they are `Cell`s. Empty if detached.
    pub fn data(&self) -> &[Cell<u8>] {
        let ptr = unsafe { hermes__ArrayBuffer__Data(self.rt.raw, self.pv) };
        cell_slice(ptr, self.size())
    }

    /// Copy the bytes out.
    pub fn to_vec(&self) -> Vec<u8> {
        copy_out(self.data())
    }

    /// Copy `bytes` into the buffer at `offset`.
    pub fn write(&self, offset: usize, bytes: &[u8]) -> Result<()> {
        write_in(self.data(), offset, bytes)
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

    /// The bytes, as `Cell`s because JavaScript can write to them.
    pub fn data(&self) -> &[Cell<u8>] {
        let ptr = unsafe { hermes__MutableBuffer__Data(self.raw) };
        cell_slice(ptr, self.size())
    }

    /// Copy the bytes out.
    pub fn to_vec(&self) -> Vec<u8> {
        copy_out(self.data())
    }

    /// Copy `bytes` into the buffer at `offset`.
    pub fn write(&self, offset: usize, bytes: &[u8]) -> Result<()> {
        write_in(self.data(), offset, bytes)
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
        let buf = ManuallyDrop::new(buf);
        Value {
            raw: HermesValue {
                kind: HermesValueKind_Object,
                data: HermesValueData { pointer: buf.pv },
            },
            rt: buf.rt,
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
