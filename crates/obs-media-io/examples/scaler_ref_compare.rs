//! P2-03.2/P2-03.4: the manual Rust side of the scaler Done-when — replays
//! the 8 C reference conversions of `test/scaler-ref/conversions.golden`
//! through the feature-gated swscale wrapper
//! ([`scaler_ffmpeg`](../../src/scaler_ffmpeg.rs)) and compares the output
//! hashes.
//!
//! The replay itself (buffer layout, LCG fill, FNV-1a-64 hashing) lives in
//! the shared module [`scaler_replay`] (`tests/common/scaler_replay.rs`) —
//! the same code the gated test
//! ([`scaler_golden`](../../tests/scaler_golden.rs)) runs, so the two
//! replays cannot diverge. The **automated** check is that test (P2-03.4):
//! it gates on an exact FFmpeg-version match against the golden's
//! provenance header and loud-skips otherwise (CI links a different
//! FFmpeg). This example remains the **manual** workflow — the golden-regen
//! check: the C harness and this example print the same line format, so
//! the two streams are diff-able before a golden regen is committed:
//!
//! ```text
//! test/scaler-ref/build.sh
//! test/scaler-ref/scaler_ref > /tmp/c-lines.txt
//! cargo run -q -p obs-media-io --features swscale --example scaler_ref_compare \
//!     > /tmp/rust-lines.txt
//! diff <(grep '^case ' /tmp/c-lines.txt) <(grep '^case ' /tmp/rust-lines.txt)
//! ```
//!
//! The example also compares each computed FNV-1a 64 against the golden's
//! and exits non-zero on any mismatch. It is NOT a `#[test]` — the golden
//! hashes are FFmpeg-version-specific (the version gate lives in the test);
//! the version-independent wrapper tests live in `tests/scaler_ffmpeg.rs`.
//!
//! Requires the `swscale` feature (libswscale-dev/libavutil-dev installed).

// The whole comparison needs the `swscale` feature (the wrapper module is
// feature-gated); the non-feature build below only prints the hint.
#[cfg(feature = "swscale")]
#[path = "../tests/common/scaler_replay.rs"]
mod scaler_replay;

#[cfg(feature = "swscale")]
fn main() {
    let golden_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test/scaler-ref/conversions.golden"
    );
    let golden = std::fs::read_to_string(golden_path).unwrap_or_else(|e| {
        panic!(
            "reading {golden_path}: {e} — the golden is committed to the repo \
             (regenerate: test/scaler-ref/build.sh)"
        )
    });

    let mut mismatches = 0usize;
    let mut ran = 0usize;
    for line in golden.lines() {
        let Some(rest) = line.strip_prefix("case ") else {
            continue;
        };
        ran += 1;
        match scaler_replay::replay_case(rest) {
            Ok(computed) => {
                // The golden's own line is the expected value — full-line
                // equality covers the parameter round-trip + the hash.
                println!("{computed}");
                if computed != format!("case {rest}") {
                    eprintln!(
                        "case {rest}: line mismatch —\n  C:    case {rest}\n  Rust: {computed}"
                    );
                    mismatches += 1;
                }
            }
            Err(problem) => {
                eprintln!("{problem}");
                mismatches += 1;
            }
        }
    }

    if mismatches > 0 {
        eprintln!("# FAIL: {mismatches}/{ran} conversions differ from the C reference");
        std::process::exit(1);
    }
    println!("# {ran}/{ran} conversions match the C reference (golden hashes)");
}

#[cfg(not(feature = "swscale"))]
fn main() {
    eprintln!(
        "scaler_ref_compare needs the `swscale` feature: \
         cargo run -p obs-media-io --features swscale --example scaler_ref_compare \
         (requires libswscale-dev/libavutil-dev — see test/scaler-ref/build.sh)"
    );
    std::process::exit(2);
}
