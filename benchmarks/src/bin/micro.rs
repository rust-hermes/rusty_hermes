//! Microbenchmarks of the host/JavaScript boundary: each case on Hermes
//! through JSI from C++ (the baseline) and on rusty_hermes.
//!
//! ```text
//! cargo run -p rusty_hermes_benches --release --bin micro -- [options]
//!
//!   --repeats N    measurements per case and engine; the median is shown (5)
//!   --scale F      multiply every case's operation count by F (1.0)
//!   --case NAME    only this case; may be given more than once
//!   --engine NAME  only this engine: jsi or rust
//!   --iters N      exactly N operations per measurement
//!   --list         list the cases and exit
//! ```
//!
//! With one `--case`, one `--engine` and `--repeats 1` it just runs the case,
//! for profilers (see `callgrind.sh`).

use std::process::ExitCode;

use rusty_hermes_benches::{CASES, Case, Engine, median, run};

struct Options {
    repeats: usize,
    scale: f64,
    cases: Vec<String>,
    engine: Option<Engine>,
    iters: Option<u64>,
}

fn parse_args() -> Result<Option<Options>, String> {
    let mut opts = Options {
        repeats: 5,
        scale: 1.0,
        cases: Vec::new(),
        engine: None,
        iters: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--repeats" => opts.repeats = parse(&value()?)?,
            "--scale" => opts.scale = parse(&value()?)?,
            "--case" => opts.cases.push(value()?),
            "--engine" => {
                let v = value()?;
                opts.engine = Some(Engine::parse(&v).ok_or(format!("unknown engine {v}"))?);
            }
            "--iters" => opts.iters = Some(parse(&value()?)?),
            "--list" => {
                for c in CASES {
                    println!("{:<18} {}", c.name, c.description);
                }
                return Ok(None);
            }
            _ => return Err(format!("unknown argument {arg}")),
        }
    }
    if opts.repeats == 0 {
        return Err("--repeats must be at least 1".into());
    }
    if let Some(unknown) = opts
        .cases
        .iter()
        .find(|n| !CASES.iter().any(|c| c.name == *n))
    {
        return Err(format!("unknown case {unknown} (see --list)"));
    }
    Ok(Some(opts))
}

fn parse<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("invalid number {s}"))
}

fn main() -> ExitCode {
    let opts = match parse_args() {
        Ok(Some(opts)) => opts,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("micro: {e}");
            return ExitCode::FAILURE;
        }
    };
    let cases: Vec<&Case> = CASES
        .iter()
        .filter(|c| opts.cases.is_empty() || opts.cases.iter().any(|n| n == c.name))
        .collect();
    let engines: Vec<Engine> = Engine::ALL
        .into_iter()
        .filter(|e| opts.engine.is_none_or(|only| only == *e))
        .collect();

    println!(
        "| case | {} | difference |",
        engines
            .iter()
            .map(|e| format!("{} (ns/op)", e.name()))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    println!("|---|{}---:|", "---:|".repeat(engines.len()));
    let mut failed = false;
    for case in cases {
        let iters = opts
            .iters
            .unwrap_or_else(|| ((case.iters as f64 * opts.scale) as u64).max(1));
        let mut samples = vec![Vec::new(); engines.len()];
        // Alternate the engines, so drift in the machine's speed affects
        // both alike.
        for _ in 0..opts.repeats {
            for (i, &engine) in engines.iter().enumerate() {
                match run(engine, case, iters) {
                    Some(d) => samples[i].push(d.as_secs_f64() * 1e9 / iters as f64),
                    None => failed = true,
                }
            }
        }
        let medians: Vec<Option<f64>> = samples
            .iter_mut()
            .map(|s| (!s.is_empty()).then(|| median(s)))
            .collect();
        let cells: Vec<String> = medians
            .iter()
            .map(|m| m.map_or("failed".into(), |m| format!("{m:.1}")))
            .collect();
        let difference = match medians.as_slice() {
            [Some(jsi), Some(rust)] => {
                format!("{:+.1} ({:+.0}%)", rust - jsi, (rust / jsi - 1.0) * 100.0)
            }
            _ => String::new(),
        };
        println!(
            "| {} | {} | {difference} |",
            case.description,
            cells.join(" | ")
        );
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
