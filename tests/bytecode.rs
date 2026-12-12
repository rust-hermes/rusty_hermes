//! Tests for prepared JavaScript and Hermes bytecode, among the JSI APIs added
//! in the 2026 Hermes static_h update.

use rusty_hermes::Runtime;

// -- prepared JavaScript ------------------------------------------------------

/// Compile `source` to Hermes bytecode with the `hermesc` that the engine
/// build leaves next to the library, which therefore emits the bytecode
/// version this engine runs.
#[cfg(not(target_os = "wasi"))]
fn compile_to_bytecode(source: &str) -> Vec<u8> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    // The test binary lives somewhere below `target/<profile>`, and build
    // script output in `target/<profile>/build`: as `<package>-<hash>/out` or
    // as `<package>/<hash>/out`, depending on the cargo version.
    fn subdirs(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| Some(entry.ok()?.path()))
                    .collect()
            })
            .unwrap_or_default()
    }
    let exe = std::env::current_exe().unwrap();
    let compilers = exe
        .ancestors()
        .find_map(|dir| {
            let packages = subdirs(&dir.join("build"));
            let nested = packages.iter().flat_map(|package| subdirs(package));
            let compilers: Vec<_> = packages
                .iter()
                .cloned()
                .chain(nested)
                .map(|out| {
                    out.join("out/build/bin")
                        .join(format!("hermesc{}", std::env::consts::EXE_SUFFIX))
                })
                .filter(|hermesc| hermesc.is_file())
                .collect();
            (!compilers.is_empty()).then_some(compilers)
        })
        .unwrap_or_else(|| panic!("no hermesc in a build directory above {}", exe.display()));

    let stem = format!(
        "rusty_hermes_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let input = std::env::temp_dir().join(format!("{stem}.js"));
    let output = std::env::temp_dir().join(format!("{stem}.hbc"));
    std::fs::write(&input, source).unwrap();
    // An engine build left over from another Hermes revision may emit another
    // bytecode version, so take the first compiler whose output this engine
    // accepts.
    let bytecode = compilers.iter().find_map(|hermesc| {
        let status = std::process::Command::new(hermesc)
            .arg("-emit-binary")
            .arg("-out")
            .arg(&output)
            .arg(&input)
            .status()
            .unwrap();
        assert!(status.success(), "{} failed", hermesc.display());
        let bytecode = std::fs::read(&output).unwrap();
        Runtime::bytecode_sanity_check(&bytecode).then_some(bytecode)
    });
    let _ = std::fs::remove_file(&input);
    let _ = std::fs::remove_file(&output);
    bytecode.expect("no hermesc emits the bytecode version of this engine")
}

/// Counts its evaluations in a global, so a rerun is told from a cached result.
const COUNTER_SCRIPT: &str = "globalThis.runs = (globalThis.runs || 0) + 1; runs * 10";

#[test]
fn prepare_javascript_bytes_accepts_source() {
    let rt = Runtime::new().unwrap();
    let prepared = rt
        .prepare_javascript_bytes(COUNTER_SCRIPT.as_bytes(), "counter.js")
        .unwrap();
    for run in 1..=3 {
        let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
        assert_eq!(val.as_number(), Some(f64::from(run) * 10.0));
    }
}

#[test]
fn prepare_javascript_bytes_rejects_invalid_source() {
    let rt = Runtime::new().unwrap();
    for code in [&b"var = ;"[..], b"\xff\xfe\x00(", b"1 +"] {
        assert!(rt.prepare_javascript_bytes(code, "bad.js").is_err());
    }
    // The runtime is still usable.
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
}

#[cfg(not(target_os = "wasi"))]
#[test]
fn prepare_javascript_bytes_accepts_bytecode() {
    let bytecode = compile_to_bytecode(COUNTER_SCRIPT);
    assert!(Runtime::is_hermes_bytecode(&bytecode));

    let rt = Runtime::new().unwrap();
    let prepared = rt
        .prepare_javascript_bytes(&bytecode, "counter.hbc")
        .unwrap();
    // The prepared script owns a copy of the bytecode.
    drop(bytecode);
    for run in 1..=3 {
        let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
        assert_eq!(val.as_number(), Some(f64::from(run) * 10.0));
    }

    // The same prepared script runs on another runtime, with its own globals,
    // also once the runtime that prepared it is gone.
    let other = Runtime::new().unwrap();
    let val = other.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(val.as_number(), Some(10.0));
    drop(rt);
    let val = other.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(val.as_number(), Some(20.0));
}

#[cfg(not(target_os = "wasi"))]
#[test]
fn prepare_javascript_bytes_accepts_unaligned_bytecode() {
    let bytecode = compile_to_bytecode("6 * 7");
    // Hermes reads bytecode in place and needs it 4-byte aligned; where the
    // caller's bytes start must not matter.
    let rt = Runtime::new().unwrap();
    for offset in 1..4 {
        let mut padded = vec![0u8; offset];
        padded.extend_from_slice(&bytecode);
        let code = &padded[offset..];
        let prepared = rt.prepare_javascript_bytes(code, "unaligned.hbc").unwrap();
        let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
        assert_eq!(val.as_number(), Some(42.0));
    }
}

#[cfg(not(target_os = "wasi"))]
#[test]
fn prepare_javascript_bytes_rejects_invalid_bytecode() {
    let bytecode = compile_to_bytecode("6 * 7");
    let rt = Runtime::new().unwrap();

    // Shorter than the length recorded in the header.
    let truncated = &bytecode[..bytecode.len() - 1];
    assert!(Runtime::is_hermes_bytecode(truncated));
    assert!(rt.prepare_javascript_bytes(truncated, "bad.hbc").is_err());

    // Another bytecode version: the `u32` after the 8-byte magic number.
    let mut versioned = bytecode.clone();
    versioned[8..12].copy_from_slice(&(Runtime::bytecode_version() + 1).to_le_bytes());
    assert!(Runtime::is_hermes_bytecode(&versioned));
    assert!(rt.prepare_javascript_bytes(&versioned, "bad.hbc").is_err());

    // The magic number followed by nothing meaningful.
    let mut magic_only = bytecode[..8].to_vec();
    magic_only.resize(bytecode.len(), 0);
    assert!(Runtime::is_hermes_bytecode(&magic_only));
    assert!(rt.prepare_javascript_bytes(&magic_only, "bad.hbc").is_err());

    // The runtime is still usable, also for the intact bytecode.
    let prepared = rt.prepare_javascript_bytes(&bytecode, "good.hbc").unwrap();
    let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(val.as_number(), Some(42.0));
}

// -- root API arguments -------------------------------------------------------

/// A buffer with the 4-byte alignment Hermes requires of bytecode.
#[repr(align(4))]
struct AlignedBytecode([u8; 256]);

/// A buffer whose file header passes the sanity check, which only reads the
/// header: the magic number, this engine's bytecode version, one function
/// and a file length that fits the buffer. A Debug engine also verifies the
/// trailing hash, which this buffer does not carry.
fn bytecode_with_valid_header() -> AlignedBytecode {
    let mut buf = AlignedBytecode([0; 256]);
    let len = buf.0.len() as u32;
    buf.0[0..8].copy_from_slice(&0x1F19_03C1_03BC_1FC6_u64.to_ne_bytes());
    buf.0[8..12].copy_from_slice(&Runtime::bytecode_version().to_ne_bytes());
    // The 20-byte source hash sits between the version and the file length.
    buf.0[32..36].copy_from_slice(&len.to_ne_bytes());
    buf.0[40..44].copy_from_slice(&1_u32.to_ne_bytes());
    buf
}

#[test]
fn bytecode_sanity_check_detailed_accepts_a_valid_header() {
    let buf = bytecode_with_valid_header();
    assert!(Runtime::bytecode_sanity_check(&buf.0));
    assert_eq!(Runtime::bytecode_sanity_check_detailed(&buf.0), Ok(()));
}

#[test]
fn bytecode_sanity_check_detailed_explains_failures() {
    let garbage = AlignedBytecode([0xAB; 256]);

    let mut wrong_version = bytecode_with_valid_header();
    let version = Runtime::bytecode_version().wrapping_add(1);
    wrong_version.0[8..12].copy_from_slice(&version.to_ne_bytes());

    // The header claims more bytes than the buffer holds.
    let mut truncated = bytecode_with_valid_header();
    truncated.0[32..36].copy_from_slice(&1024_u32.to_ne_bytes());

    let valid = bytecode_with_valid_header();
    let cases: [&[u8]; 6] = [
        b"",
        b"x",
        &valid.0[..64],
        &garbage.0,
        &wrong_version.0,
        &truncated.0,
    ];
    let mut messages = Vec::new();
    for data in cases {
        assert!(!Runtime::bytecode_sanity_check(data));
        let msg = Runtime::bytecode_sanity_check_detailed(data).unwrap_err();
        assert!(!msg.trim().is_empty());
        messages.push(msg);
    }
    // Different causes are told apart: too short (the message names the
    // size), bad magic, bad version and a file length past the end of the
    // buffer.
    let mut distinct = messages.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), messages.len(), "{messages:?}");
    assert!(messages[4].contains(&version.to_string()), "{messages:?}");
}
