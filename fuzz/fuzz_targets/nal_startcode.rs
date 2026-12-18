#![no_main]
//! P2-17.3: differential fuzz of the S-012 Annex-B start-code search —
//! the Rust [`obs_video_bitstream::nal::find_startcode`] (the R01/R02
//! linear scan) vs the pinned C `obs_nal_find_startcode`
//! (`libobs/obs-nal.c`, the FFmpeg word-at-a-time scan, compiled into the
//! harness by `build.rs`).
//!
//! Every fuzz input drives four searches over the same buffer — the full
//! range plus the three sub-ranges whose START/END derive from the first
//! two raw bytes (the conformance scripts exercise START/END too) — and
//! the offsets must agree exactly. S-012 §9 states the two algorithms are
//! identical (verified against the reference with 10^6 random buffers);
//! this target keeps that equivalence true for the port.
//!
//! Input bias: the searched buffer remaps each input byte through
//! `b % 6` → `00`/`01`/`03`/passthrough (1/6), so ~2/3 of the bytes come
//! from the alphabet a naive scanner must get right — dense `00 00 01`
//! occurrences exercise the R02 one-zero fold, the Q-1 boundary (a start
//! code in the last three bytes is not found) and the EPB behaviour
//! (P2-17.2: `00 00 03 xx` is never skipped; the C has no EPB logic
//! either, which is exactly what makes the comparison a pin). The raw
//! bytes still drive the START/END derivation.
//!
//! Runs: `cargo fuzz run nal_startcode` (needs `cargo-fuzz`; the fuzz
//! crate is standalone — excluded from the workspace).

use libfuzzer_sys::fuzz_target;

unsafe extern "C" {
    fn obs_nal_find_startcode(p: *const u8, end: *const u8) -> *const u8;
}

fuzz_target!(|input: &[u8]| {
    // Bias towards the start-code/EPB alphabet (see the module docs).
    let data: Vec<u8> = input
        .iter()
        .map(|&b| match b % 6 {
            0 | 1 => 0x00,
            2 | 3 => 0x01,
            4 => 0x03,
            _ => b,
        })
        .collect();
    let n = data.len();

    // START/END derived from the raw bytes (in-range by construction).
    let s = input.first().map_or(0, |&b| b as usize % (n + 1));
    let e = input.get(1).map_or(n, |&b| b as usize % (n + 1));

    // The C reference must not see a *dangling* pointer for the empty
    // input: its `end - 3` / `end - 6` pointer arithmetic underflows to a
    // huge value when the pointer is numerically below 3 (a `Vec<u8>`'s
    // dangling pointer is 0x1), and the first scan loop then reads
    // `p[0..2]` (the loop guards `p < end` pass on the wrapped value).
    // The conformance runner's guard-page mmap always hands out real
    // addresses, so this never bites there; the harness gives the empty
    // case a static byte instead. (Not a port defect: the Rust function
    // handles the empty slice fine — the Rust call below still runs on
    // the empty `data`.)
    static EMPTY: [u8; 1] = [0; 1];
    let ptr: *const u8 = if data.is_empty() {
        EMPTY.as_ptr()
    } else {
        data.as_ptr()
    };
    for &(start, end) in &[(0usize, n), (s, n), (0, e), (s, e)] {
        let (start, end) = (start.min(end), end);
        // SAFETY: `start`/`end` are in `[0, n]`, so `ptr.add(start)` and
        // `ptr.add(end)` are in- or one-past-the-end of the live `data`
        // allocation (which outlives the call; the static for the empty
        // case, where start = end = 0). The C reads only within
        // `[p, end)` and returns a pointer within `[p, end]` (S-012 R04 —
        // `find` is defect-free; the S-012 defects D-1..D-6 are all in
        // the avc/hevc/av1 paths), so `c` stays inside the same
        // allocation; the offset is computed by address arithmetic (no
        // `sub_ptr` UB even if a future reference regression moved the
        // pointer).
        let c = unsafe { obs_nal_find_startcode(ptr.add(start), ptr.add(end)) };
        let c_off = (c as usize).wrapping_sub(ptr as usize);
        let r = obs_video_bitstream::nal::find_startcode(&data, start, end);
        assert_eq!(
            r,
            c_off,
            "find_startcode mismatch: data={} start={start} end={end}",
            data.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
    }
});
