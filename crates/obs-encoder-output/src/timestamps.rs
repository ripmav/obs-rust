//! P2-22.2 — the packet timestamps (S-041 §5.1 R08, §6), ported from
//! `libobs/obs-internal.h` (`packet_dts_usec`) and `libobs/obs-encoder.c`
//! (`send_off_encoder_packet`, obs-encoder.c:1404–1414).
//!
//! All arithmetic is the C's integer arithmetic — no floating point
//! anywhere (hard-won lesson: the vectors pin exact microsecond values, and
//! `dts * 1_000_000 / timebase_den` truncates toward zero like the C).

/// C: `MICROSECOND_DEN` (obs-internal.h:51) — `1000000`.
pub const MICROSECOND_DEN: i64 = 1_000_000;

/// C: `packet_dts_usec(packet)` (obs-internal.h:55):
/// `packet->dts * MICROSECOND_DEN / packet->timebase_den`.
///
/// - The timebase **numerator is not used** (S-041 §6, Q-1 — pinned by the
///   `enc_packet_path` vector: `tb=5/30` packets compute with `/30` only).
/// - Integer division truncates toward zero (C semantics; Rust `i64 / i64`
///   matches — e.g. `-2_000_000 / 30 == -66666`, the `enc_hold_bframes`
///   vector's `offset_usec=-66666`).
/// - The multiply wraps on overflow like the C's `int64_t` multiply (the C
///   is UB there; realistic timestamps never come close).
/// - `timebase_den == 0` panics (the C SIGFPEs — the conformance runner
///   records it as `result crash`; same family as S-013 D-3: the port turns
///   the host trap into a panic, the observable result — no packet — is
///   unchanged).
#[must_use]
pub fn packet_dts_usec(dts: i64, timebase_den: i32) -> i64 {
    dts.wrapping_mul(MICROSECOND_DEN) / i64::from(timebase_den)
}

/// C (obs-encoder.c:1410):
/// `pkt->dts_usec = encoder->start_ts / 1000 + packet_dts_usec(pkt) - encoder->offset_usec;`
///
/// The C mixes `uint64_t start_ts` with `int64_t` terms: the addition and
/// the subtraction happen in `uint64_t` and the result is stored into the
/// `int64_t dts_usec` field (a two's-complement bit reinterpretation). The
/// port reproduces the bit-exact result with wrapping `u64` arithmetic —
/// identical for every input, including the negative-`dts` hold-back cases.
///
/// `start_ts` is in nanoseconds (the encoder's first-frame timestamp); the
/// `/ 1000` converts it to microseconds (integer division).
#[must_use]
pub fn dts_usec(start_ts: u64, dts_us: i64, offset_usec: i64) -> i64 {
    // The `as u64` casts are bit reinterpretations (the C's implicit
    // int64→uint64 conversions); wrapping arithmetic reproduces the C's
    // unsigned overflow behaviour.
    (start_ts / 1000)
        .wrapping_add(dts_us as u64)
        .wrapping_sub(offset_usec as u64) as i64
}

/// C (obs-encoder.c:1411–1414):
/// `pkt->sys_dts_usec = pkt->dts_usec;` … then under `pause.mutex`:
/// `pkt->sys_dts_usec += encoder->pause.ts_offset / 1000;`
///
/// Same mixed-sign shape as [`dts_usec`]: the `u64` `ts_offset / 1000` is
/// added in `uint64_t` arithmetic and stored back into the `int64_t` field;
/// the port's wrapping `i64` add is bit-identical for every input.
#[must_use]
pub fn sys_dts_usec(dts_usec: i64, ts_offset: u64) -> i64 {
    dts_usec.wrapping_add((ts_offset / 1000) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R08 / §6 Q-1: `dts_us` ignores the numerator (the enc_packet_path
    /// vector's `tb=5/30` and `tb=7/30` packets: `2 → 66666`, `3 → 100000`).
    #[test]
    fn dts_us_uses_only_the_denominator() {
        assert_eq!(packet_dts_usec(2, 30), 66666);
        assert_eq!(packet_dts_usec(3, 30), 100000);
        assert_eq!(packet_dts_usec(0, 30), 0);
        assert_eq!(packet_dts_usec(1, 48000), 20); // audio 1024-frame steps: 21333 for 1024
        assert_eq!(packet_dts_usec(1024, 48000), 21333);
    }

    /// C truncation toward zero on negative dts (the enc_hold_bframes
    /// vector: `dts=-2` → `offset_usec=-66666`, not `-66667`).
    #[test]
    fn dts_us_truncates_toward_zero() {
        assert_eq!(packet_dts_usec(-2, 30), -66666);
        assert_eq!(packet_dts_usec(-1, 30), -33333);
        assert_eq!(packet_dts_usec(-3, 30), -100000);
    }

    /// The R08 formula with the start-timestamp shift (the enc_packet_path
    /// vector: `enc_start_ts 2000000000` then `dts=4` →
    /// `2000000 + 133333 - 0 = 2133333`).
    #[test]
    fn dts_usec_start_ts_shift() {
        assert_eq!(dts_usec(2_000_000_000, 133_333, 0), 2_133_333);
        assert_eq!(dts_usec(0, 66_666, 0), 66_666);
        // hold-back (the enc_hold_bframes vector): start_ts=1e9, the first
        // received packet has dts=-2 → dts_us=-66666 → offset_usec=-66666,
        // so dts_usec = 1000000 + (-66666) - (-66666) = 1000000.
        assert_eq!(dts_usec(1_000_000_000, -66_666, -66_666), 1_000_000);
        assert_eq!(dts_usec(1_000_000_000, -33_333, -66_666), 1_033_333);
        assert_eq!(dts_usec(1_000_000_000, 0, -66_666), 1_066_666);
    }

    /// start_ts/1000 is integer division (ns → us).
    #[test]
    fn start_ts_ns_to_us_is_integer() {
        assert_eq!(dts_usec(1_033_333_333, 0, 0), 1_033_333);
        assert_eq!(dts_usec(999, 0, 0), 0);
    }

    /// R08: `sys_dts_usec = dts_usec + pause.ts_offset / 1000` (integer).
    #[test]
    fn sys_dts_usec_adds_the_pause_offset() {
        assert_eq!(sys_dts_usec(1_000_000, 0), 1_000_000);
        // ts_offset is in NANOseconds: 5000 ns → +5 us.
        assert_eq!(sys_dts_usec(1_000_000, 5_000), 1_000_005);
        // sub-microsecond offsets do not shift sys_dts_usec (integer /1000).
        assert_eq!(sys_dts_usec(1_000_000, 999), 1_000_000);
        assert_eq!(sys_dts_usec(-66_666, 1_000), -66_665);
    }

    /// The multiply wraps like the C's int64 multiply (documented; the C is
    /// UB on overflow — the port is deterministic).
    #[test]
    fn dts_us_multiply_wraps() {
        let huge = i64::MAX;
        // wrapping_mul, then truncating division by 30.
        let expected = huge.wrapping_mul(MICROSECOND_DEN) / 30;
        assert_eq!(packet_dts_usec(huge, 30), expected);
    }

    #[test]
    #[should_panic]
    fn zero_denominator_panics_like_the_c_sigfpes() {
        let _ = packet_dts_usec(5, 0);
    }
}
