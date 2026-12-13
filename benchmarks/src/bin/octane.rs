//! The Octane suite (from the Hermes submodule) on six configurations:
//!
//! | config     | engine                              | input             |
//! |------------|-------------------------------------|-------------------|
//! | `cli-src`  | the stock `hermes` tool             | JavaScript source |
//! | `jsi-src`  | Hermes through JSI from C++         | JavaScript source |
//! | `rust-src` | rusty_hermes                        | JavaScript source |
//! | `cli-hbc`  | the stock `hermes` tool             | `hermesc -O` bytecode |
//! | `jsi-hbc`  | Hermes through JSI from C++         | `hermesc -O` bytecode |
//! | `rust-hbc` | rusty_hermes                        | `hermesc -O` bytecode |
//!
//! ```text
//! cargo build -p rusty_hermes_benches --release
//! cargo run -p rusty_hermes_benches --release --bin octane -- [options]
//!
//!   --runs N        runs per benchmark and config; the median is shown (3)
//!   --bench NAME    only this benchmark; may be given more than once
//!   --source-only   skip the bytecode and `hermes` tool configs, which
//!                   build the `hermes` and `hermesc` tools with CMake first
//! ```
//!
//! Scores are Octane's: higher is better. Every run is a fresh process; the
//! rust and jsi configs run the `run_js` binary next to this one, so build
//! the whole crate first.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use rusty_hermes_benches::{HERMES_BUILD_DIR, HERMES_SRC_DIR, median};

const BENCHMARKS: &[&str] = &[
    "richards",
    "deltablue",
    "crypto",
    "raytrace",
    "earley-boyer",
    "regexp",
    "splay",
    "navier-stokes",
    "box2d",
    "pdfjs",
    "gbemu",
    "typescript",
    "zlib",
    "mandreel",
];

const CONFIGS: &[&str] = &[
    "cli-src", "jsi-src", "rust-src", "cli-hbc", "jsi-hbc", "rust-hbc",
];

fn exe(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("octane: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut runs = 3usize;
    let mut only = Vec::new();
    let mut source_only = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => {
                runs = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|&n| n > 0)
                    .ok_or("--runs takes a positive number")?
            }
            "--bench" => only.push(args.next().ok_or("--bench takes a name")?),
            "--source-only" => source_only = true,
            _ => return Err(format!("unknown argument {arg}")),
        }
    }

    let octane = Path::new(HERMES_SRC_DIR).join("benchmarks/octane");
    let build = Path::new(HERMES_BUILD_DIR);
    let run_js = exe(
        std::env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .unwrap(),
        "run_js",
    );
    if !run_js.exists() {
        return Err(format!(
            "{} not found: build the whole crate first (cargo build -p rusty_hermes_benches --release)",
            run_js.display()
        ));
    }
    let benches: Vec<&'static str> = BENCHMARKS
        .iter()
        .copied()
        .filter(|b| only.is_empty() || only.iter().any(|o| o == b))
        .filter(|b| octane.join(format!("{b}.js")).exists())
        .collect();
    if benches.is_empty() {
        return Err(format!("no benchmarks to run in {}", octane.display()));
    }
    let configs: Vec<&'static str> = CONFIGS
        .iter()
        .copied()
        .filter(|c| !source_only || matches!(*c, "jsi-src" | "rust-src"))
        .collect();

    // The stock tools, built in the same CMake tree and with the same
    // settings as the engine rusty_hermes links.
    let hermes = exe(&build.join("bin"), "hermes");
    let hbc_dir = build.with_file_name("rhb-octane-hbc");
    if !source_only {
        if HERMES_BUILD_DIR.is_empty() {
            return Err(
                "libhermes-sys used a prebuilt engine, so there is no Hermes build to \
                        build the hermes tools in: build with RUSTY_HERMES_FROM_SOURCE=1, or \
                        pass --source-only"
                    .into(),
            );
        }
        eprintln!(
            "building the hermes and hermesc tools in {}",
            build.display()
        );
        let status = Command::new("cmake")
            .args(["--build"])
            .arg(build)
            .args(["--target", "hermes", "hermesc"])
            .status()
            .map_err(|e| format!("running cmake: {e}"))?;
        if !status.success() {
            return Err("building the hermes tools failed (or pass --source-only)".into());
        }
        std::fs::create_dir_all(&hbc_dir).map_err(|e| e.to_string())?;
        let hermesc = exe(&build.join("bin"), "hermesc");
        for b in &benches {
            let status = Command::new(&hermesc)
                .args(["-O", "-emit-binary", "-w", "-out"])
                .arg(hbc_dir.join(format!("{b}.hbc")))
                .arg(octane.join(format!("{b}.js")))
                .status()
                .map_err(|e| format!("running hermesc: {e}"))?;
            if !status.success() {
                return Err(format!("compiling {b} to bytecode failed"));
            }
        }
    }

    // scores[bench][config]
    let mut scores: Scores = BTreeMap::new();
    for b in &benches {
        let src = octane.join(format!("{b}.js"));
        let hbc = hbc_dir.join(format!("{b}.hbc"));
        for _ in 0..runs {
            // Alternate the configs, so drift in the machine's speed affects
            // all of them alike.
            for &config in &configs {
                let input = if config.ends_with("-hbc") { &hbc } else { &src };
                let mut cmd = match config.split('-').next().unwrap() {
                    "cli" => Command::new(&hermes),
                    engine => {
                        let mut c = Command::new(&run_js);
                        c.args(["--engine", engine]);
                        c
                    }
                };
                let output = cmd.arg(input).output().map_err(|e| e.to_string())?;
                let stdout = String::from_utf8_lossy(&output.stdout);
                match score(&stdout) {
                    Some(s) if output.status.success() => {
                        scores
                            .entry(b)
                            .or_default()
                            .entry(config)
                            .or_default()
                            .push(s);
                    }
                    _ => eprintln!(
                        "{b} {config}: failed\n{}",
                        String::from_utf8_lossy(&output.stderr).trim_end()
                    ),
                }
            }
        }
        eprintln!("{b} done");
    }

    print_table(&benches, &configs, &mut scores);
    Ok(())
}

/// The score in an Octane benchmark's output: its last `<Name> <score>` line.
fn score(stdout: &str) -> Option<f64> {
    stdout.lines().rev().find_map(|line| {
        let (name, value) = line.trim().rsplit_once(' ')?;
        let named = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        named.then(|| value.parse().ok()).flatten()
    })
}

/// Scores by benchmark, then config.
type Scores = BTreeMap<&'static str, BTreeMap<&'static str, Vec<f64>>>;

fn print_table(benches: &[&'static str], configs: &[&'static str], scores: &mut Scores) {
    let ratios: &[(&str, &str, &str)] = &[
        ("rust/jsi src", "rust-src", "jsi-src"),
        ("rust/jsi hbc", "rust-hbc", "jsi-hbc"),
        ("rust/cli hbc", "rust-hbc", "cli-hbc"),
    ];
    let ratios: Vec<_> = ratios
        .iter()
        .filter(|(_, a, b)| configs.contains(a) && configs.contains(b))
        .collect();

    println!(
        "| benchmark | {} | {} |",
        configs.join(" | "),
        ratios.iter().map(|r| r.0).collect::<Vec<_>>().join(" | ")
    );
    println!("|---|{}", "---:|".repeat(configs.len() + ratios.len()));
    let mut logs: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for b in benches {
        let medians: BTreeMap<&str, f64> = scores
            .get_mut(b)
            .map(|per| per.iter_mut().map(|(c, v)| (*c, median(v))).collect())
            .unwrap_or_default();
        for (c, m) in &medians {
            logs.entry(c).or_default().push(m.ln());
        }
        print_row(b, configs, &ratios, &medians);
    }
    let geomeans: BTreeMap<&str, f64> = logs
        .iter()
        .filter(|(_, v)| v.len() == benches.len())
        .map(|(c, v)| (*c, (v.iter().sum::<f64>() / v.len() as f64).exp()))
        .collect();
    print_row("**geomean**", configs, &ratios, &geomeans);
}

fn print_row(
    name: &str,
    configs: &[&str],
    ratios: &[&(&str, &str, &str)],
    values: &BTreeMap<&str, f64>,
) {
    let cells: Vec<String> = configs
        .iter()
        .map(|c| values.get(c).map_or("-".into(), |v| format!("{v:.0}")))
        .collect();
    let ratio_cells: Vec<String> = ratios
        .iter()
        .map(|(_, a, b)| match (values.get(a), values.get(b)) {
            (Some(a), Some(b)) => format!("{:.1}%", a / b * 100.0),
            _ => "-".into(),
        })
        .collect();
    println!(
        "| {name} | {} | {} |",
        cells.join(" | "),
        ratio_cells.join(" | ")
    );
}
