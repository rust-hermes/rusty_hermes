use std::any::Any;
use std::ffi::{c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use libhermes_sys::*;

use crate::error::{Error, Result, check_error};
use crate::value::impl_handle;
use crate::{Runtime, handle_result};

/// Read a UTF-8 buffer allocated by the binding into a `String`.
///
/// `alloc` receives the out-length pointer and returns the buffer, or null on
/// failure. On failure the runtime's pending error is returned if there is
/// one, and otherwise a runtime error naming `what`.
pub(crate) fn read_utf8(
    rt: *mut HermesRt,
    what: &str,
    alloc: impl FnOnce(&mut usize) -> *mut c_char,
) -> Result<String> {
    let mut len = 0usize;
    let ptr = alloc(&mut len);
    if ptr.is_null() {
        check_error(rt)?;
        return Err(Error::RuntimeError(format!("{what} failed")));
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }.to_vec();
    unsafe { hermes__Free(ptr.cast()) };
    String::from_utf8(bytes).map_err(|e| Error::RuntimeError(e.to_string()))
}

/// Like [`read_utf8`], but converts invalid UTF-8 lossily and swallows engine
/// errors, returning an empty string instead.
pub(crate) fn read_utf8_lossy(
    rt: *mut HermesRt,
    alloc: impl FnOnce(&mut usize) -> *mut c_char,
) -> String {
    let mut len = 0usize;
    let ptr = alloc(&mut len);
    if ptr.is_null() {
        unsafe { crate::error::discard_pending_error(rt) };
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    let s = String::from_utf8_lossy(bytes).into_owned();
    unsafe { hermes__Free(ptr.cast()) };
    s
}

/// Read a JS string pointer value into a Rust `String` in a single pass.
///
/// Decodes the engine's characters in place: no intermediate UTF-8 buffer is
/// allocated, and the text is the same as the engine's UTF-8 conversion
/// gives, each unpaired surrogate replaced with U+FFFD.
pub(crate) fn pv_to_rust_string(rt: *mut HermesRt, pv: *const c_void) -> Result<String> {
    match decode_string(rt, pv) {
        Some(s) => Ok(s),
        None => {
            check_error(rt)?;
            Err(Error::RuntimeError("string conversion failed".into()))
        }
    }
}

/// Decode a JS string pointer value into a Rust `String`, or `None` if the
/// engine failed, leaving its pending error in place.
fn decode_string(rt: *mut HermesRt, pv: *const c_void) -> Option<String> {
    let mut decoder = LossyDecoder::default();
    // SAFETY: the closure only appends to a Rust string.
    let ok = unsafe {
        visit_data_raw(
            |chunk| decoder.push(chunk),
            |cb, ctx| hermes__String__GetData(rt, pv, cb, ctx),
        )
    };
    ok.then(|| decoder.finish())
}

/// Read a JS string pointer value into a Rust `String`, using lossy
/// conversion for invalid UTF-8 and swallowing engine errors.
pub(crate) fn pv_to_rust_string_lossy(rt: *mut HermesRt, pv: *const c_void) -> String {
    decode_string(rt, pv).unwrap_or_else(|| {
        unsafe { crate::error::discard_pending_error(rt) };
        String::new()
    })
}

/// Read a UTF-16 buffer allocated by the binding into a `Vec<u16>`.
///
/// `alloc` receives the out-length pointer and returns the buffer, or null on
/// failure. On failure the runtime's pending error is returned if there is
/// one, and otherwise a runtime error naming `what`.
pub(crate) fn read_utf16(
    rt: *mut HermesRt,
    what: &str,
    alloc: impl FnOnce(&mut usize) -> *mut u16,
) -> Result<Vec<u16>> {
    let mut len = 0usize;
    let ptr = alloc(&mut len);
    if ptr.is_null() {
        check_error(rt)?;
        return Err(Error::RuntimeError(format!("{what} failed")));
    }
    // SAFETY: the binding returns a non-null malloc'd buffer of `len` code
    // units, which is aligned for `u16`.
    let units = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
    unsafe { hermes__Free(ptr.cast()) };
    Ok(units)
}

/// One run of a string's characters in the engine's own representation,
/// borrowed for the duration of a [`JsString::with_data`] or
/// [`PropNameId::with_data`](crate::PropNameId::with_data) callback.
///
/// The engine stores a string either as 7-bit ASCII or as UTF-16, and may
/// hand it out in several runs, each in either form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringData<'a> {
    /// ASCII characters, one byte each.
    Ascii(&'a [u8]),
    /// UTF-16 code units, which may include unpaired surrogates.
    Utf16(&'a [u16]),
}

impl StringData<'_> {
    /// Length of this run in UTF-16 code units.
    pub fn len(&self) -> usize {
        match self {
            StringData::Ascii(bytes) => bytes.len(),
            StringData::Utf16(units) => units.len(),
        }
    }

    /// Whether this run holds no characters.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// State shared with [`data_trampoline`] through its context pointer.
struct DataVisitor<F> {
    f: F,
    /// A panic raised by `f`, carried past the C++ frames.
    panic: Option<Box<dyn Any + Send>>,
}

unsafe extern "C" fn data_trampoline<F: FnMut(StringData<'_>)>(
    ctx: *mut c_void,
    ascii: bool,
    data: *const c_void,
    num: usize,
) {
    // SAFETY: `ctx` is the `DataVisitor<F>` that `visit_data` passed in, and
    // nothing else touches it while the engine runs the callback.
    let visitor = unsafe { &mut *ctx.cast::<DataVisitor<F>>() };
    if visitor.panic.is_some() {
        // An earlier run panicked: skip the rest.
        return;
    }
    let f = &mut visitor.f;
    // A panic must not unwind through the engine's C++ frames. Catch it here
    // and let `visit_data` resume it once the engine has returned.
    let result = catch_unwind(AssertUnwindSafe(|| {
        if num == 0 || data.is_null() {
            // The pointer of an empty run need not be usable for a slice.
            f(if ascii {
                StringData::Ascii(&[])
            } else {
                StringData::Utf16(&[])
            });
        } else if ascii {
            // SAFETY: the engine guarantees `num` readable bytes for the
            // duration of this call.
            f(StringData::Ascii(unsafe {
                std::slice::from_raw_parts(data.cast::<u8>(), num)
            }));
        } else if data.cast::<u16>().is_aligned() {
            // SAFETY: as above for `num` code units, and the pointer is
            // aligned for `u16`.
            f(StringData::Utf16(unsafe {
                std::slice::from_raw_parts(data.cast::<u16>(), num)
            }));
        } else {
            // The JSI contract types the pointer as `void*` and promises no
            // alignment. Hermes always aligns its UTF-16 storage, so this is
            // only a safeguard: copy the run instead of borrowing it.
            let mut units = vec![0u16; num];
            // SAFETY: `num` code units are readable at `data`, the
            // destination holds as many, and the two do not overlap.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    data.cast::<u8>(),
                    units.as_mut_ptr().cast::<u8>(),
                    num * size_of::<u16>(),
                );
            }
            f(StringData::Utf16(&units));
        }
    }));
    if let Err(payload) = result {
        visitor.panic = Some(payload);
    }
}

/// Run `f` over the character runs that `get` makes the engine hand out.
///
/// `get` receives the callback and its context and returns false on failure,
/// in which case the runtime's pending error is returned if there is one, and
/// otherwise a runtime error naming `what`. A panic in `f` is caught inside
/// the callback, so that it does not unwind through the engine, and resumed
/// here.
///
/// # Safety
/// `f` must not use the runtime, see [`JsString::with_data`].
pub(crate) unsafe fn visit_data<F: FnMut(StringData<'_>)>(
    rt: *mut HermesRt,
    what: &str,
    f: F,
    get: impl FnOnce(HermesStringDataCallback, *mut c_void) -> bool,
) -> Result<()> {
    let mut visitor = DataVisitor { f, panic: None };
    let ok = get(data_trampoline::<F>, (&raw mut visitor).cast());
    if let Some(payload) = visitor.panic {
        if !ok {
            unsafe { crate::error::discard_pending_error(rt) };
        }
        resume_unwind(payload);
    }
    if !ok {
        check_error(rt)?;
        return Err(Error::RuntimeError(format!("{what} failed")));
    }
    Ok(())
}

/// Like [`visit_data`] for an `f` that cannot panic, but only reports
/// whether the engine succeeded and leaves any pending error in place.
///
/// # Safety
/// As for [`visit_data`].
unsafe fn visit_data_raw<F: FnMut(StringData<'_>)>(
    f: F,
    get: impl FnOnce(HermesStringDataCallback, *mut c_void) -> bool,
) -> bool {
    let mut visitor = DataVisitor { f, panic: None };
    let ok = get(data_trampoline::<F>, (&raw mut visitor).cast());
    if let Some(payload) = visitor.panic {
        resume_unwind(payload);
    }
    ok
}

/// Builds a Rust `String` from [`StringData`] runs, replacing each unpaired
/// surrogate with U+FFFD. A surrogate pair may be split across two runs.
#[derive(Default)]
pub(crate) struct LossyDecoder {
    out: String,
    /// A high surrogate that ended the previous run.
    pending: Option<u16>,
}

impl LossyDecoder {
    pub(crate) fn push(&mut self, chunk: StringData<'_>) {
        match chunk {
            StringData::Ascii(bytes) => {
                if bytes.is_empty() {
                    return;
                }
                self.flush_pending();
                if bytes.is_ascii() {
                    // SAFETY: ASCII is valid UTF-8.
                    let s = unsafe { std::str::from_utf8_unchecked(bytes) };
                    if self.out.is_empty() {
                        // The common case, a single run: one exact allocation.
                        self.out = s.to_owned();
                    } else {
                        self.out.push_str(s);
                    }
                } else {
                    // Not expected from the engine: read the bytes as Latin-1.
                    self.out.extend(bytes.iter().map(|&b| char::from(b)));
                }
            }
            StringData::Utf16(units) => {
                let Some((&last, rest)) = units.split_last() else {
                    return;
                };
                // Hold a trailing high surrogate back: its low half may open
                // the next run.
                let (body, tail) = if (0xD800..=0xDBFF).contains(&last) {
                    (rest, Some(last))
                } else {
                    (units, None)
                };
                let head = self.pending.take();
                self.out.reserve(body.len());
                self.out.extend(
                    char::decode_utf16(head.into_iter().chain(body.iter().copied()))
                        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)),
                );
                self.pending = tail;
            }
        }
    }

    fn flush_pending(&mut self) {
        if self.pending.take().is_some() {
            self.out.push(char::REPLACEMENT_CHARACTER);
        }
    }

    pub(crate) fn finish(mut self) -> String {
        self.flush_pending();
        self.out
    }
}

/// Fail with a type error unless `s` is pure ASCII.
pub(crate) fn ensure_ascii(s: &str) -> Result<()> {
    if s.is_ascii() {
        Ok(())
    } else {
        Err(Error::TypeError {
            expected: "ASCII string",
            got: "non-ASCII string",
        })
    }
}

/// A JavaScript string handle.
pub struct JsString<'rt> {
    pub(crate) pv: *mut c_void,
    pub(crate) rt: &'rt Runtime,
}

impl<'rt> JsString<'rt> {
    /// Create a JS string from a Rust `&str`.
    ///
    /// Fails with a `RangeError` if the string is longer than the engine
    /// allows (about 2^28 code units).
    pub fn new(rt: &'rt Runtime, s: &str) -> Result<Self> {
        let pv = unsafe { hermes__String__CreateFromUtf8(rt.raw, s.as_ptr(), s.len()) };
        Ok(JsString {
            pv: handle_result(rt, pv, "JsString::new")?,
            rt,
        })
    }

    /// Create a JS string from an ASCII `&str`.
    ///
    /// Slightly more efficient than [`new`](Self::new). Fails if the input is
    /// not pure ASCII.
    pub fn from_ascii(rt: &'rt Runtime, s: &str) -> Result<Self> {
        ensure_ascii(s)?;
        let pv = unsafe { hermes__String__CreateFromAscii(rt.raw, s.as_ptr().cast(), s.len()) };
        Ok(JsString {
            pv: handle_result(rt, pv, "JsString::from_ascii")?,
            rt,
        })
    }

    /// Create a JS string from UTF-16 code units.
    ///
    /// Unlike [`new`](Self::new) this can build any JS string: unpaired
    /// surrogates are kept as they are.
    ///
    /// Fails with a `RangeError` if the string is longer than the engine
    /// allows (about 2^28 code units).
    pub fn from_utf16(rt: &'rt Runtime, units: &[u16]) -> Result<Self> {
        let pv = unsafe { hermes__String__CreateFromUtf16(rt.raw, units.as_ptr(), units.len()) };
        Ok(JsString {
            pv: handle_result(rt, pv, "JsString::from_utf16")?,
            rt,
        })
    }

    /// Extract the contents as a Rust `String`.
    ///
    /// UTF-8 cannot represent an unpaired surrogate; the engine replaces each
    /// one with U+FFFD. Use [`to_utf16`](Self::to_utf16) to read such a
    /// string exactly.
    pub fn to_rust_string(&self) -> Result<String> {
        pv_to_rust_string(self.rt.raw, self.pv)
    }

    /// Extract the contents as a Rust `String`, replacing each unpaired
    /// surrogate with U+FFFD, like [`String::from_utf16_lossy`].
    ///
    /// Gives the same text as [`to_rust_string`](Self::to_rust_string), but
    /// decodes the engine's characters in place instead of going through an
    /// intermediate UTF-8 buffer.
    pub fn to_rust_string_lossy(&self) -> Result<String> {
        let mut decoder = LossyDecoder::default();
        // SAFETY: the closure only appends to a Rust string.
        unsafe { self.with_data(|chunk| decoder.push(chunk)) }?;
        Ok(decoder.finish())
    }

    /// Copy the contents out as UTF-16 code units, exactly as JS sees them.
    /// Unpaired surrogates are kept.
    pub fn to_utf16(&self) -> Result<Vec<u16>> {
        read_utf16(self.rt.raw, "string conversion", |len| unsafe {
            hermes__String__ToUtf16Alloc(self.rt.raw, self.pv, len)
        })
    }

    /// Visit the string's characters in place, without copying or
    /// transcoding them.
    ///
    /// `f` is called with one or more [`StringData`] runs that together make
    /// up the string, in order. Each run is ASCII or UTF-16 depending on how
    /// the engine stores it, and is only borrowed for that call. An empty
    /// string yields a single empty run or none at all.
    ///
    /// If `f` panics, the remaining runs are skipped and the panic resumes
    /// once the engine has returned, so it never unwinds through the engine.
    ///
    /// ```rust,no_run
    /// use rusty_hermes::{JsString, Runtime, StringData};
    ///
    /// let rt = Runtime::new().unwrap();
    /// let s = JsString::new(&rt, "hello").unwrap();
    /// let mut units = 0;
    /// // SAFETY: the closure does not touch the runtime.
    /// unsafe { s.with_data(|chunk| units += chunk.len()) }.unwrap();
    /// assert_eq!(units, 5);
    /// ```
    ///
    /// # Safety
    /// `f` must not use the runtime in any way while it runs: no calls on the
    /// [`Runtime`], and no creating, reading, cloning or dropping of handles
    /// that belong to it. The runs point into the garbage-collected heap, and
    /// any runtime operation may move or free the characters under the
    /// borrowed slice.
    pub unsafe fn with_data<F>(&self, f: F) -> Result<()>
    where
        F: FnMut(StringData<'_>),
    {
        unsafe {
            visit_data(self.rt.raw, "string data access", f, |cb, ctx| {
                hermes__String__GetData(self.rt.raw, self.pv, cb, ctx)
            })
        }
    }

    /// Length in UTF-16 code units, the same as JS `str.length`. This is not
    /// the UTF-8 byte length.
    pub fn length(&self) -> Result<usize> {
        let mut len = 0;
        crate::error::check_ok(
            self.rt.raw,
            unsafe { hermes__String__Length(self.rt.raw, self.pv, &mut len) },
            "length",
        )?;
        Ok(len)
    }
}

impl_handle!(
    JsString,
    "string",
    HermesValueKind_String,
    hermes__String__Release,
    into_string,
    strict_equals = hermes__String__StrictEquals,
    unique_id = hermes__String__GetUniqueID,
    debug = |this, f| {
        match this.to_rust_string() {
            Ok(s) => write!(f, "JsString({s:?})"),
            Err(_) => write!(f, "JsString(<error>)"),
        }
    }
);

#[cfg(test)]
mod tests {
    use super::{LossyDecoder, StringData};

    fn decode(chunks: &[StringData<'_>]) -> String {
        let mut decoder = LossyDecoder::default();
        for chunk in chunks {
            decoder.push(*chunk);
        }
        decoder.finish()
    }

    #[test]
    fn lossy_decoder_joins_a_pair_split_across_runs() {
        let out = decode(&[
            StringData::Ascii(b"a"),
            StringData::Utf16(&[0xE9, 0xD83D]),
            StringData::Utf16(&[]),
            StringData::Utf16(&[0xDE00, 0x62]),
        ]);
        assert_eq!(out, "aé😀b");
    }

    #[test]
    fn lossy_decoder_replaces_unpaired_surrogates() {
        // A high surrogate followed by ASCII, by another high surrogate, and
        // at the very end; a low surrogate on its own.
        let out = decode(&[
            StringData::Utf16(&[0xD83D]),
            StringData::Ascii(b"x"),
            StringData::Utf16(&[0xD83D]),
            StringData::Utf16(&[0xD83D]),
            StringData::Utf16(&[0xDE00, 0xDE00, 0xD800]),
        ]);
        assert_eq!(out, "\u{FFFD}x\u{FFFD}😀\u{FFFD}\u{FFFD}");
        assert_eq!(decode(&[]), "");
        assert_eq!(decode(&[StringData::Ascii(b"")]), "");
    }

    #[test]
    fn lossy_decoder_reads_non_ascii_bytes_as_latin1() {
        assert_eq!(decode(&[StringData::Ascii(&[0x61, 0xE9])]), "aé");
    }
}
