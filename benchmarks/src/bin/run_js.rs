//! Evaluate one JavaScript or Hermes bytecode file, with a global `print`,
//! on rusty_hermes or on Hermes through JSI from C++.
//!
//! ```text
//! run_js [--engine rust|jsi] [--eager] FILE
//! ```
//!
//! The script's output goes to stdout and the evaluation time to stderr, as
//! `eval_ms <milliseconds>`. `--eager` compiles source eagerly
//! (`CompilationMode::ForceEager`, rust only). The `octane` binary runs this
//! once per measurement, so every run starts from a fresh process.

use std::process::ExitCode;

use rusty_hermes::{CompilationMode, Runtime, RuntimeConfig};
use rusty_hermes_benches::{Engine, jsi, wrapper};

fn main() -> ExitCode {
    let mut engine = Engine::Rust;
    let mut eager = false;
    let mut file = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--engine" => match args.next().as_deref().and_then(Engine::parse) {
                Some(e) => engine = e,
                None => return usage("--engine takes rust or jsi"),
            },
            "--eager" => eager = true,
            _ if file.is_none() && !arg.starts_with("--") => file = Some(arg),
            _ => return usage(&format!("unexpected argument {arg}")),
        }
    }
    let Some(file) = file else {
        return usage("no file given");
    };
    let data = match std::fs::read(&file) {
        Ok(data) => data,
        Err(e) => {
            eprintln!("run_js: {file}: {e}");
            return ExitCode::FAILURE;
        }
    };

    let elapsed = match engine {
        Engine::Jsi => {
            if eager {
                return usage("--eager is only supported with --engine rust");
            }
            jsi::eval_file(&data, &file)
        }
        Engine::Rust => {
            let rt = if eager {
                let config = RuntimeConfig::builder()
                    .compilation_mode(CompilationMode::ForceEager)
                    .build();
                Runtime::with_config(config)
            } else {
                Runtime::new()
            };
            match rt {
                Ok(rt) => wrapper::eval_file(&rt, &data, &file),
                Err(e) => {
                    eprintln!("run_js: {e}");
                    None
                }
            }
        }
    };
    match elapsed {
        Some(d) => {
            eprintln!("eval_ms {:.3}", d.as_secs_f64() * 1e3);
            ExitCode::SUCCESS
        }
        None => ExitCode::FAILURE,
    }
}

fn usage(problem: &str) -> ExitCode {
    eprintln!("run_js: {problem}\nusage: run_js [--engine rust|jsi] [--eager] FILE");
    ExitCode::FAILURE
}
