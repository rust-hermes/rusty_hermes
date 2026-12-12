//! Results of the code coverage profiler.

use std::collections::HashMap;

/// A function that ran while the code coverage profiler was enabled. See
/// [`Runtime::executed_functions`](crate::Runtime::executed_functions).
///
/// The two numbers mean one of two things, and the engine does not say
/// which:
///
/// - Usually, as for code evaluated from source, `segment_id` is the
///   bytecode segment and `virtual_offset` the function's virtual offset in
///   it, and `source` is the source URL. For a classic (unsegmented) bundle
///   the segment is always 0.
/// - When the bytecode carries debug locations for the function,
///   `segment_id` is its zero-based line, `virtual_offset` its zero-based
///   column, and `source` the file name from the debug info.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExecutedFunction {
    /// The bytecode segment, or the zero-based line.
    pub segment_id: u32,
    /// The function's virtual offset in the segment, or the zero-based
    /// column.
    pub virtual_offset: u32,
    /// The source URL, or the file name from the debug info.
    pub source: String,
}

impl ExecutedFunction {
    /// Parse upstream's `"<u32>:<u32>:<source>"`. The source may itself
    /// contain ':', so only the first two are separators.
    fn parse(s: &str) -> Option<Self> {
        let mut parts = s.splitn(3, ':');
        let segment_id = parse_u32(parts.next()?)?;
        let virtual_offset = parse_u32(parts.next()?)?;
        let source = parts.next()?.to_owned();
        Some(Self {
            segment_id,
            virtual_offset,
            source,
        })
    }
}

fn parse_u32(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Decode the buffer written by `hermes__GetExecutedFunctionsAlloc`.
///
/// Leaves out the functions of this crate's own helper script.
pub(crate) fn decode(buf: &[u8]) -> Option<HashMap<String, Vec<ExecutedFunction>>> {
    let mut r = Reader(buf);
    let runtimes = r.count()?;
    let mut out = HashMap::with_capacity(runtimes.min(1024));
    for _ in 0..runtimes {
        let name = r.counted()?;
        let n = r.count()?;
        let mut funcs = Vec::with_capacity(n.min(1 << 16));
        for _ in 0..n {
            let f = ExecutedFunction::parse(&r.counted()?)?;
            if f.source != crate::helpers::SOURCE_URL {
                funcs.push(f);
            }
        }
        out.insert(name, funcs);
    }
    r.0.is_empty().then_some(out)
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    /// A decimal number followed by `end`.
    fn number(&mut self, end: u8) -> Option<usize> {
        let pos = self.0.iter().position(|&b| b == end)?;
        let digits = std::str::from_utf8(&self.0[..pos]).ok()?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n = digits.parse().ok()?;
        self.0 = &self.0[pos + 1..];
        Some(n)
    }

    fn count(&mut self) -> Option<usize> {
        self.number(b';')
    }

    /// `<len>:<bytes>`, converted lossily to UTF-8.
    fn counted(&mut self) -> Option<String> {
        let len = self.number(b':')?;
        if len > self.0.len() {
            return None;
        }
        let (s, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(String::from_utf8_lossy(s).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_counted_strings() {
        let buf = b"2;2:rt1;8:0:66:a:b3:\x0012\x30;";
        let map = decode(buf).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(
            map["rt"],
            vec![ExecutedFunction {
                segment_id: 0,
                virtual_offset: 66,
                source: "a:b".into(),
            }]
        );
        assert_eq!(map["\x0012"], vec![]);
    }

    #[test]
    fn skips_helper_script() {
        let entry = format!("0:1:{}", crate::helpers::SOURCE_URL);
        let buf = format!("1;0:1;{}:{entry}", entry.len());
        assert_eq!(decode(buf.as_bytes()).unwrap()[""], vec![]);
    }

    #[test]
    fn rejects_malformed_input() {
        for bad in [
            &b""[..],
            b"1;",
            b"1;2:rt",
            b"1;2:rt1;9:0:0:x",
            b"1;2:rt1;3:0:0",
            b"1;2:rt1;5:x:0:a",
            b"1;2:rt1;5:-1:0:",
            b"1;2:rt0;junk",
            b"+1;",
        ] {
            assert!(decode(bad).is_none(), "{bad:?}");
        }
    }
}
