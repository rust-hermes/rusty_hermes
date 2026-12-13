//! Compiling JavaScript to Hermes bytecode in-process.

use std::ffi::c_void;
use std::fmt;
use std::os::raw::c_char;

use libhermes_sys::*;

/// Options for [`compile`].
///
/// The defaults are the compiler's: optimized, as `hermesc -O`, without ES6
/// block scoping or async generators, which runtimes also leave off by
/// default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileOptions {
    raw: HermesCompileOptions,
    source_map: Option<String>,
}

impl Default for CompileOptions {
    fn default() -> Self {
        let mut raw = HermesCompileOptions {
            optimize: true,
            inline_max_size: 0,
            emit_async_break_check: false,
            enable_es6_block_scoping: false,
            enable_async_generators: false,
        };
        unsafe { hermes__CompileOptions__Default(&mut raw) };
        CompileOptions {
            raw,
            source_map: None,
        }
    }
}

impl CompileOptions {
    /// The compiler's default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Run the full optimization pipeline, as `hermesc -O`. On by default.
    pub fn optimize(mut self, on: bool) -> Self {
        self.raw.optimize = on;
        self
    }

    /// The largest small function, in instructions beyond its parameter
    /// handling, that the optimizer inlines.
    pub fn inline_max_size(mut self, instructions: u32) -> Self {
        self.raw.inline_max_size = instructions;
        self
    }

    /// Emit the checks that let a runtime interrupt the code, which
    /// [`Runtime::watch_time_limit`](crate::Runtime::watch_time_limit) and
    /// interrupt handles need to stop code compiled ahead of time. Off by
    /// default.
    pub fn emit_async_break_check(mut self, on: bool) -> Self {
        self.raw.emit_async_break_check = on;
        self
    }

    /// Compile `let`, `const` and `class` with ES6 block scoping, as
    /// `hermesc -Xes6-block-scoping`. Off by default.
    pub fn es6_block_scoping(mut self, on: bool) -> Self {
        self.raw.enable_es6_block_scoping = on;
        self
    }

    /// Support async generators, as `hermesc -Xasync-generators`. Off by
    /// default.
    pub fn async_generators(mut self, on: bool) -> Self {
        self.raw.enable_async_generators = on;
        self
    }

    /// A JSON source map of the source, whose original locations stack
    /// traces of the compiled code then report.
    pub fn source_map(mut self, source_map: impl Into<String>) -> Self {
        self.source_map = Some(source_map.into());
        self
    }
}

/// Compile JavaScript `source` to Hermes bytecode, in-process.
///
/// This runs the compiler of `hermesc` without spawning it and without a
/// [`Runtime`](crate::Runtime): it can run on any thread. `source_url` names
/// the source in diagnostics and in the stack traces of the compiled code,
/// which keep their line and column numbers.
///
/// The bytecode has the version of the linked engine, so
/// [`Runtime::prepare_javascript_bytes`](crate::Runtime::prepare_javascript_bytes)
/// and [`Runtime::eval_bytes`](crate::Runtime::eval_bytes) run it. Compile
/// with the language extensions that the runtime that runs the code enables
/// ([`RuntimeConfigBuilder::enable_block_scoping`](crate::RuntimeConfigBuilder::enable_block_scoping),
/// [`RuntimeConfigBuilder::enable_async_generators`](crate::RuntimeConfigBuilder::enable_async_generators)).
///
/// Warnings, such as the use of an undefined variable, do not fail the
/// compilation and are not reported. On failure, the error holds every
/// diagnostic of the compilation.
///
/// ```no_run
/// use rusty_hermes::{CompileOptions, Runtime, compile};
///
/// let bytecode = compile("6 * 7", "answer.js", &CompileOptions::default()).unwrap();
/// assert!(Runtime::is_hermes_bytecode(&bytecode));
///
/// let err = compile("let = ;", "broken.js", &CompileOptions::default()).unwrap_err();
/// let first = err.errors().next().unwrap();
/// assert_eq!((first.line, first.column), (1, 5));
/// ```
pub fn compile(
    source: &str,
    source_url: &str,
    options: &CompileOptions,
) -> Result<Vec<u8>, CompileError> {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let (map_ptr, map_len) = match &options.source_map {
        Some(map) => (map.as_ptr().cast::<c_char>(), map.len()),
        None => (std::ptr::null(), 0),
    };
    let mut len = 0usize;
    // SAFETY: every pointer is valid for its length for the duration of the
    // call, and `collect_diagnostic` only receives `diagnostics` as its user
    // data.
    let ptr = unsafe {
        hermes__CompileJS(
            source.as_ptr().cast(),
            source.len(),
            source_url.as_ptr().cast(),
            source_url.len(),
            map_ptr,
            map_len,
            &options.raw,
            Some(collect_diagnostic),
            (&mut diagnostics as *mut Vec<Diagnostic>).cast(),
            &mut len,
        )
    };
    if ptr.is_null() {
        if !diagnostics.iter().any(|d| d.kind == DiagnosticKind::Error) {
            diagnostics.push(Diagnostic {
                kind: DiagnosticKind::Error,
                line: 0,
                column: 0,
                message: "compilation failed".into(),
            });
        }
        return Err(CompileError {
            source_url: source_url.to_owned(),
            diagnostics,
        });
    }
    // SAFETY: on success the binding returns an allocation of `len` bytes
    // that this call owns and frees exactly once.
    let bytecode = unsafe {
        let bytecode = std::slice::from_raw_parts(ptr, len).to_vec();
        hermes__Free(ptr.cast());
        bytecode
    };
    Ok(bytecode)
}

unsafe extern "C" fn collect_diagnostic(
    kind: i32,
    line: i32,
    column: i32,
    message: *const c_char,
    message_len: usize,
    user_data: *mut c_void,
) {
    // Nothing may unwind into the compiler; a panic here aborts, as any
    // panic in an `extern "C"` function does.
    let diagnostics = unsafe { &mut *user_data.cast::<Vec<Diagnostic>>() };
    let message = if message.is_null() || message_len == 0 {
        String::new()
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(message.cast::<u8>(), message_len) };
        String::from_utf8_lossy(bytes).into_owned()
    };
    let kind = match kind {
        HermesDiagnosticKind_Error => DiagnosticKind::Error,
        HermesDiagnosticKind_Warning => DiagnosticKind::Warning,
        _ => DiagnosticKind::Note,
    };
    diagnostics.push(Diagnostic {
        kind,
        line: u32::try_from(line).unwrap_or(0),
        column: u32::try_from(column).unwrap_or(0),
        message,
    });
}

/// How severe a [`Diagnostic`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticKind {
    /// The source does not compile.
    Error,
    /// Compiles, but probably not as meant.
    Warning,
    /// More about the diagnostic before it.
    Note,
}

impl fmt::Display for DiagnosticKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DiagnosticKind::Error => "error",
            DiagnosticKind::Warning => "warning",
            DiagnosticKind::Note => "note",
        })
    }
}

/// A message of the compiler about the source.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Diagnostic {
    /// How severe it is.
    pub kind: DiagnosticKind,
    /// The 1-based line it refers to, or 0 when it has no location.
    pub line: u32,
    /// The 1-based column it refers to, or 0 when it has no location.
    pub column: u32,
    /// What the compiler says.
    pub message: String,
}

/// Why [`compile`] failed: the diagnostics of the compilation, with at least
/// one error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    source_url: String,
    diagnostics: Vec<Diagnostic>,
}

impl CompileError {
    /// The source URL that was compiled.
    pub fn source_url(&self) -> &str {
        &self.source_url
    }

    /// Every diagnostic, in the order the compiler reported them: errors,
    /// and the warnings and notes around them.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// The errors alone.
    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| d.kind == DiagnosticKind::Error)
    }
}

impl fmt::Display for CompileError {
    /// The errors, one per line, as `url:line:column: error: message`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, d) in self.errors().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            if d.line > 0 {
                write!(f, "{}:{}:{}: ", self.source_url, d.line, d.column)?;
            } else {
                write!(f, "{}: ", self.source_url)?;
            }
            write!(f, "{}: {}", d.kind, d.message)?;
        }
        Ok(())
    }
}

impl std::error::Error for CompileError {}
