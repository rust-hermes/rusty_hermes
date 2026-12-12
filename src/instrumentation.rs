//! Heap and profiler instrumentation (`jsi::Instrumentation`).
//!
//! [`Runtime::collect_garbage`], [`Runtime::heap_info`] and
//! [`Runtime::create_heap_snapshot`] live next to the runtime itself; the
//! rest of the interface is here.

use std::any::Any;
use std::ffi::{c_char, c_void};
use std::io;
use std::time::Duration;

use libhermes_sys::*;

use crate::error::{Error, Result, discard_pending_error};
use crate::{Runtime, string};

/// What to include in a heap snapshot (`jsi::Instrumentation::HeapSnapshotOptions`).
///
/// ```rust
/// use rusty_hermes::HeapSnapshotOptions;
///
/// let options = HeapSnapshotOptions::new().capture_numeric_value(true);
/// assert!(options.captures_numeric_value());
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapSnapshotOptions {
    capture_numeric_value: bool,
}

impl HeapSnapshotOptions {
    /// The default options: numeric values are not captured.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record the value of every number in the snapshot, as a node of its
    /// own. Default: `false`.
    pub fn capture_numeric_value(mut self, v: bool) -> Self {
        self.capture_numeric_value = v;
        self
    }

    /// Whether numeric values are captured.
    pub fn captures_numeric_value(&self) -> bool {
        self.capture_numeric_value
    }
}

/// One entry of a heap object tracking update, passed to the callback of
/// [`Runtime::start_tracking_heap_object_stack_traces`].
///
/// A fragment is the set of all objects allocated within one time slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapStatsUpdate {
    /// Index of the fragment this entry describes.
    pub fragment_index: u64,
    /// Number of live objects in the fragment.
    pub num_objects: u64,
    /// Number of bytes those objects use.
    pub num_bytes: u64,
}

/// The writer behind a [`HermesWriteCallback`], and what went wrong in it.
struct WriteSink<W> {
    writer: W,
    error: Option<io::Error>,
    panic: Option<Box<dyn Any + Send>>,
}

unsafe extern "C" fn write_trampoline<W: io::Write>(
    data: *const c_char,
    len: usize,
    user_data: *mut c_void,
) -> bool {
    // SAFETY: `user_data` is the `WriteSink<W>` that `write_with` keeps alive
    // and does not touch for the duration of the FFI call.
    let sink = unsafe { &mut *(user_data as *mut WriteSink<W>) };
    if len == 0 {
        return true;
    }
    // SAFETY: the binding passes a valid buffer of `len` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) };
    // A panic must not unwind into the engine: park it and report a failure,
    // which stops further writes. `write_with` resumes it.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sink.writer.write_all(bytes)
    })) {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            sink.error = Some(e);
            false
        }
        Err(p) => {
            sink.panic = Some(p);
            false
        }
    }
}

/// Run an engine call that streams its output through a write callback into
/// `writer`, then flush the writer.
///
/// An I/O error from the writer is returned as [`Error::RuntimeError`]; a
/// panic in the writer is resumed once the engine call has returned.
fn write_with<W: io::Write>(
    rt: &Runtime,
    writer: W,
    call: impl FnOnce(HermesWriteCallback, *mut c_void) -> bool,
) -> Result<()> {
    let mut sink = WriteSink {
        writer,
        error: None,
        panic: None,
    };
    let ok = call(
        write_trampoline::<W>,
        &mut sink as *mut WriteSink<W> as *mut c_void,
    );
    if let Some(p) = sink.panic {
        unsafe { discard_pending_error(rt.raw) };
        std::panic::resume_unwind(p);
    }
    if let Some(e) = sink.error {
        unsafe { discard_pending_error(rt.raw) };
        return Err(write_error(e));
    }
    crate::error::check_ok(rt.raw, ok, "writing instrumentation output")?;
    sink.writer.flush().map_err(write_error)
}

fn write_error(e: io::Error) -> Error {
    Error::RuntimeError(format!("write failed: {e}"))
}

type HeapFragmentFn = dyn Fn(u64, Duration, &[HeapStatsUpdate]);

unsafe extern "C" fn heap_fragment_trampoline(
    last_seen_object_id: u64,
    timestamp_us: u64,
    stats: *const HermesHeapStatsUpdate,
    stats_len: usize,
    user_data: *mut c_void,
) -> bool {
    // SAFETY: `user_data` is the `Box<Box<HeapFragmentFn>>` leaked by
    // `start_tracking_heap_object_stack_traces`; the binding keeps it alive
    // until `heap_fragment_finalizer` runs.
    let f = unsafe { &**(user_data as *const Box<HeapFragmentFn>) };
    let stats: Vec<HeapStatsUpdate> = if stats_len == 0 {
        Vec::new()
    } else {
        // SAFETY: the binding passes a valid array of `stats_len` entries.
        unsafe { std::slice::from_raw_parts(stats, stats_len) }
            .iter()
            .map(|s| HeapStatsUpdate {
                fragment_index: s.fragment_index,
                num_objects: s.num_objects,
                num_bytes: s.num_bytes,
            })
            .collect()
    };
    // A panic must not unwind into the engine. Reporting a failure makes the
    // binding stop calling us and fail the eventual stop call.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        f(
            last_seen_object_id,
            Duration::from_micros(timestamp_us),
            &stats,
        )
    }))
    .is_ok()
}

unsafe extern "C" fn heap_fragment_finalizer(user_data: *mut c_void) {
    // SAFETY: called exactly once with the pointer leaked by
    // `start_tracking_heap_object_stack_traces`.
    drop(unsafe { Box::from_raw(user_data as *mut Box<HeapFragmentFn>) });
}

/// Heap and profiler instrumentation.
///
/// Heap snapshots, heap sampling and heap object tracking need an engine
/// built with the `memory-instrumentation` cargo feature. Without it these
/// methods exist but return an error.
impl Runtime {
    /// The GC statistics recorded so far, or an empty string unless the
    /// runtime was created with
    /// [`record_gc_stats(true)`](crate::RuntimeConfigBuilder::record_gc_stats).
    ///
    /// The text is the line `GC stats:` followed by a pretty-printed JSON
    /// object: the outermost fields `type` (`"hermes"`) and `version`, and
    /// the sections `runtime`, `heapInfo`, `general` and `specific` with
    /// statistics accumulated over the lifetime of the runtime. A debug build
    /// of the engine (`hermes-debug` feature) appends an array census after
    /// the object, so cut the JSON out rather than parsing the whole string.
    ///
    /// ```rust,no_run
    /// use rusty_hermes::{Runtime, RuntimeConfig};
    ///
    /// let config = RuntimeConfig::builder().record_gc_stats(true).build();
    /// let rt = Runtime::with_config(config).unwrap();
    /// rt.collect_garbage("example").unwrap();
    /// assert!(rt.recorded_gc_stats().unwrap().contains("\"numCollections\""));
    /// ```
    pub fn recorded_gc_stats(&self) -> Result<String> {
        string::read_utf8(self.raw, "reading GC stats", |len| unsafe {
            hermes__Runtime__GetRecordedGCStatsAlloc(self.raw, len)
        })
    }

    /// Write a heap snapshot (Chrome `.heapsnapshot` format) to `path`, with
    /// control over what is captured.
    ///
    /// Requires the `memory-instrumentation` feature; fails without it.
    pub fn create_heap_snapshot_with_options(
        &self,
        path: &str,
        options: HeapSnapshotOptions,
    ) -> Result<()> {
        let ok = unsafe {
            hermes__Runtime__CreateSnapshotToFile(
                self.raw,
                path.as_ptr().cast(),
                path.len(),
                options.capture_numeric_value,
            )
        };
        crate::error::check_ok(self.raw, ok, "create_heap_snapshot_with_options")?;
        Ok(())
    }

    /// Write a heap snapshot (Chrome `.heapsnapshot` format) to `writer`.
    ///
    /// The snapshot arrives in chunks as the engine produces it, so it is
    /// never held in memory as a whole; wrap a file in a
    /// [`BufWriter`](std::io::BufWriter). The writer is flushed at the end. It
    /// runs while the engine walks the heap and must not use this runtime. If
    /// it fails, the rest of the snapshot is discarded and the error is
    /// returned as [`Error::RuntimeError`].
    ///
    /// Requires the `memory-instrumentation` feature; fails without it.
    pub fn write_heap_snapshot<W: io::Write>(
        &self,
        writer: W,
        options: HeapSnapshotOptions,
    ) -> Result<()> {
        write_with(self, writer, |cb, user_data| unsafe {
            hermes__Runtime__CreateSnapshotToStream(
                self.raw,
                options.capture_numeric_value,
                cb,
                user_data,
            )
        })
    }

    /// Start the sampling heap profiler: about every `sampling_interval`
    /// allocated bytes (the mean of a Poisson distribution) the allocating
    /// stack is sampled. Collect the result with
    /// [`stop_heap_sampling`](Self::stop_heap_sampling).
    ///
    /// Fails if sampling is already active, or while
    /// [heap object tracking](Self::start_tracking_heap_object_stack_traces)
    /// is: the engine shares state between the two.
    ///
    /// Requires the `memory-instrumentation` feature; fails without it.
    pub fn start_heap_sampling(&self, sampling_interval: usize) -> Result<()> {
        let ok = unsafe { hermes__Runtime__StartHeapSampling(self.raw, sampling_interval) };
        crate::error::check_ok(self.raw, ok, "start_heap_sampling")?;
        Ok(())
    }

    /// Stop the sampling heap profiler and write its profile to `writer`, as
    /// JSON in the Chrome sampling heap profile format (`.heapprofile`).
    ///
    /// Fails if sampling is not active. The writer is treated as in
    /// [`write_heap_snapshot`](Self::write_heap_snapshot); sampling is stopped
    /// even if it fails.
    pub fn stop_heap_sampling<W: io::Write>(&self, writer: W) -> Result<()> {
        write_with(self, writer, |cb, user_data| unsafe {
            hermes__Runtime__StopHeapSampling(self.raw, cb, user_data)
        })
    }

    /// Start recording the JS stack trace of every heap allocation. Heap
    /// snapshots taken afterwards include the traces, also once tracking has
    /// been stopped.
    ///
    /// `callback` is invoked with the id of the most recently allocated
    /// object, the time since tracking started, and the fragments that
    /// changed since the previous call: once right away with the objects
    /// that already exist, then every so often as objects are allocated, and
    /// a last time when tracking stops. It is dropped when tracking stops or
    /// the runtime is dropped, whichever comes first.
    ///
    /// The callback runs on the runtime's thread in the middle of an
    /// allocation, so it **must not use the runtime** (or any handle to it);
    /// record what it receives and act on it later. If it panics, the panic
    /// is caught, the callback is not invoked again, and
    /// [`stop_tracking_heap_object_stack_traces`](Self::stop_tracking_heap_object_stack_traces)
    /// returns an error.
    ///
    /// Fails if tracking is already active, or while
    /// [heap sampling](Self::start_heap_sampling) is.
    ///
    /// Requires the `memory-instrumentation` feature; fails without it.
    ///
    /// ```rust,no_run
    /// use std::{cell::Cell, rc::Rc};
    /// use rusty_hermes::Runtime;
    ///
    /// let rt = Runtime::new().unwrap();
    /// let last_id = Rc::new(Cell::new(0));
    /// let seen = last_id.clone();
    /// rt.start_tracking_heap_object_stack_traces(move |id, _elapsed, _fragments| seen.set(id))
    ///     .unwrap();
    /// rt.eval("globalThis.xs = [{}, {}, {}]").unwrap();
    /// rt.stop_tracking_heap_object_stack_traces().unwrap();
    /// assert!(last_id.get() > 0);
    /// ```
    pub fn start_tracking_heap_object_stack_traces<F>(&self, callback: F) -> Result<()>
    where
        F: Fn(u64, Duration, &[HeapStatsUpdate]) + 'static,
    {
        let boxed: Box<Box<HeapFragmentFn>> = Box::new(Box::new(callback));
        let user_data = Box::into_raw(boxed) as *mut c_void;
        // The binding owns `user_data` from here on and runs the finalizer
        // exactly once, also when starting fails.
        let ok = unsafe {
            hermes__Runtime__StartTrackingHeapObjectStackTraces(
                self.raw,
                Some(heap_fragment_trampoline),
                user_data,
                Some(heap_fragment_finalizer),
            )
        };
        crate::error::check_ok(self.raw, ok, "start_tracking_heap_object_stack_traces")?;
        Ok(())
    }

    /// Stop recording allocation stack traces and drop the callback, after
    /// invoking it one last time.
    ///
    /// Fails if tracking is not active, or if the callback panicked at some
    /// point; tracking is stopped in the latter case too.
    pub fn stop_tracking_heap_object_stack_traces(&self) -> Result<()> {
        let ok = unsafe { hermes__Runtime__StopTrackingHeapObjectStackTraces(self.raw) };
        crate::error::check_ok(self.raw, ok, "stop_tracking_heap_object_stack_traces")?;
        Ok(())
    }

    /// Flush the trace of bridge traffic and return the name of its file.
    ///
    /// **Always fails on this runtime.** Bridge traffic is only traced by
    /// Hermes' `TracingRuntime` decorator, which this crate does not wrap;
    /// the method exists for parity with `jsi::Instrumentation`.
    pub fn flush_and_disable_bridge_traffic_trace(&self) -> Result<String> {
        string::read_utf8(
            self.raw,
            "flushing the bridge traffic trace",
            |len| unsafe { hermes__Runtime__FlushAndDisableBridgeTrafficTraceAlloc(self.raw, len) },
        )
    }

    /// Write the basic block profile trace to the file at `path`.
    ///
    /// **Always fails with the engine this crate builds.** It needs Hermes
    /// compiled with `HERMESVM_PROFILER_BB`, which no cargo feature turns on;
    /// the method exists for parity with `jsi::Instrumentation`.
    pub fn write_basic_block_profile_trace_to_file(&self, path: &str) -> Result<()> {
        let ok = unsafe {
            hermes__Runtime__WriteBasicBlockProfileTraceToFile(
                self.raw,
                path.as_ptr().cast(),
                path.len(),
            )
        };
        crate::error::check_ok(self.raw, ok, "write_basic_block_profile_trace_to_file")?;
        Ok(())
    }

    /// Write per-opcode execution statistics to `writer`.
    ///
    /// **Always fails with the engine this crate builds.** It needs Hermes
    /// compiled with `HERMESVM_PROFILER_OPCODE`, which no cargo feature turns
    /// on; the method exists for parity with `jsi::Instrumentation`.
    pub fn dump_opcode_stats<W: io::Write>(&self, writer: W) -> Result<()> {
        write_with(self, writer, |cb, user_data| unsafe {
            hermes__Runtime__DumpOpcodeStats(self.raw, cb, user_data)
        })
    }

    /// Write the symbols of the external profiler to the file at `path`.
    ///
    /// **Always fails.** Hermes no longer has an external profiler and
    /// implements this by throwing; the method exists for parity with
    /// `jsi::Instrumentation`.
    pub fn dump_profiler_symbols_to_file(&self, path: &str) -> Result<()> {
        let ok = unsafe {
            hermes__Runtime__DumpProfilerSymbolsToFile(self.raw, path.as_ptr().cast(), path.len())
        };
        crate::error::check_ok(self.raw, ok, "dump_profiler_symbols_to_file")?;
        Ok(())
    }
}
