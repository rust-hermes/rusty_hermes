//! Keeps the hand-written Rust mirror in `src/lib.rs` in step with the C API
//! in `src/binding.hpp`.
//!
//! * `declarations_match` parses both files and compares every function,
//!   callback typedef, enum constant, opaque handle and struct field: names,
//!   parameter counts, parameter types and return types.
//! * `layouts_match` writes a C++ file of `static_assert`s on the sizes and
//!   field offsets Rust computes for the `#[repr(C)]` structs, and on the
//!   values of the constants, and compiles it against `binding.hpp` with the
//!   C++ compiler for the target (syntax only, so it also works when
//!   cross-compiling).
//!
//! Both run as ordinary tests, so users of the crate pay nothing for them.

use libhermes_sys::*;
use std::collections::{BTreeMap, BTreeSet};
use std::mem::{align_of, offset_of, size_of};
use std::path::Path;

const HEADER: &str = include_str!("../src/binding.hpp");
const MIRROR: &str = include_str!("../src/lib.rs");

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// A type in a canonical spelling shared by both languages.
///
/// Byte-sized integers (`char`, `uint8_t`, `c_char`, `u8`) are one class:
/// pointers to them are passed interchangeably for text and bytes. A function
/// pointer typedef matches its `Option` in Rust: both are nullable.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ty {
    Unit,
    Named(String),
    Ptr { is_const: bool, to: Box<Ty> },
}

impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ty::Unit => write!(f, "()"),
            Ty::Named(n) => write!(f, "{n}"),
            Ty::Ptr { is_const, to } => {
                write!(f, "*{} {to}", if *is_const { "const" } else { "mut" })
            }
        }
    }
}

fn named(name: &str) -> Ty {
    let canonical = match name {
        "char" | "uint8_t" | "int8_t" | "c_char" | "c_uchar" | "c_schar" | "u8" | "i8" => "byte",
        "void" | "c_void" => "c_void",
        "size_t" | "usize" => "usize",
        "uint16_t" | "u16" => "u16",
        "unsigned" | "unsigned int" | "uint32_t" | "c_uint" | "u32" => "u32",
        "int" | "int32_t" | "c_int" | "i32" => "i32",
        "uint64_t" | "u64" => "u64",
        "int64_t" | "i64" => "i64",
        "double" | "c_double" | "f64" => "f64",
        "bool" => "bool",
        other => other,
    };
    Ty::Named(canonical.to_string())
}

/// Parse a C type such as `const struct HermesValue*` or `char**`.
fn c_type(text: &str, enums: &BTreeSet<String>) -> Ty {
    let text = text.replace('*', " * ");
    let mut base = Vec::new();
    let mut ptrs: Vec<bool> = Vec::new();
    // Whether a `const` applies to the pointee of the next `*`.
    let mut pending_const = false;
    for tok in text.split_whitespace() {
        match tok {
            "const" => pending_const = true,
            "*" => {
                ptrs.push(pending_const);
                pending_const = false;
            }
            "struct" | "union" => {}
            t if ptrs.is_empty() => base.push(t.to_string()),
            t => panic!("unexpected token {t:?} in C type {text:?}"),
        }
    }
    let base = base.join(" ");
    let base = match base.strip_prefix("enum ") {
        Some(_) => "i32".to_string(),
        None if enums.contains(&base) => "i32".to_string(),
        None => base,
    };
    let mut ty = if base == "void" && ptrs.is_empty() {
        Ty::Unit
    } else {
        named(&base)
    };
    for is_const in ptrs {
        ty = Ty::Ptr {
            is_const,
            to: Box::new(ty),
        };
    }
    ty
}

/// Parse a Rust type such as `*const HermesValue` or `Option<Callback>`.
fn rust_type(text: &str) -> Ty {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("*const ") {
        return Ty::Ptr {
            is_const: true,
            to: Box::new(rust_type(rest)),
        };
    }
    if let Some(rest) = text.strip_prefix("*mut ") {
        return Ty::Ptr {
            is_const: false,
            to: Box::new(rust_type(rest)),
        };
    }
    if let Some(inner) = text
        .strip_prefix("Option<")
        .and_then(|t| t.strip_suffix('>'))
    {
        return rust_type(inner);
    }
    if text == "()" || text.is_empty() {
        return Ty::Unit;
    }
    named(text)
}

// ---------------------------------------------------------------------------
// Declarations
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
struct Signature {
    params: Vec<(String, Ty)>,
    ret: Ty,
}

impl std::fmt::Display for Signature {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let params: Vec<String> = self.params.iter().map(|(_, t)| t.to_string()).collect();
        write!(f, "({}) -> {}", params.join(", "), self.ret)
    }
}

#[derive(Default, Debug)]
struct Api {
    functions: BTreeMap<String, Signature>,
    callbacks: BTreeMap<String, Signature>,
    constants: BTreeMap<String, i64>,
    opaque: BTreeSet<String>,
    structs: BTreeMap<String, Vec<(String, Ty)>>,
}

/// Remove `//` and `/* */` comments.
fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("//") {
            rest = r.find('\n').map_or("", |i| &r[i..]);
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.find("*/").map_or("", |i| &r[i + 2..]);
        } else {
            let c = rest.chars().next().unwrap();
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// Split at `sep` outside of (), <> and {}.
fn split_top(text: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in text.chars() {
        match c {
            '(' | '<' | '{' => depth += 1,
            ')' | '>' | '}' => depth -= 1,
            _ => {}
        }
        // `->` and `=>` are not closing brackets.
        if c == '>' && (cur.ends_with('-') || cur.ends_with('=')) {
            depth += 1;
        }
        if c == sep && depth == 0 {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    parts
}

fn ident_at_end(text: &str) -> (&str, &str) {
    let text = text.trim_end();
    let start = text
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map_or(0, |i| i + 1);
    (text[..start].trim(), &text[start..])
}

fn header_api() -> Api {
    let lines: Vec<&str> = HEADER
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter(|l| l.trim() != "extern \"C\" {" && !l.trim().starts_with("} // extern \"C\""))
        .collect();
    let text = strip_comments(&lines.join("\n"));

    let mut api = Api::default();
    let mut enums = BTreeSet::new();
    let statements = split_top(&text, ';');
    // Enum names first: parameters may name them without the `enum` keyword.
    for stmt in &statements {
        let stmt = stmt.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(rest) = stmt.strip_prefix("enum ").filter(|r| r.contains('{')) {
            enums.insert(rest.split_whitespace().next().unwrap().to_string());
        }
    }
    let params_of = |list: &str| -> Vec<(String, Ty)> {
        let list = list.trim();
        if list == "void" || list.is_empty() {
            return Vec::new();
        }
        split_top(list, ',')
            .iter()
            .map(|p| {
                let (ty, name) = ident_at_end(p);
                (name.to_string(), c_type(ty, &enums))
            })
            .collect()
    };

    for stmt in statements {
        let stmt = stmt.split_whitespace().collect::<Vec<_>>().join(" ");
        if stmt.is_empty() {
            continue;
        }
        if let Some(rest) = stmt.strip_prefix("typedef ") {
            if let Some(open) = rest.find("(*") {
                let ret = c_type(&rest[..open], &enums);
                let close = rest[open..].find(')').unwrap() + open;
                let name = rest[open + 2..close].trim().to_string();
                let args = &rest[close + 1..];
                let args = args
                    .trim()
                    .strip_prefix('(')
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap();
                let params = params_of(args);
                api.callbacks.insert(name, Signature { params, ret });
            } else {
                let (_, name) = ident_at_end(rest);
                api.opaque.insert(name.to_string());
            }
        } else if let Some(rest) = stmt.strip_prefix("enum ").filter(|r| r.contains('{')) {
            let body = &rest[rest.find('{').unwrap() + 1..rest.rfind('}').unwrap()];
            for e in split_top(body, ',') {
                let (name, value) = e.split_once('=').expect("enumerators have explicit values");
                api.constants
                    .insert(name.trim().to_string(), value.trim().parse().unwrap());
            }
        } else if let Some(rest) = stmt.strip_prefix("struct ").filter(|r| r.contains('{')) {
            // A definition, not a function returning `struct HermesValue`.
            let name = rest.split_whitespace().next().unwrap().to_string();
            let body = &rest[rest.find('{').unwrap() + 1..rest.rfind('}').unwrap()];
            let mut fields = Vec::new();
            for f in split_top(body, ';') {
                if f.contains('{') {
                    // The anonymous union in HermesValue: checked by layout.
                    let (_, fname) = ident_at_end(&f);
                    fields.push((fname.to_string(), Ty::Named("union".into())));
                    continue;
                }
                let (ty, fname) = ident_at_end(&f);
                fields.push((fname.to_string(), c_type(ty, &enums)));
            }
            api.structs.insert(name, fields);
        } else {
            let open = stmt.find('(').unwrap_or_else(|| panic!("unparsed: {stmt}"));
            let (ret, name) = ident_at_end(&stmt[..open]);
            let args = stmt[open..]
                .strip_prefix('(')
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            api.functions.insert(
                name.to_string(),
                Signature {
                    params: params_of(args),
                    ret: c_type(ret, &enums),
                },
            );
        }
    }
    api
}

fn rust_signature(rest: &str) -> Signature {
    // `(params) -> ret` or `(params)`.
    let rest = rest.trim();
    let mut depth = 0;
    let mut close = 0;
    for (i, c) in rest.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = i;
                    break;
                }
            }
            _ => {}
        }
    }
    let params = split_top(&rest[1..close], ',')
        .iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let (name, ty) = p.split_once(':').unwrap();
            (name.trim().to_string(), rust_type(ty))
        })
        .collect();
    let ret = rest[close + 1..]
        .trim()
        .strip_prefix("->")
        .map_or(Ty::Unit, rust_type);
    Signature { params, ret }
}

fn mirror_api() -> Api {
    let text = strip_comments(MIRROR);
    // Drop attributes; none of them span a declaration we parse.
    let text: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let mut api = Api::default();

    for stmt in split_top(&text, ';') {
        let stmt = stmt.split_whitespace().collect::<Vec<_>>().join(" ");
        // Item boundaries for brace-delimited items (`struct X { .. }`) are
        // not semicolons; split those off first.
        for item in split_braced_items(&stmt) {
            parse_rust_item(&item, &mut api);
        }
    }
    api
}

/// Split a statement into the brace-delimited items it starts with and the
/// final `;`-terminated item.
fn split_braced_items(stmt: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in stmt.chars() {
        cur.push(c);
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    items.push(std::mem::take(&mut cur).trim().to_string());
                }
            }
            _ => {}
        }
    }
    if !cur.trim().is_empty() {
        items.push(cur.trim().to_string());
    }
    items
}

fn parse_rust_item(item: &str, api: &mut Api) {
    if let Some(rest) = item.strip_prefix("unsafe extern \"C\" {") {
        let body = rest.strip_suffix('}').unwrap();
        for decl in split_top(body, ';') {
            let decl = decl.trim();
            if decl.is_empty() {
                continue;
            }
            let rest = decl
                .strip_prefix("pub fn ")
                .unwrap_or_else(|| panic!("unparsed extern item: {decl}"));
            let open = rest.find('(').unwrap();
            api.functions.insert(
                rest[..open].trim().to_string(),
                rust_signature(&rest[open..]),
            );
        }
    } else if let Some(rest) = item.strip_prefix("pub type ") {
        let (name, def) = rest.split_once('=').unwrap();
        if let Some(sig) = def.trim().strip_prefix("unsafe extern \"C\" fn") {
            api.callbacks
                .insert(name.trim().to_string(), rust_signature(sig));
        }
    } else if let Some(rest) = item.strip_prefix("pub const ") {
        let (name, rest) = rest.split_once(':').unwrap();
        let (_, value) = rest.split_once('=').unwrap();
        if let Ok(v) = value.trim().parse() {
            api.constants.insert(name.trim().to_string(), v);
        }
    } else if let Some(rest) = item
        .strip_prefix("pub struct ")
        .or_else(|| item.strip_prefix("pub union "))
    {
        let name = rest.split_whitespace().next().unwrap().to_string();
        let body = &rest[rest.find('{').unwrap() + 1..rest.rfind('}').unwrap()];
        let fields: Vec<(String, Ty)> = split_top(body, ',')
            .iter()
            .filter(|f| !f.trim().is_empty())
            .map(|f| {
                let (n, t) = f.split_once(':').unwrap();
                let n = n.trim().trim_start_matches("pub ").trim().to_string();
                (n, rust_type(t))
            })
            .collect();
        if fields.len() == 1 && fields[0].0 == "_private" {
            api.opaque.insert(name);
        } else {
            api.structs.insert(name, fields);
        }
    }
}

fn compare_signatures(
    what: &str,
    header: &BTreeMap<String, Signature>,
    mirror: &BTreeMap<String, Signature>,
    errors: &mut Vec<String>,
) {
    for name in header.keys().filter(|n| !mirror.contains_key(*n)) {
        errors.push(format!("{what} {name} is in binding.hpp but not in lib.rs"));
    }
    for name in mirror.keys().filter(|n| !header.contains_key(*n)) {
        errors.push(format!("{what} {name} is in lib.rs but not in binding.hpp"));
    }
    for (name, h) in header {
        let Some(m) = mirror.get(name) else { continue };
        if h.params.len() != m.params.len() {
            errors.push(format!(
                "{what} {name}: {} parameters in binding.hpp, {} in lib.rs",
                h.params.len(),
                m.params.len()
            ));
        } else {
            for (i, ((hn, ht), (_, mt))) in h.params.iter().zip(&m.params).enumerate() {
                if ht != mt {
                    errors.push(format!(
                        "{what} {name}: parameter {i} ({hn}) is {ht} in binding.hpp, {mt} in lib.rs"
                    ));
                }
            }
        }
        if h.ret != m.ret {
            errors.push(format!(
                "{what} {name}: returns {} in binding.hpp, {} in lib.rs",
                h.ret, m.ret
            ));
        }
    }
}

#[test]
fn declarations_match() {
    let header = header_api();
    let mirror = mirror_api();
    // Guard against a parser that silently finds nothing.
    assert!(header.functions.len() > 150, "{}", header.functions.len());
    assert!(header.callbacks.len() > 15, "{}", header.callbacks.len());

    let mut errors = Vec::new();
    compare_signatures(
        "function",
        &header.functions,
        &mirror.functions,
        &mut errors,
    );
    compare_signatures(
        "callback",
        &header.callbacks,
        &mirror.callbacks,
        &mut errors,
    );

    for (name, value) in &header.constants {
        match mirror.constants.get(name) {
            None => errors.push(format!("constant {name} is missing from lib.rs")),
            Some(v) if v != value => errors.push(format!(
                "constant {name} is {value} in binding.hpp, {v} in lib.rs"
            )),
            Some(_) => {}
        }
    }
    for name in mirror.constants.keys() {
        if name.starts_with("Hermes") && !header.constants.contains_key(name) {
            errors.push(format!(
                "constant {name} is in lib.rs but not in binding.hpp"
            ));
        }
    }

    for name in header.opaque.difference(&mirror.opaque) {
        errors.push(format!("opaque type {name} is missing from lib.rs"));
    }
    for name in mirror.opaque.difference(&header.opaque) {
        errors.push(format!(
            "opaque type {name} is in lib.rs but not in binding.hpp"
        ));
    }

    for (name, fields) in &header.structs {
        let Some(m) = mirror.structs.get(name) else {
            errors.push(format!("struct {name} is missing from lib.rs"));
            continue;
        };
        let hn: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
        let mn: Vec<&str> = m.iter().map(|(n, _)| n.as_str()).collect();
        if hn != mn {
            errors.push(format!(
                "struct {name}: fields {hn:?} in binding.hpp, {mn:?} in lib.rs"
            ));
            continue;
        }
        for ((field, ht), (_, mt)) in fields.iter().zip(m) {
            // `kind` is an enum in C and an i32 in Rust; the union is checked
            // by layouts_match.
            if *ht == Ty::Named("union".into()) {
                continue;
            }
            if ht != mt {
                errors.push(format!(
                    "struct {name}: field {field} is {ht} in binding.hpp, {mt} in lib.rs"
                ));
            }
        }
    }

    assert!(
        errors.is_empty(),
        "lib.rs and binding.hpp differ:\n{}",
        errors.join("\n")
    );
}

/// Every function binding.hpp declares is defined by one of the C++ sources,
/// so that nothing in the mirror can fail to link.
#[test]
fn declarations_are_defined() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = String::new();
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "cc") {
            sources.push_str(&std::fs::read_to_string(&path).unwrap());
        }
    }
    // A definition starts a line: `ret name(` at column 0 or on its own line.
    let defined: BTreeSet<&str> = sources
        .lines()
        .filter(|l| !l.starts_with(' ') && !l.starts_with("//"))
        .filter_map(|l| {
            let open = l.find("hermes__")?;
            let rest = &l[open..];
            let end = rest.find('(')?;
            Some(&rest[..end])
        })
        .collect();
    let header = header_api();
    let missing: Vec<&String> = header
        .functions
        .keys()
        .filter(|n| !defined.contains(n.as_str()))
        .collect();
    assert!(missing.is_empty(), "declared but not defined: {missing:?}");
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

/// `static_assert`s on the size, alignment and field offsets of a
/// `#[repr(C)]` struct as Rust lays it out, and the field names.
macro_rules! layout {
    ($ty:ident { $($field:ident),* $(,)? }) => {{
        let mut asserts = vec![
            format!(
                "static_assert(sizeof({0}) == {1}, \"sizeof({0}) is {1} in Rust\");",
                stringify!($ty),
                size_of::<$ty>()
            ),
            format!(
                "static_assert(alignof({0}) == {1}, \"alignof({0}) is {1} in Rust\");",
                stringify!($ty),
                align_of::<$ty>()
            ),
        ];
        $(
            asserts.push(format!(
                "static_assert(offsetof({0}, {1}) == {2}, \"{0}::{1} is at {2} in Rust\");",
                stringify!($ty),
                stringify!($field),
                offset_of!($ty, $field)
            ));
        )*
        (stringify!($ty), vec![$(stringify!($field)),*], asserts)
    }};
}

#[test]
fn layouts_match() {
    let structs = [
        layout!(HermesValue { kind, data }),
        layout!(HermesCompileOptions {
            optimize,
            inline_max_size,
            emit_async_break_check,
            enable_es6_block_scoping,
            enable_async_generators,
        }),
        layout!(HermesHeapStatsUpdate {
            fragment_index,
            num_objects,
            num_bytes,
        }),
        layout!(HermesRuntimeConfig {
            enable_eval,
            es6_proxy,
            intl,
            enable_generator,
            enable_block_scoping,
            enable_hermes_internal,
            enable_hermes_internal_test_methods,
            max_num_registers,
            enable_jit,
            force_jit,
            jit_threshold,
            jit_memory_limit,
            enable_async_generators,
            bytecode_warmup_percent,
            randomize_memory_layout,
            idle_time_gc,
            async_break_check_in_eval,
            optimized_eval,
            verify_eval_ir,
            native_stack_gap,
            enable_sample_profiling,
            track_io,
            vm_experiment_flags,
            jit_max_recompiles,
            jit_recompile_threshold,
            compilation_mode,
            test262,
            gc_init_heap_size,
            gc_max_heap_size,
            gc_name,
            gc_name_len,
            gc_should_record_stats,
            gc_occupancy_target,
            gc_should_release_unused,
            gc_alloc_in_young,
            gc_revert_to_yg_at_tti,
            gc_overwrite_dead_yg_objects,
            gc_tripwire_limit,
            gc_tripwire_callback,
            gc_tripwire_user_data,
            gc_tripwire_finalizer,
        }),
    ];

    // The field lists above must cover every field of the C structs, or a
    // new field would go unchecked.
    let header = header_api();
    let mut probe =
        String::from("#include \"binding.hpp\"\n#include <cstddef>\n#include <cstdint>\n\n");
    for (name, fields, asserts) in &structs {
        let declared: Vec<&str> = header.structs[*name]
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        assert_eq!(
            &declared, fields,
            "fields of {name} checked by layouts_match"
        );
        for a in asserts {
            probe.push_str(a);
            probe.push('\n');
        }
    }
    assert_eq!(
        header.structs.len(),
        structs.len(),
        "every struct in binding.hpp is checked by layouts_match"
    );

    probe.push_str(&format!(
        "static_assert(sizeof(HermesValue::data) == {0}, \"HermesValueData is {0} bytes in Rust\");\n",
        size_of::<HermesValueData>()
    ));
    probe.push_str(&format!(
        "static_assert(alignof(decltype(HermesValue::data)) == {0}, \"HermesValueData aligns to {0} in Rust\");\n",
        align_of::<HermesValueData>()
    ));
    for e in [
        "HermesValueKind",
        "HermesErrorKind",
        "HermesDiagnosticKind",
        "HermesCompilationMode",
        "HermesReleaseUnused",
    ] {
        probe.push_str(&format!(
            "static_assert(sizeof(enum {e}) == sizeof(int32_t), \"enum {e} is an i32 in Rust\");\n"
        ));
    }
    for (name, value) in &mirror_api().constants {
        if header.constants.contains_key(name) {
            probe.push_str(&format!(
                "static_assert({name} == {value}, \"{name} is {value} in Rust\");\n"
            ));
        }
    }

    let out_dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let probe_path = out_dir.join("libhermes_sys_layout_probe.cc");
    std::fs::write(&probe_path, &probe).unwrap();

    let compiler = cc::Build::new()
        .cpp(true)
        .target(env!("LIBHERMES_SYS_TARGET"))
        .host(env!("LIBHERMES_SYS_HOST"))
        .opt_level(0)
        .cargo_metadata(false)
        .get_compiler();
    let mut cmd = compiler.to_command();
    if compiler.is_like_msvc() {
        cmd.args(["/std:c++17", "/Zs"]);
    } else {
        cmd.args(["-std=c++17", "-fsyntax-only"]);
    }
    cmd.arg("-I")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src"))
        .arg(&probe_path);
    let output = cmd.output().expect("running the C++ compiler");
    assert!(
        output.status.success(),
        "the Rust layout of the FFI types differs from binding.hpp ({}):\n{}{}",
        probe_path.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
