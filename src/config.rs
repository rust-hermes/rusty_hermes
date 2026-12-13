//! Runtime configuration and its builder.

use std::ffi::c_void;
use std::marker::PhantomData;

use libhermes_sys::*;

use crate::error::{Error, Result};

/// Configuration options for creating a Hermes runtime.
///
/// Use the builder pattern to customize the runtime. Defaults are read from
/// the engine, so [`RuntimeConfig::default`] matches [`Runtime::new`](crate::Runtime::new).
///
/// ```rust,no_run
/// use rusty_hermes::{Runtime, RuntimeConfig};
///
/// let config = RuntimeConfig::builder()
///     .enable_eval(false)
///     .max_heap_size(64 << 20)
///     .build();
/// let rt = Runtime::with_config(config).unwrap();
/// ```
pub struct RuntimeConfig {
    pub(crate) raw: HermesRuntimeConfig,
    pub(crate) gc_name: Option<String>,
    pub(crate) tripwire: Option<Box<TripwireFn>>,
}

impl RuntimeConfig {
    /// Create a builder with the engine's defaults.
    pub fn builder() -> RuntimeConfigBuilder {
        let mut raw = std::mem::MaybeUninit::<HermesRuntimeConfig>::uninit();
        unsafe { hermes__RuntimeConfig__Default(raw.as_mut_ptr()) };
        RuntimeConfigBuilder(RuntimeConfig {
            raw: unsafe { raw.assume_init() },
            gc_name: None,
            tripwire: None,
        })
    }

    /// Hermes's hardened configuration (`hardenedHermesRuntimeConfig()`), a
    /// starting point for running untrusted JavaScript.
    ///
    /// The values come from the engine, so they follow upstream. At the
    /// pinned Hermes version it turns off `eval()` / `Function()` and
    /// `Proxy` / `Reflect`, cuts `HermesInternal` down to the few methods
    /// the engine itself needs, and turns on memory layout randomization.
    /// Re-enable what you need with [`into_builder`](Self::into_builder):
    ///
    /// ```rust,no_run
    /// use rusty_hermes::{Runtime, RuntimeConfig};
    ///
    /// let config = RuntimeConfig::hardened()
    ///     .into_builder()
    ///     .es6_proxy(true)
    ///     .max_heap_size(64 << 20)
    ///     .build();
    /// let rt = Runtime::with_config(config).unwrap();
    /// ```
    pub fn hardened() -> RuntimeConfig {
        let mut raw = std::mem::MaybeUninit::<HermesRuntimeConfig>::uninit();
        unsafe { hermes__RuntimeConfig__Hardened(raw.as_mut_ptr()) };
        RuntimeConfig {
            raw: unsafe { raw.assume_init() },
            gc_name: None,
            tripwire: None,
        }
    }

    /// Turn this configuration back into a builder to adjust it further.
    pub fn into_builder(self) -> RuntimeConfigBuilder {
        RuntimeConfigBuilder(self)
    }
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self::builder().build()
    }
}

/// How source code is compiled to bytecode (mirrors Hermes's
/// `CompilationMode`). See [`RuntimeConfigBuilder::compilation_mode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CompilationMode {
    /// Compile small sources eagerly and large ones lazily, function by
    /// function, as they are first called. The engine default.
    #[default]
    Smart,
    /// Compile everything up front.
    ForceEager,
    /// Compile every function lazily, whatever the size of the source.
    ForceLazy,
}

/// How aggressively the GC returns unused memory to the OS (mirrors Hermes's
/// `ReleaseUnused`). See [`RuntimeConfigBuilder::release_unused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReleaseUnused {
    /// Do not release unused memory.
    None,
    /// Release unused old-generation memory on full collections. The engine
    /// default.
    #[default]
    Old,
    /// Also release young-generation memory, on full collections only.
    YoungOnFull,
    /// Also release young-generation memory on young-generation collections.
    YoungAlways,
}

/// Passed to a GC tripwire callback when it fires. See
/// [`RuntimeConfigBuilder::gc_tripwire`].
pub struct TripwireContext<'a> {
    raw: *mut HermesGCTripwireContext,
    _marker: PhantomData<&'a mut ()>,
}

impl TripwireContext<'_> {
    /// Write a heap snapshot (Chrome `.heapsnapshot` format) to `path`.
    ///
    /// Fails unless the engine was built with memory instrumentation (the
    /// `memory-instrumentation` cargo feature). No collection is run first,
    /// but the tripwire fires just after one.
    pub fn create_snapshot_to_file(&self, path: &str) -> Result<()> {
        let code = unsafe {
            hermes__GCTripwireContext__CreateSnapshotToFile(
                self.raw,
                path.as_ptr().cast(),
                path.len(),
            )
        };
        if code == 0 {
            Ok(())
        } else {
            Err(Error::io(
                format_args!("failed to write a heap snapshot to {path}"),
                &std::io::Error::from_raw_os_error(code),
            ))
        }
    }
}

impl std::fmt::Debug for TripwireContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TripwireContext({:?})", self.raw)
    }
}

type TripwireFn = Box<dyn FnMut(&TripwireContext<'_>) + Send>;

pub(crate) unsafe extern "C" fn tripwire_trampoline(
    ctx: *mut HermesGCTripwireContext,
    user_data: *mut c_void,
) {
    let callback = unsafe { &mut *(user_data as *mut TripwireFn) };
    let ctx = TripwireContext {
        raw: ctx,
        _marker: PhantomData,
    };
    // This runs in the middle of a collection, where no JS error can be
    // raised, so a panic is contained and dropped instead of unwinding into
    // the engine.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(&ctx)));
}

pub(crate) unsafe extern "C" fn tripwire_finalizer(user_data: *mut c_void) {
    drop(unsafe { Box::from_raw(user_data as *mut TripwireFn) });
}

/// Builder for [`RuntimeConfig`].
pub struct RuntimeConfigBuilder(RuntimeConfig);

impl RuntimeConfigBuilder {
    /// Allow `eval()` and the `Function()` constructor. Default: `true`.
    pub fn enable_eval(mut self, v: bool) -> Self {
        self.0.raw.enable_eval = v;
        self
    }

    /// Enable ES6 Proxy support. Default: `true`.
    pub fn es6_proxy(mut self, v: bool) -> Self {
        self.0.raw.es6_proxy = v;
        self
    }

    /// Enable ECMA-402 Intl APIs. Default: `true`.
    ///
    /// Only effective when the engine was built with Intl support (the
    /// `intl` cargo feature, Apple platforms only); otherwise no `Intl`
    /// object exists regardless of this flag.
    pub fn intl(mut self, v: bool) -> Self {
        self.0.raw.intl = v;
        self
    }

    /// Enable generator support. Default: `true`.
    pub fn enable_generator(mut self, v: bool) -> Self {
        self.0.raw.enable_generator = v;
        self
    }

    /// Enable ES6 block scoping semantics. Default: `false`.
    pub fn enable_block_scoping(mut self, v: bool) -> Self {
        self.0.raw.enable_block_scoping = v;
        self
    }

    /// Enable the `HermesInternal` object. Default: `true`.
    pub fn enable_hermes_internal(mut self, v: bool) -> Self {
        self.0.raw.enable_hermes_internal = v;
        self
    }

    /// Enable HermesInternal test methods. Default: `false`.
    pub fn enable_hermes_internal_test_methods(mut self, v: bool) -> Self {
        self.0.raw.enable_hermes_internal_test_methods = v;
        self
    }

    /// Maximum number of registers. Default: `131072` (128K).
    pub fn max_num_registers(mut self, v: u32) -> Self {
        self.0.raw.max_num_registers = v;
        self
    }

    /// Enable JIT compilation. Default: `false`.
    pub fn enable_jit(mut self, v: bool) -> Self {
        self.0.raw.enable_jit = v;
        self
    }

    /// Force JIT compilation on all functions. Default: `false`.
    pub fn force_jit(mut self, v: bool) -> Self {
        self.0.raw.force_jit = v;
        self
    }

    /// JIT compilation threshold (number of calls before JIT'ing). Default: `32`.
    pub fn jit_threshold(mut self, v: u32) -> Self {
        self.0.raw.jit_threshold = v;
        self
    }

    /// JIT memory limit in bytes. Default: `33554432` (32 MiB).
    pub fn jit_memory_limit(mut self, v: u32) -> Self {
        self.0.raw.jit_memory_limit = v;
        self
    }

    /// Enable async generators in eval. Default: `false`.
    pub fn enable_async_generators(mut self, v: bool) -> Self {
        self.0.raw.enable_async_generators = v;
        self
    }

    /// Eagerly read bytecode into page cache (0-100). Default: `0`.
    pub fn bytecode_warmup_percent(mut self, v: u32) -> Self {
        self.0.raw.bytecode_warmup_percent = v;
        self
    }

    /// Randomize stack placement, etc. Default: `false`.
    pub fn randomize_memory_layout(mut self, v: bool) -> Self {
        self.0.raw.randomize_memory_layout = v;
        self
    }

    /// Schedule garbage collection for idle time through the runtime's
    /// [`EventLoopControl`](crate::EventLoopControl). Has no effect until one is installed with
    /// [`Runtime::set_event_loop_control`](crate::Runtime::set_event_loop_control). Default: `false`.
    pub fn idle_time_gc(mut self, v: bool) -> Self {
        self.0.raw.idle_time_gc = v;
        self
    }

    /// Emit async break checks into code compiled from source. Default:
    /// `true`.
    ///
    /// Despite the upstream name (`AsyncBreakCheckInEval`), this covers all
    /// source the runtime compiles: [`Runtime::eval`](crate::Runtime::eval),
    /// [`Runtime::prepare_javascript`](crate::Runtime::prepare_javascript) and JS `eval()` / `Function()`. The
    /// checks are the only points where [`Runtime::watch_time_limit`](crate::Runtime::watch_time_limit) and
    /// [`InterruptHandle::trigger_timeout`](crate::InterruptHandle::trigger_timeout) can stop running code, so with
    /// `false` neither can interrupt code compiled from source (a
    /// `while (true) {}` then runs forever). Precompiled bytecode is not
    /// affected either way: it is interruptible only if it was compiled with
    /// the checks (`hermesc -emit-async-break-check`).
    ///
    /// On WASI the time limit is polled from the same checks, so the same
    /// coupling applies there.
    pub fn async_break_check_in_eval(mut self, v: bool) -> Self {
        self.0.raw.async_break_check_in_eval = v;
        self
    }

    /// Run the optimizer on code compiled by JS `eval()` and `Function()`.
    /// Default: `false`.
    pub fn optimized_eval(mut self, v: bool) -> Self {
        self.0.raw.optimized_eval = v;
        self
    }

    /// Verify the IR generated for JS `eval()` and `Function()`. A compiler
    /// debugging aid. Default: `false`.
    pub fn verify_eval_ir(mut self, v: bool) -> Self {
        self.0.raw.verify_eval_ir = v;
        self
    }

    /// Bytes of native stack that must remain free; below that the engine
    /// reports a stack overflow as a JS `RangeError`. Default: `65536`
    /// (64 KiB).
    ///
    /// Lowering it lets native code called near the limit (host functions
    /// included) run out of real stack and crash the process.
    pub fn native_stack_gap(mut self, bytes: u32) -> Self {
        self.0.raw.native_stack_gap = bytes;
        self
    }

    /// Register the runtime with the sampling profiler as it is created, as
    /// if by [`Runtime::register_for_profiling`](crate::Runtime::register_for_profiling). Ignored where the engine
    /// has no sampling profiler, as on WebAssembly. Default: `false`.
    pub fn enable_sample_profiling(mut self, v: bool) -> Self {
        self.0.raw.enable_sample_profiling = v;
        self
    }

    /// Track which pages of bytecode files are read (signal-based, slows
    /// execution down). Default: `false`.
    ///
    /// Upstream only implements the tracker in builds with Meta's `sigmux`
    /// library, which the open-source engine built by this crate lacks, so
    /// here the flag is accepted but records nothing.
    pub fn track_io(mut self, v: bool) -> Self {
        self.0.raw.track_io = v;
        self
    }

    /// Raw VM experiment flags, a bit set from `hermes/VM/VMExperiments.h`
    /// (for example `1 << 7`, `VerifyBytecodeChecksum`). Default: `0`.
    ///
    /// The bits are engine internals and change between Hermes versions.
    /// The `IdleTimeGC` bit is controlled by
    /// [`idle_time_gc`](Self::idle_time_gc), which is combined with these
    /// flags.
    pub fn vm_experiment_flags(mut self, flags: u32) -> Self {
        self.0.raw.vm_experiment_flags = flags;
        self
    }

    /// How many times the JIT may recompile one function; `0` disables
    /// recompilation and values above 255 are treated as 255. Default: `2`.
    pub fn jit_max_recompiles(mut self, v: u32) -> Self {
        self.0.raw.jit_max_recompiles = v;
        self
    }

    /// Number of by-id property access declines in one JIT-compiled function
    /// body before a recompile is considered; `0` is treated as 1.
    /// Default: `64`.
    pub fn jit_recompile_threshold(mut self, v: u32) -> Self {
        self.0.raw.jit_recompile_threshold = v;
        self
    }

    /// Choose lazy or eager compilation of source code. Default:
    /// [`CompilationMode::Smart`].
    pub fn compilation_mode(mut self, mode: CompilationMode) -> Self {
        self.0.raw.compilation_mode = match mode {
            CompilationMode::Smart => HermesCompilationMode_Smart,
            CompilationMode::ForceEager => HermesCompilationMode_ForceEager,
            CompilationMode::ForceLazy => HermesCompilationMode_ForceLazy,
        };
        self
    }

    /// Increase compliance with test262 in code compiled by JS `eval()` and
    /// `Function()`, at the cost of extra checks at run time. Default:
    /// `false`.
    pub fn test262(mut self, v: bool) -> Self {
        self.0.raw.test262 = v;
        self
    }

    /// Initial JS heap size in bytes. Default: the engine default (32 MiB).
    pub fn init_heap_size(mut self, bytes: usize) -> Self {
        self.0.raw.gc_init_heap_size = bytes;
        self
    }

    /// Maximum JS heap size in bytes. Allocation beyond it fails with an
    /// out-of-memory error. Default: the engine default (3 GiB).
    pub fn max_heap_size(mut self, bytes: usize) -> Self {
        self.0.raw.gc_max_heap_size = bytes;
        self
    }

    /// A name for the GC, used in heap snapshots and stats.
    pub fn gc_name(mut self, name: &str) -> Self {
        self.0.gc_name = Some(name.to_string());
        self
    }

    /// Record GC statistics, to be read with [`Runtime::recorded_gc_stats`](crate::Runtime::recorded_gc_stats).
    /// Default: `false`.
    pub fn record_gc_stats(mut self, v: bool) -> Self {
        self.0.raw.gc_should_record_stats = v;
        self
    }

    /// Heap sizing heuristic: the fraction of the heap the GC aims to have
    /// occupied by live data after a collection. Lower values trade memory
    /// for fewer collections. Default: `0.5`.
    ///
    /// The value is clamped to `0.01..=1.0`; NaN is ignored.
    pub fn occupancy_target(mut self, fraction: f64) -> Self {
        if !fraction.is_nan() {
            self.0.raw.gc_occupancy_target = fraction.clamp(0.01, 1.0);
        }
        self
    }

    /// How aggressively to return unused memory to the OS. Default:
    /// [`ReleaseUnused::Old`].
    ///
    /// This is a hint. The Hades collector built by this crate stores it
    /// but does not currently act on it.
    pub fn release_unused(mut self, v: ReleaseUnused) -> Self {
        self.0.raw.gc_should_release_unused = match v {
            ReleaseUnused::None => HermesReleaseUnused_None,
            ReleaseUnused::Old => HermesReleaseUnused_Old,
            ReleaseUnused::YoungOnFull => HermesReleaseUnused_YoungOnFull,
            ReleaseUnused::YoungAlways => HermesReleaseUnused_YoungAlways,
        };
        self
    }

    /// Allocate new objects in the young generation (`true`) or directly in
    /// the old generation (`false`), which suits a startup phase where
    /// nearly everything survives. Default: `true`.
    pub fn alloc_in_young(mut self, v: bool) -> Self {
        self.0.raw.gc_alloc_in_young = v;
        self
    }

    /// With [`alloc_in_young(false)`](Self::alloc_in_young), switch back to
    /// young-generation allocation when JavaScript reports time-to-interactive
    /// with `HermesInternal.ttiReached()`. Default: `false`.
    pub fn revert_to_yg_at_tti(mut self, v: bool) -> Self {
        self.0.raw.gc_revert_to_yg_at_tti = v;
        self
    }

    /// Overwrite the young generation with invalid data after each
    /// collection, to make use of dead objects fail fast. A debugging aid.
    /// Default: `false`.
    pub fn overwrite_dead_yg_objects(mut self, v: bool) -> Self {
        self.0.raw.gc_overwrite_dead_yg_objects = v;
        self
    }

    /// Install a heap-size tripwire: `callback` is called when a collection
    /// leaves at least `limit_bytes` of live data (JS heap plus external
    /// memory). Unlike [`max_heap_size`](Self::max_heap_size) nothing fails;
    /// it is a hook for reporting or capturing a heap that grew unexpectedly
    /// large. Default: no tripwire.
    ///
    /// The callback fires at most once per runtime. The size is only
    /// checked after a full (old generation) collection has completed, so it
    /// may fire some time after the limit was crossed, or never for a
    /// short-lived runtime.
    ///
    /// It runs on the runtime's thread in the middle of a collection, so it
    /// must not use the runtime or any JS value; capture what it needs
    /// instead. A panic inside it is caught and dropped. The callback is
    /// freed when the runtime is dropped, or with the configuration if no
    /// runtime is created from it.
    pub fn gc_tripwire(
        mut self,
        limit_bytes: usize,
        callback: impl FnMut(&TripwireContext<'_>) + Send + 'static,
    ) -> Self {
        self.0.raw.gc_tripwire_limit = limit_bytes;
        let callback: TripwireFn = Box::new(callback);
        self.0.tripwire = Some(Box::new(callback));
        self
    }

    /// Build the configuration.
    pub fn build(self) -> RuntimeConfig {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Error, Runtime};

    #[test]
    fn failed_creation_reports_the_engine_reason() {
        let mut config = RuntimeConfig::builder().build();
        // A value the binding rejects, which no builder method can set.
        config.raw.gc_should_release_unused = 99;
        match Runtime::with_config(config) {
            Err(Error::RuntimeError(message)) => assert_eq!(
                message,
                "failed to create Hermes runtime: invalid gc_should_release_unused"
            ),
            Err(other) => panic!("unexpected error: {other:?}"),
            Ok(_) => panic!("the runtime was created"),
        }
    }
}
