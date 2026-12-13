//! Shared code for the benchmark binaries: the cases, and how each engine
//! runs them.
//!
//! Every case is run on two engines doing the same work:
//!
//! * [`Engine::Rust`]: rusty_hermes (`src/wrapper.rs`).
//! * [`Engine::Jsi`]: Hermes used directly from C++ through JSI
//!   (`cpp/jsi_bench.cpp`), the baseline.
//!
//! Cases that loop in JavaScript run the very same source on both engines.

use std::time::Duration;

pub mod jsi;
pub mod wrapper;

/// Where the Hermes build that libhermes-sys produced lives; empty when it
/// used a prebuilt engine instead of building Hermes from source.
pub const HERMES_BUILD_DIR: &str = env!("RHB_HERMES_BUILD_DIR");
/// The Hermes source tree (the libhermes-sys submodule).
pub const HERMES_SRC_DIR: &str = env!("RHB_HERMES_SRC_DIR");

/// The engine a case runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// Hermes through JSI from C++: the baseline.
    Jsi,
    /// rusty_hermes.
    Rust,
}

impl Engine {
    pub const ALL: [Engine; 2] = [Engine::Jsi, Engine::Rust];

    pub fn name(self) -> &'static str {
        match self {
            Engine::Jsi => "jsi",
            Engine::Rust => "rust",
        }
    }

    pub fn parse(s: &str) -> Option<Engine> {
        Engine::ALL.into_iter().find(|e| e.name() == s)
    }
}

/// An operation driven from the host, rather than from a JavaScript loop.
/// The numbers are shared with `cpp/jsi_bench.cpp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum NativeOp {
    /// Call a JavaScript function with two numbers.
    CallJs = 0,
    /// Set a numeric property.
    SetProperty = 1,
    /// Get a numeric property.
    GetProperty = 2,
    /// Create a short string.
    NewString = 3,
    /// Read a short string into a host string.
    ReadString = 4,
    /// Evaluate `1 + 2`.
    EvalSmall = 5,
}

/// What a case measures.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// A JavaScript loop running `body` (with `s` and `i` in scope).
    JsLoop { body: &'static str },
    /// A host loop.
    Native(NativeOp),
    /// Creating and destroying runtimes.
    RuntimeNew,
}

/// One benchmark case.
#[derive(Clone, Copy, Debug)]
pub struct Case {
    /// Used with `--case`.
    pub name: &'static str,
    /// Shown in the results table.
    pub description: &'static str,
    pub kind: Kind,
    /// Operations per measurement at the default scale.
    pub iters: u64,
}

pub const CASES: &[Case] = &[
    Case {
        name: "js-call",
        description: "JS calls a JS function (baseline)",
        kind: Kind::JsLoop {
            body: "s = jsAdd(s, i);",
        },
        iters: 5_000_000,
    },
    Case {
        name: "host-noop",
        description: "JS calls an empty host function",
        kind: Kind::JsLoop { body: "noop();" },
        iters: 5_000_000,
    },
    Case {
        name: "host-add-op",
        description: "JS calls add(a, b): #[hermes_op]",
        kind: Kind::JsLoop {
            body: "s = add(s, i);",
        },
        iters: 5_000_000,
    },
    Case {
        name: "host-add-closure",
        description: "JS calls add(a, b): from_closure",
        kind: Kind::JsLoop {
            body: "s = addClosure(s, i);",
        },
        iters: 5_000_000,
    },
    Case {
        name: "host-strlen",
        description: "JS calls strlen('hello world')",
        kind: Kind::JsLoop {
            body: "s += strlen('hello world');",
        },
        iters: 5_000_000,
    },
    Case {
        name: "call-js",
        description: "host calls a JS function",
        kind: Kind::Native(NativeOp::CallJs),
        iters: 2_000_000,
    },
    Case {
        name: "set-property",
        description: "host sets a property",
        kind: Kind::Native(NativeOp::SetProperty),
        iters: 2_000_000,
    },
    Case {
        name: "get-property",
        description: "host gets a property",
        kind: Kind::Native(NativeOp::GetProperty),
        iters: 2_000_000,
    },
    Case {
        name: "new-string",
        description: "host creates a string",
        kind: Kind::Native(NativeOp::NewString),
        iters: 2_000_000,
    },
    Case {
        name: "read-string",
        description: "host reads a string",
        kind: Kind::Native(NativeOp::ReadString),
        iters: 2_000_000,
    },
    Case {
        name: "eval-small",
        description: "evaluate `1 + 2`",
        kind: Kind::Native(NativeOp::EvalSmall),
        iters: 20_000,
    },
    Case {
        name: "runtime-new",
        description: "create and drop a runtime",
        kind: Kind::RuntimeNew,
        iters: 200,
    },
];

/// The source of a JavaScript loop case: evaluates to a function that runs
/// `body` as many times as its argument says.
pub fn js_loop_source(body: &str) -> String {
    format!("(function (n) {{ var s = 0; for (var i = 0; i < n; i++) {{ {body} }} return s; }})")
}

/// How many times a JavaScript loop case runs before it is measured: enough
/// to compile the function and resolve its globals. A fixed count, so it
/// cancels out of differences between runs of different lengths.
pub const JS_WARMUP_ITERS: u64 = 1000;

/// Run `case` once on `engine` with `iters` operations; the elapsed time of
/// the measured part, or `None` if the engine failed (the reason is printed).
pub fn run(engine: Engine, case: &Case, iters: u64) -> Option<Duration> {
    match engine {
        Engine::Jsi => jsi::run(case, iters),
        Engine::Rust => wrapper::run(case, iters),
    }
}

/// The median of `values`, which must not be empty.
pub fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}
