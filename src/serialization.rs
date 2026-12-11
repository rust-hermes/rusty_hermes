//! Structured clone between runtimes (`jsi::ISerialization`).
//!
//! Only compiled with the `jsi-unstable` feature: upstream keeps the
//! interface behind `JSI_UNSTABLE` and may still change it.

use libhermes_sys::*;

use crate::error::{Result, check_error};
use crate::value::Value;
use crate::{Array, Error, Runtime, handle_result, same_runtime};

/// A JavaScript value serialized with the structured clone algorithm.
///
/// **Unstable**: needs the `jsi-unstable` feature, and follows an upstream
/// interface (`jsi::ISerialization`) that may still change.
///
/// A `Serialized` is a self-contained copy of the value. It is not tied to
/// the [`Runtime`] that produced it (so it has no `'rt` lifetime and may
/// outlive that runtime), and it is `Send`: it can be moved to another thread
/// and deserialized into a different runtime there, which is how a value
/// travels between worker-style runtimes.
///
/// There are two kinds, told apart by [`is_transfer`](Self::is_transfer):
///
/// * [`Runtime::serialize`] makes one that [`Runtime::deserialize`] can read
///   any number of times, into any number of runtimes.
/// * [`Runtime::serialize_with_transfer`] makes one that owns the transferred
///   `ArrayBuffer` memory and is consumed by the single
///   [`Runtime::deserialize_with_transfer`] call that reads it.
///
/// Passing one kind to the other method is an error. Dropping a `Serialized`
/// that was never deserialized frees whatever it holds, including transferred
/// buffers.
pub struct Serialized {
    raw: *mut HermesSerialized,
}

// SAFETY: a Serialized owns plain byte buffers plus, after a transfer, the
// memory of the transferred ArrayBuffers; nothing in it points into the
// source runtime's heap. Hermes moves these objects between threads itself
// (its Worker posts them from one runtime's thread to another's). Transferred
// memory that came from `ArrayBuffer::new` could also be reached through a
// `MutableBuffer`, which is not thread-safe; the binding refuses to hand such
// memory to a runtime while one exists (see `deserialize_with_transfer`).
unsafe impl Send for Serialized {}

impl Serialized {
    /// Whether this was made by [`Runtime::serialize_with_transfer`], and so
    /// must be read with [`Runtime::deserialize_with_transfer`].
    pub fn is_transfer(&self) -> bool {
        unsafe { hermes__Serialized__IsTransfer(self.raw) }
    }
}

impl Drop for Serialized {
    fn drop(&mut self) {
        unsafe { hermes__Serialized__Delete(self.raw) }
    }
}

impl std::fmt::Debug for Serialized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Serialized")
            .field("is_transfer", &self.is_transfer())
            .finish()
    }
}

impl Runtime {
    fn serialized_result(&self, raw: *mut HermesSerialized, what: &str) -> Result<Serialized> {
        if raw.is_null() {
            return Err(match check_error(self.raw) {
                Err(e) => e,
                Ok(()) => Error::RuntimeError(format!("{what} failed")),
            });
        }
        Ok(Serialized { raw })
    }

    /// Copy `value` out of this runtime with the structured clone algorithm.
    ///
    /// **Unstable**: needs the `jsi-unstable` feature.
    ///
    /// Primitives, plain objects, arrays, `Date`, `RegExp`, `Map`, `Set`,
    /// `Error` objects, `ArrayBuffer`s and typed arrays are supported, and
    /// cycles and shared references are preserved. As in `structuredClone`,
    /// prototypes, getters and non-enumerable or symbol-keyed properties are
    /// not carried over, so any other object (a class instance, but in Hermes
    /// also a `Promise` or `WeakMap`) arrives as a plain object with its own
    /// enumerable properties. Functions, symbols, host objects, proxies and
    /// `arguments` objects cannot be cloned and fail with an error.
    ///
    /// The result can be passed to [`deserialize`](Self::deserialize)
    /// repeatedly, on any runtime and any thread.
    pub fn serialize(&self, value: &Value<'_>) -> Result<Serialized> {
        same_runtime(self, value.rt)?;
        let raw = unsafe { hermes__Runtime__Serialize(self.raw, &value.raw) };
        self.serialized_result(raw, "Runtime::serialize")
    }

    /// Create a fresh copy, in this runtime, of a value serialized with
    /// [`serialize`](Self::serialize).
    ///
    /// **Unstable**: needs the `jsi-unstable` feature.
    ///
    /// `serialized` is left untouched, so it can be deserialized again; each
    /// call builds a new, independent value. Fails if `serialized` came from
    /// [`serialize_with_transfer`](Self::serialize_with_transfer).
    pub fn deserialize(&self, serialized: &Serialized) -> Result<Value<'_>> {
        let raw = unsafe { hermes__Runtime__Deserialize(self.raw, serialized.raw) };
        check_error(self.raw)?;
        Ok(unsafe { Value::from_raw(self, raw) })
    }

    /// Like [`serialize`](Self::serialize), but moves the `ArrayBuffer`s
    /// listed in `transfer_list` instead of copying them.
    ///
    /// **Unstable**: needs the `jsi-unstable` feature.
    ///
    /// Every element of `transfer_list` must be a distinct, attached
    /// `ArrayBuffer`; anything else is an error. On success those buffers are
    /// detached in this runtime (zero length, as after `postMessage`) and
    /// their memory belongs to the returned [`Serialized`]. References to
    /// them inside `value` are kept, so they arrive as the same buffers.
    /// Buffers that `value` reaches but the list does not name are copied.
    ///
    /// A buffer cannot be transferred while a
    /// [`MutableBuffer`](crate::MutableBuffer) obtained from it is alive,
    /// since that handle would keep access to memory another thread may now
    /// own.
    ///
    /// If serialization fails, the buffers are left attached, unless script
    /// that ran during serialization (a getter, say) detached one of the
    /// listed buffers: the buffers listed before it are then already detached
    /// and their contents lost.
    pub fn serialize_with_transfer(
        &self,
        value: &Value<'_>,
        transfer_list: &Array<'_>,
    ) -> Result<Serialized> {
        same_runtime(self, value.rt)?;
        same_runtime(self, transfer_list.rt)?;
        let raw = unsafe {
            hermes__Runtime__SerializeWithTransfer(self.raw, &value.raw, transfer_list.pv)
        };
        self.serialized_result(raw, "Runtime::serialize_with_transfer")
    }

    /// Recreate, in this runtime, a value serialized with
    /// [`serialize_with_transfer`](Self::serialize_with_transfer), taking
    /// ownership of the transferred buffers.
    ///
    /// **Unstable**: needs the `jsi-unstable` feature.
    ///
    /// Returns an array whose first element is the value and whose remaining
    /// elements are the transferred `ArrayBuffer`s, in transfer-list order.
    ///
    /// `serialized` is consumed even if this fails, because the transferred
    /// memory can only be handed over once. Fails if `serialized` came from
    /// [`serialize`](Self::serialize), or if a
    /// [`MutableBuffer`](crate::MutableBuffer) of a transferred buffer is
    /// still alive.
    pub fn deserialize_with_transfer(&self, serialized: Serialized) -> Result<Array<'_>> {
        let pv = unsafe { hermes__Runtime__DeserializeWithTransfer(self.raw, serialized.raw) };
        Ok(Array {
            pv: handle_result(self, pv, "Runtime::deserialize_with_transfer")?,
            rt: self,
        })
    }
}
