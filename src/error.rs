use std::fmt;

use libhermes_sys::*;

use crate::value::is_pointer_kind;

/// Check the runtime for a pending error and return it as `Err` if present.
///
/// The C layer records a thrown JS value plus a message (and stack when
/// available) for JS exceptions, and a message only for native failures. We
/// drain all of it, so the error state is fully reset, and retain the thrown
/// value as the runtime's last exception. A JS exception becomes
/// [`Error::JsException`], a native failure [`Error::Native`].
pub(crate) fn check_error(rt: *mut HermesRt) -> Result<()> {
    unsafe {
        if !hermes__Runtime__HasPendingError(rt) {
            return Ok(());
        }

        // Read before draining: a thrown `undefined` and a native failure
        // both drain to an undefined value.
        let has_value = hermes__Runtime__HasPendingErrorValue(rt);
        let message = take_c_string(hermes__Runtime__GetAndClearErrorMessage(rt));
        let stack = take_c_string(hermes__Runtime__GetAndClearErrorStack(rt));
        let mut err_val = hermes__Runtime__GetAndClearError(rt);

        let message = match message {
            Some(m) => m,
            None if err_val.kind == HermesValueKind_String => {
                crate::string::pv_to_rust_string_lossy(rt, err_val.data.pointer)
            }
            None => "unknown error".to_string(),
        };
        let name = if err_val.kind == HermesValueKind_Object {
            read_string_property(rt, err_val.data.pointer, "name")
        } else {
            None
        };

        if !has_value {
            return Err(Error::Native(message));
        }

        // Ownership of any pointer moves into the runtime.
        hermes__Runtime__SetLastException(rt, &mut err_val);

        Err(Error::JsException {
            message,
            name,
            stack,
        })
    }
}

/// Take ownership of a C string allocated by the binding, or `None` if null.
unsafe fn take_c_string(ptr: *mut std::os::raw::c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        let s = std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned();
        hermes__Free(ptr.cast());
        Some(s)
    }
}

/// Read a string-valued property from an object, swallowing any error the
/// read itself raises (a throwing getter must not poison the runtime).
unsafe fn read_string_property(
    rt: *mut HermesRt,
    obj: *const std::ffi::c_void,
    key: &str,
) -> Option<String> {
    unsafe {
        let key_pv = hermes__String__CreateFromUtf8(rt, key.as_ptr(), key.len());
        if key_pv.is_null() {
            discard_pending_error(rt);
            return None;
        }
        let mut val = hermes__Object__GetProperty__String(rt, obj, key_pv);
        hermes__String__Release(key_pv);
        if hermes__Runtime__HasPendingError(rt) {
            discard_pending_error(rt);
            return None;
        }
        let out = if val.kind == HermesValueKind_String {
            Some(crate::string::pv_to_rust_string_lossy(rt, val.data.pointer))
        } else {
            None
        };
        if is_pointer_kind(val.kind) {
            hermes__Value__Release(&mut val);
        }
        out
    }
}

/// Drop a pending error without reporting it.
pub(crate) unsafe fn discard_pending_error(rt: *mut HermesRt) {
    unsafe {
        hermes__Free(hermes__Runtime__GetAndClearErrorMessage(rt).cast());
        hermes__Free(hermes__Runtime__GetAndClearErrorStack(rt).cast());
        let mut v = hermes__Runtime__GetAndClearError(rt);
        if is_pointer_kind(v.kind) {
            hermes__Value__Release(&mut v);
        }
    }
}

/// Error type for Hermes operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A JavaScript exception was thrown. The thrown value (which may be
    /// `undefined`) is available from
    /// [`Runtime::take_last_exception`](crate::Runtime::take_last_exception).
    JsException {
        /// The error message, or `String(value)` for non-Error throws.
        message: String,
        /// The `name` property of the thrown object (`"TypeError"`, ...), if any.
        name: Option<String>,
        /// The JS stack trace, if available. When the error is thrown into
        /// JavaScript this becomes the `stack` property of the error object.
        stack: Option<String>,
    },
    /// The engine API failed without a JavaScript value being thrown (JSI's
    /// `JSINativeException`), for example on heap exhaustion. Carries the
    /// engine's message; there is no thrown value to retrieve.
    Native(String),
    /// Type conversion error (e.g. tried to get a number from a string value).
    TypeError {
        expected: &'static str,
        got: &'static str,
    },
    /// Runtime-level error (e.g. failed to create runtime).
    RuntimeError(String),
}

impl Error {
    /// Create a [`Error::JsException`] with just a message.
    pub fn js(message: impl Into<String>) -> Self {
        Error::JsException {
            message: message.into(),
            name: None,
            stack: None,
        }
    }

    /// Create a [`Error::JsException`] with a message and an error class name.
    pub fn js_named(name: impl Into<String>, message: impl Into<String>) -> Self {
        Error::JsException {
            message: message.into(),
            name: Some(name.into()),
            stack: None,
        }
    }

    /// Attach a JS stack trace to a [`Error::JsException`], replacing any it
    /// already carries. When the error is thrown into JavaScript (for example
    /// by returning it from a host function) the error object's `stack`
    /// property is this string, like JSI's `JSError(rt, message, stack)`.
    /// Other variants are returned unchanged.
    pub fn with_stack(mut self, stack: impl Into<String>) -> Self {
        if let Error::JsException { stack: slot, .. } = &mut self {
            *slot = Some(stack.into());
        }
        self
    }

    /// The JS error class and message this error should be thrown as when it
    /// crosses into JavaScript (for example from a host function).
    pub fn js_class_and_message(&self) -> (JsErrorKind, String) {
        match self {
            Error::JsException { message, name, .. } => (
                name.as_deref()
                    .and_then(JsErrorKind::from_name)
                    .unwrap_or(JsErrorKind::Error),
                message.clone(),
            ),
            Error::TypeError { expected, got } => (
                JsErrorKind::TypeError,
                format!("expected {expected}, got {got}"),
            ),
            Error::RuntimeError(msg) | Error::Native(msg) => (JsErrorKind::Error, msg.clone()),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::JsException { message, name, .. } => match name {
                Some(name) if !message.starts_with(name.as_str()) => {
                    write!(f, "JavaScript exception: {name}: {message}")
                }
                _ => write!(f, "JavaScript exception: {message}"),
            },
            Error::TypeError { expected, got } => {
                write!(f, "type error: expected {expected}, got {got}")
            }
            Error::Native(msg) => write!(f, "native error: {msg}"),
            Error::RuntimeError(msg) => write!(f, "runtime error: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(msg: String) -> Self {
        Error::RuntimeError(msg)
    }
}

impl From<&str> for Error {
    fn from(msg: &str) -> Self {
        Error::RuntimeError(msg.to_string())
    }
}

/// The standard JavaScript error types, for
/// [`Runtime::create_error`](crate::Runtime::create_error).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsErrorKind {
    Error,
    EvalError,
    RangeError,
    ReferenceError,
    SyntaxError,
    TypeError,
    URIError,
}

impl JsErrorKind {
    pub(crate) fn to_raw(self) -> i32 {
        match self {
            JsErrorKind::Error => HermesErrorKind_Error,
            JsErrorKind::EvalError => HermesErrorKind_EvalError,
            JsErrorKind::RangeError => HermesErrorKind_RangeError,
            JsErrorKind::ReferenceError => HermesErrorKind_ReferenceError,
            JsErrorKind::SyntaxError => HermesErrorKind_SyntaxError,
            JsErrorKind::TypeError => HermesErrorKind_TypeError,
            JsErrorKind::URIError => HermesErrorKind_URIError,
        }
    }

    /// Map a JS error class name (`"TypeError"`) to a kind.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Error" => JsErrorKind::Error,
            "EvalError" => JsErrorKind::EvalError,
            "RangeError" => JsErrorKind::RangeError,
            "ReferenceError" => JsErrorKind::ReferenceError,
            "SyntaxError" => JsErrorKind::SyntaxError,
            "TypeError" => JsErrorKind::TypeError,
            "URIError" => JsErrorKind::URIError,
            _ => return None,
        })
    }

    /// The JS class name for this kind.
    pub fn name(self) -> &'static str {
        match self {
            JsErrorKind::Error => "Error",
            JsErrorKind::EvalError => "EvalError",
            JsErrorKind::RangeError => "RangeError",
            JsErrorKind::ReferenceError => "ReferenceError",
            JsErrorKind::SyntaxError => "SyntaxError",
            JsErrorKind::TypeError => "TypeError",
            JsErrorKind::URIError => "URIError",
        }
    }
}

/// Convenience alias.
pub type Result<T> = std::result::Result<T, Error>;
