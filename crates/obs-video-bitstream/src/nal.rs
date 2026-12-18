//! S-012 §5.1 — Annex-B start-code search, ported from
//! `libobs/obs-nal.c` (66 lines) + `libobs/obs-nal.h` (37 lines).
//!
//! The C scanner is FFmpeg's word-at-a-time Annex-B scan
//! (`ff_avc_find_startcode_internal`) wrapped by [`find_startcode`], which
//! normalises a 4-byte start code to the 3-byte position (S-012 R02). The
//! port implements the rules directly as the linear scan of R01/R02 — the
//! spec's implementation note (§9) states the two are identical (verified
//! against the reference with 10^6 random buffers), and the conformance
//! vectors (`test/conformance/vectors/nal/01`, `02` — replayed by
//! `tests/nal_vectors.rs`) plus the `nal_startcode` differential fuzz
//! target pin the equivalence.
//!
//! The scanner is deliberately **naive** (P2-17.2): it knows nothing about
//! emulation-prevention bytes (`00 00 03 xx`) — those are stripped only in
//! the SPS path (S-012 R34, P2-18). `00 00 03 00 00 01 …` therefore yields
//! the `00 00 01` at its real offset here; an EPB-aware scanner would not
//! see it. Unit tests pin this (the C reference agrees by construction —
//! it has no EPB logic either).
//!
//! Quirk Q-1 (S-012): a start code occupying the **last three bytes** of
//! the search range is *not* found (the scan needs one byte after the
//! `00 00 01`); those bytes stay in the previous NAL. Vectors `02` (and,
//! through the AVC/HEVC paths, `04`/`05`) pin it.

/// The `OBS_NAL_PRIORITY` constants (`libobs/obs-nal.h`).
///
/// The C enum has no declared underlying type and the values feed the
/// `int` `priority` field of `struct encoder_packet`, so the discriminants
/// are `i32`. Values outside the enum (e.g. the AVC Q-2 priority 4..7 from
/// a NAL header with bit 7 set, P2-18) are plain ints at the call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i32)]
pub enum NalPriority {
    /// `OBS_NAL_PRIORITY_DISPOSABLE` — 0.
    Disposable = 0,
    /// `OBS_NAL_PRIORITY_LOW` — 1.
    Low = 1,
    /// `OBS_NAL_PRIORITY_HIGH` — 2.
    High = 2,
    /// `OBS_NAL_PRIORITY_HIGHEST` — 3.
    Highest = 3,
}

impl NalPriority {
    /// The value the C enum constant takes (`struct encoder_packet`'s
    /// `priority` is an `int`).
    #[must_use]
    pub const fn value(self) -> i32 {
        self as i32
    }
}

/// `obs_nal_find_startcode` (S-012 R01–R05; `obs_avc_find_startcode` is an
/// identical thin wrapper — `obs-avc.c` just calls this one).
///
/// Searches `data[start..end]` for the first Annex-B start code `00 00 01`
/// and returns the offset (relative to `data`) of the first byte of the
/// start code:
///
/// - **R01** the smallest `k` in `[start, end - 4]` (i.e. `k + 4 <= end`,
///   so at least one byte follows the `00 00 01`) with `00 00 01` at
///   `k..k + 2`; none → the result is `end`.
/// - **R02** if such a `k` exists, `k > start` and `data[k - 1] == 0`, the
///   result is `k - 1` (the 4-byte form folds in exactly one leading zero —
///   further zeros are not folded: `00 00 00 00 01` at `k` yields `k - 1`).
/// - **R03** (quirk Q-1) a start code ending exactly at `end` is not found.
///   The result never depends on the alignment of `start`.
/// - **R04** the result is always within `[start, end]`.
/// - **R05** an empty range returns `end` (= `start`).
///
/// `start`/`end` are clamped to `[0, data.len()]` and `start` to `end`
/// (defensive: the conformance runner and every C caller pass
/// `0 <= start <= end <= len`; an `end` past the buffer is UB territory in
/// C — its word scan would then read up to `end - 2` — so the port
/// clamps instead. The one script case that passes `END = len + 1`
/// (`find aabbccddeeff000001aa 0 11`, vector `02`) reads no extra byte in
/// C and is pinned by the replay.)
///
/// Divergence (safe-side): for `end == len + 1` a `00 00 01` occupying
/// `len - 3..len` is found by C — its last read is `end - 2 == len - 1`,
/// fully in bounds — but reported not-found here (the clamp treats `end`
/// as `len`, and `k + 4 <= len` fails for `k = len - 3`); for
/// `end >= len + 2` C reads out of bounds (UB) while this port clamps.
/// Callers must keep `end <= len` for C-exact behaviour.
///
/// The naive behaviour (P2-17.2): `00 00 03 xx` emulation-prevention
/// sequences are **not** skipped — see the module docs.
#[must_use]
pub fn find_startcode(data: &[u8], start: usize, end: usize) -> usize {
    let end = end.min(data.len());
    let start = start.min(end);

    // R01: the first `00 00 01` at k with k + 4 <= end.
    let mut k = start;
    while k + 4 <= end {
        if data[k] == 0 && data[k + 1] == 0 && data[k + 2] == 1 {
            // R02: fold in one leading zero (the 4-byte start-code form).
            if k > start && data[k - 1] == 0 {
                return k - 1;
            }
            return k;
        }
        k += 1;
    }

    // R01 (not found) / R05 (empty range): `end`.
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(data: &[u8]) -> usize {
        find_startcode(data, 0, data.len())
    }

    #[test]
    fn priority_enum_values() {
        // libobs/obs-nal.h: DISPOSABLE=0, LOW=1, HIGH=2, HIGHEST=3.
        assert_eq!(NalPriority::Disposable.value(), 0);
        assert_eq!(NalPriority::Low.value(), 1);
        assert_eq!(NalPriority::High.value(), 2);
        assert_eq!(NalPriority::Highest.value(), 3);
        assert_eq!(NalPriority::Highest as i32, 3);
    }

    #[test]
    fn r05_empty_range_returns_end() {
        assert_eq!(find(&[]), 0);
        assert_eq!(find_startcode(&[0xaa], 0, 0), 0);
        assert_eq!(find_startcode(&[0xaa, 0xbb], 1, 1), 1);
        // start > end is a caller error; the port clamps (R05 shape).
        assert_eq!(find_startcode(&[0, 0, 1, 0xaa], 3, 1), 1);
    }

    #[test]
    fn r01_no_start_code_returns_end() {
        assert_eq!(find(&[0xaa, 0xbb, 0xcc, 0xdd]), 4);
        assert_eq!(find(&[0]), 1);
        assert_eq!(find(&[0, 0]), 2);
        assert_eq!(find(&[0, 0, 0]), 3);
    }

    #[test]
    fn r01_three_byte_start_code() {
        // vectors/nal/01: `0000010a` → 0, `aa000001bb` → 1,
        // `aabb000001cc` → 2, `aabbccddeeff000001aa` → 6.
        assert_eq!(find(&[0x00, 0x00, 0x01, 0x0a]), 0);
        assert_eq!(find(&[0xaa, 0x00, 0x00, 0x01, 0xbb]), 1);
        assert_eq!(find(&[0xaa, 0xbb, 0x00, 0x00, 0x01, 0xcc]), 2);
        assert_eq!(
            find(&[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x00, 0x01, 0xaa]),
            6
        );
    }

    #[test]
    fn r02_four_byte_start_code_folds_one_zero() {
        // vectors/nal/01: `00000001aabb` → 0, `aa00000001bb` → 1,
        // `aabbccddeeff00000001aa` → 6.
        assert_eq!(find(&[0x00, 0x00, 0x00, 0x01, 0xaa, 0xbb]), 0);
        assert_eq!(find(&[0xaa, 0x00, 0x00, 0x00, 0x01, 0xbb]), 1);
        assert_eq!(
            find(&[
                0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x00, 0x00, 0x01, 0xaa
            ]),
            6
        );
        // At most ONE extra zero: `0000000001aa` → k=2, data[1]=0 → 1
        // (the zero at data[0] stays out — vectors/nal/01).
        assert_eq!(find(&[0x00, 0x00, 0x00, 0x00, 0x01, 0xaa]), 1);
        assert_eq!(find(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0xaa, 0xbb]), 2);
    }

    #[test]
    fn r01_first_start_code_wins() {
        // vectors/nal/01.
        assert_eq!(find(&[0x00, 0x00, 0x01, 0x0a, 0x00, 0x00, 0x01, 0x0b]), 0);
        assert_eq!(
            find(&[0xaa, 0x00, 0x00, 0x01, 0x0a, 0x00, 0x00, 0x01, 0x0b]),
            1
        );
    }

    #[test]
    fn q1_start_code_in_the_last_three_bytes_is_not_found() {
        // Vectors/nal/02 (the P2-17.1 pitfall): the scan needs one byte
        // after the `00 00 01` (R01: k + 4 <= end).
        assert_eq!(find(&[0x00, 0x00, 0x01]), 3);
        assert_eq!(find(&[0xaa, 0xbb, 0x00, 0x00, 0x01]), 5);
        assert_eq!(
            find(&[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x00, 0x01]),
            9
        );
        // The trailing 4-byte form at the very end likewise.
        assert_eq!(
            find(&[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x00, 0x00, 0x01]),
            10
        );
        // One byte after IS enough (the `0a`), even a 4-byte form.
        assert_eq!(
            find(&[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x00, 0x01, 0x0a]),
            6
        );
        assert_eq!(
            find(&[
                0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x00, 0x00, 0x01, 0xaa
            ]),
            6
        );
    }

    #[test]
    fn start_end_offsets() {
        // vectors/nal/01 "start-offset" + "end-offset".
        let d = [0x00, 0x00, 0x01, 0x0a, 0x0b, 0x0c];
        assert_eq!(find_startcode(&d, 1, d.len()), d.len());
        assert_eq!(find_startcode(&d, 3, d.len()), d.len());
        let d = [0x00, 0x00, 0x01, 0x0a, 0x00, 0x00, 0x01, 0xbb];
        assert_eq!(find_startcode(&d, 1, d.len()), 4);
        let d = [0x00, 0x00, 0x01, 0x0a, 0x00, 0x00, 0x00, 0x01, 0xbb];
        assert_eq!(find_startcode(&d, 4, d.len()), 4);
        let d = [0xaa, 0xbb, 0x00, 0x00, 0x00, 0x01, 0xcc];
        assert_eq!(find_startcode(&d, 2, d.len()), 2);
        assert_eq!(find_startcode(&d, 3, d.len()), 3);
        // vectors/nal/02 "end-limits-the-search": an END past the buffer
        // behaves like END = len (the C never reads past len - 1).
        let d = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x00, 0x01, 0xaa];
        assert_eq!(find_startcode(&d, 0, 9), 9);
        assert_eq!(find_startcode(&d, 0, 10), 6);
        assert_eq!(find_startcode(&d, 0, 11), 6);
    }

    #[test]
    fn r03_result_independent_of_start_offset() {
        // vectors/nal/02 "alignment-independence": the C word-at-a-time
        // scan aligns on the pointer address; the port (and the result)
        // must not care. 20 filler bytes then `00 00 00 00 00 01 0a`: the
        // `00 00 01` sits at k=23, data[22]=0 folds one zero → 22 for
        // every start offset (the fold only stops at `start`).
        let mut d = vec![0xa5; 20];
        d.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x0a]);
        for off in 0..=4 {
            assert_eq!(find_startcode(&d, off, d.len()), 22, "off={off}");
        }
        // ... the fold byte is always inside the range (k > start implies
        // k - 1 >= start); the no-fold boundary is k == start: with
        // `a5*22 00 00 00 01 0a`, start=22 folds to 22, start=23 does not.
        let mut d2 = vec![0xa5; 22];
        d2.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x0a]);
        assert_eq!(find_startcode(&d2, 22, d2.len()), 22);
        assert_eq!(find_startcode(&d2, 23, d2.len()), 23);
    }

    #[test]
    fn epb_bytes_are_not_skipped() {
        // P2-17.2 (S-012 Q-1/R34): the scanner is naive — `00 00 03 xx`
        // emulation-prevention sequences are not skipped (EPB stripping
        // lives in the SPS path, P2-18). `aa 00 00 03 00 00 01 bb`: the
        // first `00 00 01` sits at k=4 (k + 4 = 8 <= 8), data[3] = 0x03 is
        // not zero → result 4. An EPB-aware scanner would find nothing.
        assert_eq!(find(&[0xaa, 0x00, 0x00, 0x03, 0x00, 0x00, 0x01, 0xbb]), 4);
        // A bare `00 00 03` run never matches on its own.
        assert_eq!(find(&[0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0xaa]), 7);
        // EPB right before a real start code: the 03 blocks the R02 fold
        // (data[k - 1] = 0x03, not 0x00).
        assert_eq!(find(&[0x11, 0x00, 0x00, 0x03, 0x00, 0x00, 0x01, 0x22]), 4);
    }

    #[test]
    fn bounds_are_guarded() {
        // Short buffers / start codes at the very end / empty input must
        // not panic (the C word scan reads within the buffer; the port
        // indexes a slice and every access is bound-checked by construction).
        for n in 0..12usize {
            for byte in [0x00u8, 0x01, 0x03] {
                let d = vec![byte; n];
                let r = find(&d);
                assert!(r <= n);
                for s in 0..=n {
                    for e in s..=n {
                        let r = find_startcode(&d, s, e);
                        assert!(s <= r && r <= e, "n={n} s={s} e={e} r={r}");
                    }
                }
            }
        }
        // A 3-byte code at the very end of a 4-byte buffer: Q-1 — the
        // scan needs one byte after the `00 00 01` (k + 4 <= end).
        let d = [0xaa, 0x00, 0x00, 0x01];
        assert_eq!(find_startcode(&d, 0, 3), 3);
        assert_eq!(find_startcode(&d, 0, 4), 4);
        // One more byte and the same code is found at 1.
        let d = [0xaa, 0x00, 0x00, 0x01, 0xbb];
        assert_eq!(find_startcode(&d, 0, 5), 1);
    }
}
