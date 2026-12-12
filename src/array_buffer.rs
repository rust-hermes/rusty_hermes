use std::cell::Cell;
use std::ffi::c_void;
use std::marker::PhantomData;

use libhermes_sys::*;

use crate::error::{Error, Result, check_error};
use crate::value::impl_handle;
use crate::{Runtime, handle_result};

/// A JavaScript ArrayBuffer handle.
///
/// Provides access to the raw bytes backing an `ArrayBuffer`. Because
/// JavaScript can write to the same memory at any time the runtime runs, the
/// bytes are exposed as `[Cell<u8>]` rather than `[u8]`.
///
/// The same holds for memory handed to the engine with
/// [`ArrayBuffer::from_vec`], [`ArrayBuffer::from_boxed`] or
/// [`ArrayBuffer::from_raw_parts`]: the engine does not copy it, so from then
/// on it is shared with JavaScript and is only reachable from Rust as
/// `Cell`s, through [`MutableBuffer::data`] (or the unsafe
/// [`ArrayBuffer::data`]), and by copying with [`ArrayBuffer::read`] and
/// [`ArrayBuffer::write`].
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

fn read_out(cells: &[Cell<u8>], offset: usize, out: &mut [u8]) -> Result<()> {
    let end = offset
        .checked_add(out.len())
        .filter(|&end| end <= cells.len())
        .ok_or_else(|| Error::InvalidArgument("read is outside the buffer".into()))?;
    for (byte, cell) in out.iter_mut().zip(&cells[offset..end]) {
        *byte = cell.get();
    }
    Ok(())
}

fn write_in(cells: &[Cell<u8>], offset: usize, bytes: &[u8]) -> Result<()> {
    let end = offset
        .checked_add(bytes.len())
        .filter(|&end| end <= cells.len())
        .ok_or_else(|| Error::InvalidArgument("write is outside the buffer".into()))?;
    for (cell, byte) in cells[offset..end].iter().zip(bytes) {
        cell.set(*byte);
    }
    Ok(())
}

/// Finalizer of the buffers made by [`ArrayBuffer::from_vec`]: `user_data` is
/// the `Box<Vec<u8>>` that owns the bytes. Freeing a `Vec<u8>` is fine on any
/// thread, which matters because the garbage collector may call this from
/// its background thread.
unsafe extern "C" fn drop_boxed_vec(user_data: *mut c_void) {
    drop(unsafe { Box::from_raw(user_data.cast::<Vec<u8>>()) });
}

impl<'rt> ArrayBuffer<'rt> {
    /// Create a new zero-filled `ArrayBuffer` with the given size in bytes.
    ///
    /// Fails with a `RangeError` if `size` is more than `u32::MAX`, the
    /// largest `ArrayBuffer` Hermes supports.
    pub fn new(rt: &'rt Runtime, size: usize) -> Result<Self> {
        // Hermes stores the length as `uint32_t` and would truncate it.
        // Checked here as well as in the binding so that nothing is
        // allocated first.
        if u32::try_from(size).is_err() {
            return Err(Error::js_named(
                "RangeError",
                format!("ArrayBuffer size {size} is larger than the 4 GiB Hermes supports"),
            ));
        }
        let pv = unsafe { hermes__ArrayBuffer__New(rt.raw, size) };
        Ok(ArrayBuffer {
            pv: handle_result(rt, pv, "ArrayBuffer::new")?,
            rt,
        })
    }

    /// Create an `ArrayBuffer` over the bytes of `bytes` without copying
    /// them.
    ///
    /// Ownership of the allocation moves into the engine, which frees it once
    /// nothing uses it any more: after the `ArrayBuffer` is garbage collected
    /// or detached (for example by `ArrayBuffer.prototype.transfer`, which
    /// copies the bytes into a buffer of the engine's own), or when the
    /// runtime is dropped, and not before every [`MutableBuffer`] obtained
    /// from it is dropped too. On failure the bytes are freed before this
    /// returns.
    ///
    /// The buffer has `bytes.len()` bytes; spare capacity is kept allocated
    /// but never exposed. JavaScript and Rust share the memory from here on,
    /// so Rust reads and writes it by copying ([`read`](Self::read),
    /// [`write`](Self::write)) or as `Cell`s through a [`MutableBuffer`].
    ///
    /// Fails if `bytes` is longer than `u32::MAX` bytes, the largest
    /// `ArrayBuffer` Hermes supports.
    pub fn from_vec(rt: &'rt Runtime, bytes: Vec<u8>) -> Result<Self> {
        // Box the Vec rather than taking it apart: the finalizer then frees
        // it with the capacity it was allocated with, and the heap block
        // never moves.
        let owner = Box::into_raw(Box::new(bytes));
        // SAFETY: `owner` was just made from a Box, and nothing else refers
        // to it. No reference to the Vec is formed again until the finalizer
        // drops it.
        let (data, len) = unsafe { ((*owner).as_mut_ptr(), (*owner).len()) };
        // SAFETY: `data` is valid for `len` initialized bytes until
        // `drop_boxed_vec` frees the Vec, which may happen on any thread.
        // The Vec is unreachable from Rust, so the only access to the bytes
        // is through the `Cell`s this type hands out.
        unsafe { Self::from_raw_parts(rt, data, len, drop_boxed_vec, owner.cast()) }
    }

    /// Create an `ArrayBuffer` over the bytes of `bytes` without copying
    /// them. See [`from_vec`](Self::from_vec), which this is a shorthand for.
    pub fn from_boxed(rt: &'rt Runtime, bytes: Box<[u8]>) -> Result<Self> {
        // A boxed slice becomes a Vec of the same allocation.
        Self::from_vec(rt, bytes.into_vec())
    }

    /// Create an `ArrayBuffer` over `len` bytes at `data` that something else
    /// owns (a memory map, a buffer of another library, a slice of a larger
    /// allocation), without copying them.
    ///
    /// `finalizer` is called with `user_data` exactly once, when the engine
    /// lets go of the memory: after the `ArrayBuffer` is garbage collected or
    /// detached, or when the runtime is dropped, and not before every
    /// [`MutableBuffer`] obtained from it is dropped too. If this function
    /// fails, the finalizer has already run when it returns.
    ///
    /// Fails if `data` is null and `len` is not 0, or if `len` is more than
    /// `u32::MAX`, the largest `ArrayBuffer` Hermes supports. A buffer of
    /// length 0 may have any `data`, which is never dereferenced.
    ///
    /// # Safety
    /// - `data` must be valid for reads and writes of `len` initialized bytes
    ///   from the call until `finalizer` is called.
    /// - For that whole time the memory is shared with JavaScript, which
    ///   reads and writes it whenever the runtime runs. No `&[u8]` or
    ///   `&mut [u8]` to it may be live while the runtime can run or while a
    ///   `[Cell<u8>]` view of it ([`data`](Self::data),
    ///   [`MutableBuffer::data`]) is in use, and no other thread may access
    ///   it. Access it as `Cell`s, or through raw pointers on the runtime's
    ///   thread.
    /// - `finalizer` must be safe to call once with `user_data` from any
    ///   thread: the garbage collector may run it on its background thread.
    ///   It must not unwind and must not use the runtime.
    pub unsafe fn from_raw_parts(
        rt: &'rt Runtime,
        data: *mut u8,
        len: usize,
        finalizer: HermesExternalBufferFinalizer,
        user_data: *mut c_void,
    ) -> Result<Self> {
        let pv = unsafe {
            hermes__ArrayBuffer__NewExternal(rt.raw, data, len, Some(finalizer), user_data)
        };
        Ok(ArrayBuffer {
            pv: handle_result(rt, pv, "ArrayBuffer::from_raw_parts")?,
            rt,
        })
    }

    /// Size of the buffer in bytes (0 if detached).
    pub fn size(&self) -> usize {
        crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__ArrayBuffer__Size(self.rt.raw, self.pv)
        })
    }

    /// Check whether the buffer has been detached (e.g. transferred).
    pub fn is_detached(&self) -> Result<bool> {
        let mut detached = false;
        crate::error::check_ok(
            self.rt.raw,
            unsafe { hermes__ArrayBuffer__IsDetached(self.rt.raw, self.pv, &mut detached) },
            "is_detached",
        )?;
        Ok(detached)
    }

    /// Detach the buffer, as the ECMAScript `DetachArrayBuffer` operation
    /// does: its size becomes 0, every view on it (typed arrays, `DataView`s)
    /// sees no bytes, and JavaScript can no longer read or write its memory.
    ///
    /// The engine releases the memory: for a buffer of its own it frees it,
    /// and for one made with [`from_vec`](Self::from_vec),
    /// [`from_boxed`](Self::from_boxed) or
    /// [`from_raw_parts`](Self::from_raw_parts) it lets go of it, so the
    /// finalizer runs once no [`MutableBuffer`] holds it either.
    ///
    /// This is what transferring a buffer needs (`structuredClone` with a
    /// transfer list, BYOB reads of a stream): take or copy the bytes first,
    /// then detach the source. [`transfer`](Self::transfer) does both.
    ///
    /// Detaching a buffer that is already detached does nothing.
    pub fn detach(&self) -> Result<()> {
        crate::error::check_ok(
            self.rt.raw,
            unsafe { hermes__ArrayBuffer__Detach(self.rt.raw, self.pv) },
            "ArrayBuffer::detach",
        )
    }

    /// Move the bytes into a new `ArrayBuffer` and detach this one, as
    /// `ArrayBuffer.prototype.transfer()` does.
    ///
    /// The new buffer belongs to the engine: Hermes copies the bytes into it,
    /// then releases this buffer's memory as [`detach`](Self::detach) does.
    ///
    /// Fails with a `TypeError` if this buffer is already detached.
    pub fn transfer(&self) -> Result<ArrayBuffer<'rt>> {
        let pv = unsafe { hermes__ArrayBuffer__Transfer(self.rt.raw, self.pv) };
        Ok(ArrayBuffer {
            pv: handle_result(self.rt, pv, "ArrayBuffer::transfer")?,
            rt: self.rt,
        })
    }

    /// Get the [`MutableBuffer`] backing this ArrayBuffer, if it has one.
    ///
    /// Only buffers created from native memory (with [`ArrayBuffer::new`],
    /// [`ArrayBuffer::from_vec`], [`ArrayBuffer::from_boxed`] or
    /// [`ArrayBuffer::from_raw_parts`]) have one; buffers created in JS, and
    /// detached buffers, return `None`.
    pub fn try_get_mutable_buffer(&self) -> Result<Option<MutableBuffer>> {
        let raw = unsafe { hermes__ArrayBuffer__TryGetMutableBuffer(self.rt.raw, self.pv) };
        check_error(self.rt.raw)?;
        Ok((!raw.is_null()).then_some(MutableBuffer {
            raw,
            _not_send_sync: PhantomData,
        }))
    }

    /// The bytes of the buffer, in place. JavaScript may write to them while
    /// the runtime runs, which is why they are `Cell`s. Empty if detached.
    ///
    /// Prefer the safe accessors: [`to_vec`](Self::to_vec),
    /// [`read`](Self::read) and [`write`](Self::write) copy without ever
    /// exposing the storage, and a [`MutableBuffer`] from
    /// [`try_get_mutable_buffer`](Self::try_get_mutable_buffer) keeps the
    /// bytes alive by itself, so its [`data`](MutableBuffer::data) is safe.
    ///
    /// # Safety
    /// The slice points into storage the engine frees when the buffer is
    /// detached, and nothing ties the two together. While the slice is in
    /// use, nothing may detach or transfer this buffer: no
    /// [`detach`](Self::detach) or [`transfer`](Self::transfer), no
    /// `ArrayBuffer.prototype.transfer`, no structured-clone transfer, no
    /// `HermesInternal.detachArrayBuffer`. In practice, do not run JavaScript
    /// you do not control (evaluating code, calling functions, getters,
    /// proxies, draining microtasks) while holding it.
    pub unsafe fn data(&self) -> &[Cell<u8>] {
        self.bytes()
    }

    /// The bytes, for use within one method of this crate that does not run
    /// JavaScript before it lets go of them.
    pub(crate) fn bytes(&self) -> &[Cell<u8>] {
        let ptr = crate::error::clear_pending(self.rt.raw, unsafe {
            hermes__ArrayBuffer__Data(self.rt.raw, self.pv)
        });
        cell_slice(ptr, self.size())
    }

    /// Copy the bytes out.
    pub fn to_vec(&self) -> Vec<u8> {
        copy_out(self.bytes())
    }

    /// Copy `out.len()` bytes of the buffer, starting at `offset`, into
    /// `out`.
    pub fn read(&self, offset: usize, out: &mut [u8]) -> Result<()> {
        read_out(self.bytes(), offset, out)
    }

    /// Copy `bytes` into the buffer at `offset`.
    pub fn write(&self, offset: usize, bytes: &[u8]) -> Result<()> {
        write_in(self.bytes(), offset, bytes)
    }
}

/// Native memory backing an [`ArrayBuffer`], obtained with
/// [`ArrayBuffer::try_get_mutable_buffer`].
///
/// Shares the memory with the ArrayBuffer and keeps it alive on its own, even
/// after the ArrayBuffer is garbage collected or the runtime is dropped. For
/// caller-owned memory ([`ArrayBuffer::from_vec`],
/// [`ArrayBuffer::from_raw_parts`]) that means the finalizer does not run
/// while a `MutableBuffer` exists, and runs when the last one is dropped if
/// the engine has let go by then.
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

    /// The bytes, as `Cell`s because JavaScript can write to them. Unlike
    /// [`ArrayBuffer::data`] this is safe: the `MutableBuffer` keeps the
    /// memory alive even if the `ArrayBuffer` is detached or collected.
    pub fn data(&self) -> &[Cell<u8>] {
        let ptr = unsafe { hermes__MutableBuffer__Data(self.raw) };
        cell_slice(ptr, self.size())
    }

    /// Copy the bytes out.
    pub fn to_vec(&self) -> Vec<u8> {
        copy_out(self.data())
    }

    /// Copy `out.len()` bytes of the buffer, starting at `offset`, into
    /// `out`.
    pub fn read(&self, offset: usize, out: &mut [u8]) -> Result<()> {
        read_out(self.data(), offset, out)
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

// An ArrayBuffer is an Object, so it is released as one.
impl_handle!(
    ArrayBuffer,
    "buffer",
    HermesValueKind_Object,
    hermes__Object__Release,
    into_array_buffer,
    strict_equals = hermes__Object__StrictEquals,
    unique_id = hermes__Object__GetUniqueID,
    debug = |this, f| { write!(f, "ArrayBuffer(size={})", this.size()) }
);
