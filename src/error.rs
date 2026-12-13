use std::cell::RefCell;
use std::collections::HashMap;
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
    check_error_slow(rt)
}

/// [`check_error`] after a binding function that returns a value.
///
/// On failure those functions return `undefined`, and a successful call
/// leaves no error pending (an error a host callback set is cleared when it
/// is thrown into JavaScript). So any other result means success, and the
/// engine is only asked when the result is `undefined`.
#[inline]
pub(crate) fn check_value_error(rt: *mut HermesRt, raw: &HermesValue) -> Result<()> {
    if raw.kind != HermesValueKind_Undefined {
        return Ok(());
    }
    check_error_slow(rt)
}

fn check_error_slow(rt: *mut HermesRt) -> Result<()> {
    unsafe {
        if !hermes__Runtime__HasPendingError(rt) {
            return Ok(());
        }

        // Read before draining: a thrown `undefined` and a native failure
        // both drain to an undefined value.
        let has_value = hermes__Runtime__HasPendingErrorValue(rt);
        let mut message_len = 0;
        let message_ptr = hermes__Runtime__GetAndClearErrorMessage(rt, &mut message_len);
        let message = take_c_string(message_ptr, message_len);
        let mut stack_len = 0;
        let stack_ptr = hermes__Runtime__GetAndClearErrorStack(rt, &mut stack_len);
        let stack = take_c_string(stack_ptr, stack_len);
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

        let err = Error::JsException {
            message,
            name,
            stack,
        };
        remember_last_thrown(rt, &err);
        Err(err)
    }
}

thread_local! {
    /// Per runtime, the [`Error::JsException`] reported for the value now
    /// held as its last exception. Runtimes are `!Send`, so a thread-local
    /// map keyed by the runtime's address is enough; entries are removed when
    /// the runtime is dropped.
    static LAST_THROWN: RefCell<HashMap<usize, Error>> = RefCell::new(HashMap::new());
}

fn remember_last_thrown(rt: *mut HermesRt, err: &Error) {
    let _ = LAST_THROWN.try_with(|m| m.borrow_mut().insert(rt as usize, err.clone()));
}

/// True if `err` is the error [`check_error`] reported for the value that
/// is currently the runtime's last exception, so throwing `err` should
/// rethrow that value instead of building a new error object.
pub(crate) fn is_last_thrown(rt: *mut HermesRt, err: &Error) -> bool {
    LAST_THROWN
        .try_with(|m| m.borrow().get(&(rt as usize)) == Some(err))
        .unwrap_or(false)
}

/// Forget the bookkeeping for a runtime that is being deleted.
pub(crate) fn forget_runtime(rt: *mut HermesRt) {
    let _ = LAST_THROWN.try_with(|m| m.borrow_mut().remove(&(rt as usize)));
}

/// Turn the `bool` result of a binding call into a `Result`. On `false`,
/// return the pending error, or a generic [`Error::RuntimeError`] naming
/// `what` if the binding recorded none, so a failure is never reported as
/// success.
pub(crate) fn check_ok(rt: *mut HermesRt, ok: bool, what: &str) -> Result<()> {
    if ok {
        return Ok(());
    }
    check_error(rt)?;
    Err(Error::RuntimeError(format!("{what} failed")))
}

/// Pass through the result of an infallible binding getter (a predicate, an
/// id, a size), clearing any error the call left pending. The binding
/// reports such failures with a sentinel (`false`, `0`, null), which these
/// wrappers return as is; the error must not outlive the call, or the next
/// unrelated operation would report it.
pub(crate) fn clear_pending<T>(rt: *mut HermesRt, value: T) -> T {
    unsafe {
        if hermes__Runtime__HasPendingError(rt) {
            discard_pending_error(rt);
        }
    }
    value
}

/// Take ownership of a `len`-byte string allocated by the binding, or `None`
/// if null. The bytes may contain NULs.
pub(crate) unsafe fn take_c_string(ptr: *mut std::os::raw::c_char, len: usize) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len);
        let s = String::from_utf8_lossy(bytes).into_owned();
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
        hermes__Free(hermes__Runtime__GetAndClearErrorMessage(rt, std::ptr::null_mut()).cast());
        hermes__Free(hermes__Runtime__GetAndClearErrorStack(rt, std::ptr::null_mut()).cast());
        let mut v = hermes__Runtime__GetAndClearError(rt);
        if is_pointer_kind(v.kind) {
            hermes__Value__Release(&mut v);
        }
    }
}

/// Error type for Hermes operations.
///
/// New variants may be added in minor releases, so a `match` on it needs a
/// wildcard arm.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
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
    /// A handle, key or argument that belongs to one runtime was used with
    /// another runtime.
    WrongRuntime,
    /// An argument is outside what the operation accepts (a range outside a
    /// buffer, a string with a NUL byte where a C string is needed, ...).
    InvalidArgument(String),
    /// Reading or writing a file or an output stream failed.
    Io {
        /// The kind of the underlying [`std::io::Error`].
        kind: std::io::ErrorKind,
        /// What failed, including the underlying error's message.
        message: String,
    },
    /// A value names an enum variant that does not exist, for example a
    /// string passed to a `#[derive(FromJs)]` enum.
    UnknownVariant(String),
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
    ///
    /// A [`Error::JsException`] whose name is not one of the built-in classes
    /// maps to [`JsErrorKind::Error`]; when thrown, the error object's `name`
    /// property is then set to that name. A `JsException` that was reported
    /// for a value JavaScript threw is rethrown as that original value
    /// instead, as long as it is still the runtime's last exception.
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
            Error::WrongRuntime => (JsErrorKind::Error, WRONG_RUNTIME.to_string()),
            Error::InvalidArgument(msg) | Error::Io { message: msg, .. } => {
                (JsErrorKind::Error, msg.clone())
            }
            Error::UnknownVariant(name) => (JsErrorKind::Error, format!("unknown variant: {name}")),
        }
    }

    /// An [`Error::Io`] for `err`, with `context` (what was being done) in
    /// front of its message.
    pub(crate) fn io(context: impl std::fmt::Display, err: &std::io::Error) -> Self {
        Error::Io {
            kind: err.kind(),
            message: format!("{context}: {err}"),
        }
    }
}

const WRONG_RUNTIME: &str = "value belongs to a different runtime";

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::JsException { message, name, .. } => match name {
                // Skip the name only when the message already carries it as
                // a `"{name}: "` prefix (as JSI's messages sometimes do).
                Some(name)
                    if !message
                        .strip_prefix(name.as_str())
                        .is_some_and(|rest| rest.starts_with(": ")) =>
                {
                    write!(f, "JavaScript exception: {name}: {message}")
                }
                _ => write!(f, "JavaScript exception: {message}"),
            },
            Error::TypeError { expected, got } => {
                write!(f, "type error: expected {expected}, got {got}")
            }
            Error::Native(msg) => write!(f, "native error: {msg}"),
            Error::WrongRuntime => write!(f, "runtime error: {WRONG_RUNTIME}"),
            Error::InvalidArgument(msg) => write!(f, "invalid argument: {msg}"),
            Error::Io { message, .. } => write!(f, "I/O error: {message}"),
            Error::UnknownVariant(name) => write!(f, "unknown variant: {name}"),
            Error::RuntimeError(msg) => write!(f, "runtime error: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Error::Io {
            kind: err.kind(),
            message: err.to_string(),
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Runtime;

    fn set_pending(rt: *mut HermesRt, msg: &str) {
        unsafe { hermes__Runtime__SetPendingErrorMessage(rt, msg.as_ptr(), msg.len()) };
    }

    #[test]
    fn check_ok_reports_pending_error_or_generic_failure() {
        let rt = Runtime::new().unwrap();
        let raw = rt.as_raw();
        assert_eq!(check_ok(raw, true, "op"), Ok(()));
        // `false` without a recorded error is still a failure.
        assert_eq!(
            check_ok(raw, false, "op"),
            Err(Error::RuntimeError("op failed".into()))
        );
        set_pending(raw, "engine said no");
        assert_eq!(
            check_ok(raw, false, "op"),
            Err(Error::Native("engine said no".into()))
        );
        assert!(!unsafe { hermes__Runtime__HasPendingError(raw) });
    }

    #[test]
    fn dedicated_variants_display_and_throw_sensibly() {
        let io = Error::from(std::io::Error::other("disk full"));
        assert_eq!(io.to_string(), "I/O error: disk full");
        assert!(matches!(
            io,
            Error::Io {
                kind: std::io::ErrorKind::Other,
                ..
            }
        ));
        let cases = [
            (
                Error::WrongRuntime,
                "runtime error: value belongs to a different runtime",
            ),
            (
                Error::InvalidArgument("bad".into()),
                "invalid argument: bad",
            ),
            (
                Error::UnknownVariant("Nope".into()),
                "unknown variant: Nope",
            ),
        ];
        for (err, display) in cases {
            assert_eq!(err.to_string(), display);
            let (kind, message) = err.js_class_and_message();
            assert_eq!(kind, JsErrorKind::Error);
            assert!(display.ends_with(&message), "{display} / {message}");
        }
    }

    #[test]
    fn clear_pending_drops_the_error_and_keeps_the_value() {
        let rt = Runtime::new().unwrap();
        let raw = rt.as_raw();
        set_pending(raw, "stale");
        assert_eq!(clear_pending(raw, 7u64), 7);
        assert!(!unsafe { hermes__Runtime__HasPendingError(raw) });
        // The next unrelated operation is not blamed for it.
        assert_eq!(rt.eval("1").unwrap().as_number(), Some(1.0));
        assert!(!clear_pending(raw, false));
    }

    #[test]
    fn sentinel_getters_clear_a_pending_error() {
        let rt = Runtime::new().unwrap();
        let raw = rt.as_raw();
        let obj = rt.eval("({})").unwrap().into_object().unwrap();
        let checks: Vec<Box<dyn Fn()>> = vec![
            Box::new(|| {
                let _ = obj.is_array();
            }),
            Box::new(|| {
                let _ = obj.is_function();
            }),
            Box::new(|| {
                let _ = obj.is_host_object();
            }),
            Box::new(|| {
                let _ = obj.strict_equals(&obj);
            }),
            Box::new(|| {
                let _ = obj.unique_id();
            }),
            Box::new(|| {
                let _ = obj.has_native_state();
            }),
            Box::new(|| {
                let _ = obj.native_state::<u8>();
            }),
            Box::new(|| {
                let _ = obj.native_state_raw();
            }),
            Box::new(|| {
                let _ = obj.host_object_data();
            }),
            Box::new(|| {
                let _ = rt.is_inspectable();
            }),
        ];
        for check in &checks {
            set_pending(raw, "stale");
            check();
            assert!(!unsafe { hermes__Runtime__HasPendingError(raw) });
        }
    }
}
