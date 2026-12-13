//! Thread-affine destruction of Rust values owned by garbage-collected cells.
//!
//! Host-function closures, host objects and typed native state are freed by
//! GC finalizers. On builds with a concurrent collector (Hades on 64-bit
//! native targets) the old generation is swept on the collector's background
//! thread, so a finalizer can run there. None of these values are required to
//! be `Send`, so they must not be dropped on that thread.
//!
//! Each value is therefore boxed together with a handle to its runtime's
//! [`Home`]. A finalizer that runs on the runtime's thread drops the value in
//! place. One that runs anywhere else parks the box in the home's queue,
//! which the runtime's thread empties the next time it enters the runtime
//! through one of the [`drain`] points, and at the latest when the runtime
//! is dropped.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};

use libhermes_sys::HermesRt;

/// A value waiting to be dropped on its runtime's thread.
struct Parked(#[allow(dead_code)] Box<dyn Any>);

// SAFETY: a `Parked` is only moved between threads, never read or dropped
// anywhere but the thread that owns the runtime: `Home::drain` is only
// reachable from that thread. Every parked value holds an `Arc` of the home
// it is parked in, so a queue that is never drained is leaked, not dropped
// by whichever thread releases the last outside reference.
unsafe impl Send for Parked {}

/// The drop queue of one runtime.
pub(crate) struct Home {
    owner: ThreadId,
    parked: Mutex<Vec<Parked>>,
    /// Lets `drain` skip the lock when nothing is parked.
    has_parked: AtomicBool,
}

impl Home {
    fn park(&self, value: Box<dyn Any>) {
        let mut parked = self.parked.lock().unwrap_or_else(|e| e.into_inner());
        parked.push(Parked(value));
        self.has_parked.store(true, Ordering::Release);
    }

    fn drain(&self) {
        debug_assert_eq!(thread::current().id(), self.owner);
        // Dropping a value can release the last reference to further cells
        // only through the GC, never synchronously, but loop anyway so that a
        // finalizer racing with us is not left behind for long.
        while self.has_parked.swap(false, Ordering::AcqRel) {
            let batch = std::mem::take(&mut *self.parked.lock().unwrap_or_else(|e| e.into_inner()));
            // The lock is released: a destructor may take arbitrarily long.
            drop(batch);
        }
    }
}

thread_local! {
    /// Homes of the runtimes that live on this thread, by engine pointer.
    /// A `Runtime` is not `Send`, so its home is only looked up here.
    static HOMES: RefCell<HashMap<usize, Arc<Home>>> = RefCell::new(HashMap::new());
}

fn home_of(rt: *mut HermesRt) -> Arc<Home> {
    HOMES.with(|homes| {
        homes
            .borrow_mut()
            .entry(rt as usize)
            .or_insert_with(|| {
                Arc::new(Home {
                    owner: thread::current().id(),
                    parked: Mutex::new(Vec::new()),
                    has_parked: AtomicBool::new(false),
                })
            })
            .clone()
    })
}

fn existing_home(rt: *mut HermesRt) -> Option<Arc<Home>> {
    // `try_with`: a runtime may be dropped while thread-locals are being
    // destroyed.
    HOMES
        .try_with(|homes| homes.borrow().get(&(rt as usize)).cloned())
        .ok()
        .flatten()
}

/// Drop the values of `rt` that finalizers parked from other threads. Must
/// be called on the runtime's thread, outside of any engine call.
pub(crate) fn drain(rt: *mut HermesRt) {
    if let Some(home) = existing_home(rt) {
        home.drain();
    }
}

/// Forget `rt`, which has just been destroyed, and drop what its finalizers
/// parked. Every finalizer has run by now.
pub(crate) fn retire(rt: *mut HermesRt) {
    let home = HOMES
        .try_with(|homes| homes.borrow_mut().remove(&(rt as usize)))
        .ok()
        .flatten();
    if let Some(home) = home {
        home.drain();
    }
}

/// A value together with the home of the runtime that owns it. `value` comes
/// first, so a pointer to the box is also a pointer to the value.
#[repr(C)]
struct Homed<T> {
    value: T,
    home: Arc<Home>,
}

/// Box `value` for a GC-owned cell of `rt`. The pointer is valid as a `*T`
/// and must be released with [`release::<T>`], from any thread.
pub(crate) fn into_raw<T: 'static>(rt: *mut HermesRt, value: T) -> *mut c_void {
    let home = home_of(rt);
    // Creating a cell is a convenient, frequent point to catch up on drops.
    home.drain();
    Box::into_raw(Box::new(Homed { value, home })).cast()
}

/// Release a pointer made by [`into_raw::<T>`]: drop the value now if this
/// is the runtime's thread, and hand it over to that thread otherwise.
///
/// # Safety
/// `ptr` must come from `into_raw::<T>` and must not be used afterwards.
pub(crate) unsafe fn release<T: 'static>(ptr: *mut c_void) {
    let boxed = unsafe { Box::from_raw(ptr.cast::<Homed<T>>()) };
    if thread::current().id() == boxed.home.owner {
        drop(boxed);
    } else {
        let home = boxed.home.clone();
        home.park(boxed);
    }
}

// The tests park a value from a second thread, which wasm32-wasip3 does not
// support.
#[cfg(all(test, feature = "compiler", not(target_family = "wasm")))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::Runtime;

    struct Flag(Arc<AtomicBool>);

    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// Park a value from another thread, as a background finalizer would,
    /// then check that `enter` drops it.
    fn drained_by(enter: impl FnOnce(&Runtime)) {
        let rt = Runtime::new().unwrap();
        let dropped = Arc::new(AtomicBool::new(false));
        let ptr = super::into_raw(rt.raw, Flag(Arc::clone(&dropped))) as usize;
        std::thread::spawn(move || unsafe { super::release::<Flag>(ptr as *mut _) })
            .join()
            .unwrap();
        assert!(!dropped.load(Ordering::SeqCst), "dropped off-thread");
        enter(&rt);
        assert!(dropped.load(Ordering::SeqCst), "not drained");
    }

    #[test]
    fn eval_drains() {
        drained_by(|rt| {
            rt.eval("1").unwrap();
        });
    }

    #[test]
    fn eval_with_source_map_drains() {
        let map = br#"{"version":3,"sources":["in.js"],"names":[],"mappings":"AAAA"}"#;
        drained_by(|rt| {
            rt.eval_with_source_map("1", map, "out.js").unwrap();
        });
    }
}
