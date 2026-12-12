use std::any::Any;
use std::ffi::c_void;
use std::fmt;
use std::rc::Rc;

use libhermes_sys::*;

use crate::Runtime;
use crate::error::check_error;

/// A UUID naming one slot of per-runtime data (see [`Runtime::set_data`]).
///
/// Mirrors `jsi::UUID`. Keys are meant to be constants, generated once per
/// kind of data:
///
/// ```rust
/// use rusty_hermes::RuntimeDataKey;
///
/// // 7c0e1d2a-9b4f-4c1e-8a57-3f2b6d9e0c41
/// const COUNTERS: RuntimeDataKey =
///     RuntimeDataKey::new(0x7c0e1d2a, 0x9b4f, 0x4c1e, 0x8a57, 0x3f2b6d9e0c41);
/// assert_eq!(
///     COUNTERS,
///     RuntimeDataKey::from_u128(0x7c0e1d2a_9b4f_4c1e_8a57_3f2b6d9e0c41)
/// );
/// ```
///
/// Two UUIDs are reserved by the engine and cannot be keys: the nil UUID and
/// `ffffffff-ffff-ffff-ffff-0fffffffffff`. Constructing either panics, which
/// is a compile error for a `const` key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RuntimeDataKey(u128);

impl RuntimeDataKey {
    /// Hermes keeps runtime data in a map that uses these two UUIDs as its
    /// empty and tombstone markers.
    const RESERVED: [u128; 2] = [0, 0xffffffff_ffff_ffff_ffff_0fffffffffff];

    /// Build a key from the five fields of a UUID written as
    /// `time_low-time_mid-time_high_and_version-variant_and_clock_seq-node`.
    ///
    /// # Panics
    /// If `node` does not fit in 48 bits, or the UUID is reserved.
    pub const fn new(
        time_low: u32,
        time_mid: u16,
        time_high_and_version: u16,
        variant_and_clock_seq: u16,
        node: u64,
    ) -> Self {
        assert!(node >> 48 == 0, "UUID node must fit in 48 bits");
        Self::from_u128(
            (time_low as u128) << 96
                | (time_mid as u128) << 80
                | (time_high_and_version as u128) << 64
                | (variant_and_clock_seq as u128) << 48
                | node as u128,
        )
    }

    /// Build a key from a UUID as one 128-bit number.
    ///
    /// # Panics
    /// If the UUID is reserved.
    pub const fn from_u128(uuid: u128) -> Self {
        assert!(
            uuid != Self::RESERVED[0] && uuid != Self::RESERVED[1],
            "UUID is reserved by Hermes and cannot be a runtime data key"
        );
        RuntimeDataKey(uuid)
    }

    /// The UUID as one 128-bit number.
    pub const fn as_u128(self) -> u128 {
        self.0
    }

    /// The upper and lower 64 bits, as the binding takes them.
    const fn halves(self) -> (u64, u64) {
        ((self.0 >> 64) as u64, self.0 as u64)
    }
}

impl fmt::Display for RuntimeDataKey {
    /// The usual `8-4-4-4-12` form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = self.0;
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            (v >> 96) as u32,
            (v >> 80) as u16,
            (v >> 64) as u16,
            (v >> 48) as u16,
            v & 0xffff_ffff_ffff,
        )
    }
}

impl fmt::Debug for RuntimeDataKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RuntimeDataKey({self})")
    }
}

// -- typed runtime data ---------------------------------------------------------

type TypedData = Rc<dyn Any>;

unsafe extern "C" fn typed_data_deleter(data: *mut c_void) {
    drop(unsafe { Box::from_raw(data as *mut TypedData) });
}

impl Runtime {
    /// Store a Rust value in this runtime under `key`, replacing the value
    /// already there, if any.
    ///
    /// This is the place for state shared by several host functions, which
    /// only receive a `&Runtime`: store it once and read it back with
    /// [`data`](Self::data).
    ///
    /// The runtime owns the value. It is dropped when another value is set
    /// under the same key or when the runtime is dropped, unless an `Rc`
    /// returned by [`data`](Self::data) still holds it, in which case it
    /// lives until the last one is gone. A replaced value is dropped after
    /// the new one is in place.
    ///
    /// ```rust,no_run
    /// use std::cell::Cell;
    /// use rusty_hermes::{Function, Runtime, RuntimeDataKey, Value};
    ///
    /// const CALLS: RuntimeDataKey =
    ///     RuntimeDataKey::new(0x7c0e1d2a, 0x9b4f, 0x4c1e, 0x8a57, 0x3f2b6d9e0c41);
    ///
    /// let rt = Runtime::new().unwrap();
    /// rt.set_data(CALLS, Cell::new(0u32));
    /// let tick = Function::from_closure(&rt, "tick", 0, |rt, _this, _args| {
    ///     let calls = rt.data::<Cell<u32>>(CALLS).unwrap();
    ///     calls.set(calls.get() + 1);
    ///     Ok(Value::undefined(rt))
    /// }).unwrap();
    /// rt.global().set("tick", tick).unwrap();
    /// rt.eval("tick(); tick()").unwrap();
    /// assert_eq!(rt.data::<Cell<u32>>(CALLS).unwrap().get(), 2);
    /// ```
    ///
    /// # Panics
    /// If the engine cannot allocate the entry.
    pub fn set_data<T: 'static>(&self, key: RuntimeDataKey, value: T) {
        let boxed: Box<TypedData> = Box::new(Rc::new(value));
        let (hi, lo) = key.halves();
        // The binding owns the box from here on, also when it fails.
        let ok = unsafe {
            hermes__Runtime__SetData(
                self.raw,
                hi,
                lo,
                Box::into_raw(boxed) as *mut c_void,
                typed_data_deleter,
            )
        };
        if !ok {
            let err = match check_error(self.raw) {
                Err(e) => e.to_string(),
                Ok(()) => "unknown error".to_string(),
            };
            panic!("rusty_hermes: set_data failed: {err}");
        }
    }

    /// Get the Rust value stored under `key` with
    /// [`set_data`](Self::set_data), if there is one and it has type `T`.
    pub fn data<T: 'static>(&self, key: RuntimeDataKey) -> Option<Rc<T>> {
        let (hi, lo) = key.halves();
        let data = crate::error::clear_pending(self.raw, unsafe {
            hermes__Runtime__GetDataIf(self.raw, hi, lo, typed_data_deleter)
        });
        if data.is_null() {
            return None;
        }
        // Only `set_data` stores entries with `typed_data_deleter`, so `data`
        // points to a live `TypedData`. Nothing runs between reading the
        // pointer and cloning the `Rc`.
        let data = unsafe { &*(data as *const TypedData) };
        data.clone().downcast::<T>().ok()
    }
}
