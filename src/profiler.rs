//! The sampling profiler.

use libhermes_sys::*;

use crate::error::{self, Error, Result};
use crate::{Runtime, string};

impl Runtime {
    /// Register this runtime for sampling profiler data collection.
    pub fn register_for_profiling(&self) {
        unsafe { hermes__Runtime__RegisterForProfiling(self.raw) }
        unsafe { error::discard_pending_error(self.raw) };
    }

    /// Unregister this runtime from sampling profiler data collection.
    pub fn unregister_for_profiling(&self) {
        unsafe { hermes__Runtime__UnregisterForProfiling(self.raw) }
        unsafe { error::discard_pending_error(self.raw) };
    }

    /// Serialize this runtime's sampled stack traces in the format of the
    /// Chrome DevTools `Profiler.stop` result.
    ///
    /// Fails unless the runtime is registered for profiling (see
    /// [`register_for_profiling`](Self::register_for_profiling)), and where
    /// the engine was built without the sampling profiler, as on WebAssembly.
    pub fn sampled_trace_to_devtools_json(&self) -> Result<String> {
        string::read_utf8(self.raw, "sampled trace serialization", |len| unsafe {
            hermes__Runtime__SampledTraceToDevToolsJSONAlloc(self.raw, len)
        })
    }

    /// Enable the sampling profiler globally.
    ///
    /// Fails if the engine was built without the profiler, as on WebAssembly.
    pub fn enable_sampling_profiler() -> Result<()> {
        Self::enable_sampling_profiler_with_rate(100.0)
    }

    /// Enable the sampling profiler globally, sampling at a mean of `hz`
    /// samples per second.
    ///
    /// [`enable_sampling_profiler`](Self::enable_sampling_profiler) uses
    /// 100 Hz. The call is ignored, and still succeeds, while the profiler
    /// is already enabled: disable it first to change the rate. The
    /// achievable rate is bounded by the platform's timer resolution.
    ///
    /// Fails if `hz` is not a finite positive number whose period `1 / hz`
    /// is also finite, because Hermes does not validate the rate, or if the
    /// engine was built without the profiler, as on WebAssembly.
    pub fn enable_sampling_profiler_with_rate(hz: f64) -> Result<()> {
        if !(hz.is_finite() && hz > 0.0 && (1.0 / hz).is_finite()) {
            return Err(Error::InvalidArgument(format!(
                "sampling profiler rate must be finite and positive, got {hz}"
            )));
        }
        if unsafe { hermes__EnableSamplingProfilerHz(hz) } {
            Ok(())
        } else {
            Err(Error::RuntimeError(
                "Hermes was built without the sampling profiler".into(),
            ))
        }
    }

    /// Disable the sampling profiler globally.
    pub fn disable_sampling_profiler() {
        unsafe { hermes__DisableSamplingProfiler() }
    }

    /// Dump the sampled profiler trace to a file.
    pub fn dump_sampled_trace_to_file(filename: &str) -> Result<()> {
        let c_str = std::ffi::CString::new(filename)
            .map_err(|_| Error::InvalidArgument("filename contains a NUL byte".into()))?;
        if unsafe { hermes__DumpSampledTraceToFile(c_str.as_ptr()) } {
            Ok(())
        } else {
            Err(Error::RuntimeError(format!(
                "failed to write the sampled trace to {filename}"
            )))
        }
    }

    /// Dump the sampled profiler trace of every registered runtime as a
    /// string, in the same Chrome trace format as
    /// [`dump_sampled_trace_to_file`](Self::dump_sampled_trace_to_file).
    ///
    /// Fails if the engine was built without the profiler, as on WebAssembly.
    pub fn dump_sampled_trace() -> Result<String> {
        let mut len = 0usize;
        let ptr = unsafe { hermes__DumpSampledTraceAlloc(&mut len) };
        if ptr.is_null() {
            return Err(Error::RuntimeError(
                "failed to dump the sampled trace".into(),
            ));
        }
        let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
        let trace = String::from_utf8_lossy(bytes).into_owned();
        unsafe { hermes__Free(ptr.cast()) };
        Ok(trace)
    }
}
