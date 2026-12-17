//! The S-012 nal conformance replay (P2-17.1/.2): the two `find`-command
//! scripts of `test/conformance/scripts/nal/` replayed through the real
//! [`obs_video_bitstream::nal::find_startcode`] and compared
//! **byte-for-byte** against the committed C-generated vectors
//! (`test/conformance/vectors/nal/01-startcode-basic.expected`,
//! `02-startcode-quirks.expected`).
//!
//! The script interpreter is the shared harness of `tests/common/mod.rs`
//! (a port of the C runner's loop, `gen/nal_runner.c` + `gen/script.h`);
//! this file's handler accepts only the P2-17 commands (`find`/`avc_find`,
//! which the harness handles itself) — the `avc_*` scripts are replayed by
//! `avc_vectors.rs` (P2-18) and the hevc/av1 commands belong to
//! P2-19/P2-20 (they abort the replay here with a clear message).
//!
//! Scope:
//!
//! - P2-17.1 (the scanner, R01–R05): `01-startcode-basic` — the 3-/
//!   4-byte forms, the one-zero fold (R02), first-code-wins, START/END
//!   offsets and the `avc_find` alias (the C `obs_avc_find_startcode` is
//!   a thin wrapper over `obs_nal_find_startcode`, obs-avc.c:50).
//! - P2-17.1 pitfall Q-1 (R03): `02-startcode-quirks` — a start code in
//!   the last three bytes is not found, END limits the search, the result
//!   is alignment-independent (`trail`), long buffers.
//! - P2-17.2 (naive EPB behaviour): the C scanner has no emulation-
//!   prevention logic, so `00 00 03 xx` is never skipped; the find
//!   scripts carry no EPB bytes, so the EPB pinning lives in the unit
//!   tests (`src/nal.rs::epb_bytes_are_not_skipped`, expectations
//!   cross-checked against the compiled C reference) and in the
//!   `nal_startcode` differential fuzz target (P2-17.3), which drives
//!   EPB-heavy inputs against the real C.
//!
//! The harness-level differences from the C runner (fork/guard pages,
//! `trail` alignment, integer-syntax strictness) are documented in
//! `tests/common/mod.rs`.

mod common;

use common::{expected, replay_with};

/// The nal scripts use only the harness commands; anything else belongs
/// to another area's replay file.
fn no_area_commands(_r: &mut common::Runner, a: &[String]) {
    panic!(
        "unsupported command {:?} (the nal scripts 01/02 use only find/\
         avc_find; the avc scripts are replayed by avc_vectors.rs, the \
         hevc/av1 scripts belong to P2-19/P2-20)",
        a[0]
    );
}

#[test]
fn vector_01_startcode_basic() {
    // P2-17.1: R01–R05 + the avc_find alias (the done-when vectors).
    assert_eq!(
        replay_with("01-startcode-basic", &mut no_area_commands),
        expected("01-startcode-basic")
    );
}

#[test]
fn vector_02_startcode_quirks() {
    // P2-17.1 pitfall Q-1 (R03): the start code in the last three bytes,
    // END limits, alignment independence, long buffers.
    assert_eq!(
        replay_with("02-startcode-quirks", &mut no_area_commands),
        expected("02-startcode-quirks")
    );
}
