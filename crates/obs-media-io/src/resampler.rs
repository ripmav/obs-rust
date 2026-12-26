//! The audio resampler contract (P2-06.1): the [`Resampler`] trait, the
//! [`ResamplerError`] type and the creation-argument shape of C
//! `audio_resampler_*` — plus the fixed mix tables the pinned C source
//! carries (P2-06.3: the mono-upmix matrix + the speaker-layout mapping).
//!
//! Reference (read-only pin, OBS 33.0.1): `libobs/media-io/audio-resampler.h`
//! — the contract (`audio_resampler_t`, `struct resample_info`,
//! `audio_resampler_create`/`_destroy`/`_resample`) — and the swresample-
//! backed implementation `audio-resampler-ffmpeg.c`. Spec S-032 §5.1
//! R02/R03 and §9 (the resampler is a **trait** returning `(frames,
//! ts_offset)`; the S-032 conformance harness drives it with a
//! zero-order-hold stand-in — `test/conformance/gen/audiomix_stubs.c`,
//! which reports the harness-chosen `am_resampler_ts_offset`; the S-044
//! avio harness has a separate, **non**-ZOH, stand-in —
//! `test/conformance/gen/avio_stubs.c`, which scales the input by 0.5 and
//! reports `avio_resampler_offset`); S-044 R76 (the audio-io creation
//! site).
//!
//! **No swresample FFI here (the swresample-backed implementation lives in
//! [`crate::resampler_swresample`](crate::resampler_swresample), behind the
//! `swresample` Cargo feature — P2-06.2).** libswresample is optional:
//! `obs-media-io` is a CORE crate and the default build must stay portable;
//! the feature-gated build pkg-configs it (build.rs). This module is the
//! pure-Rust contract only (trait + error + documented creation shape + the
//! fixed tables). The numerical resampler landed with P2-06.2 (the
//! `swr_convert` wrapper) — this trait is the seam it landed on.
//!
//! ## Creation (S-032 R02; S-044 R76; C `audio_resampler_create`)
//!
//! A resampler is created with **`(dst, src)`** — destination **first** (the
//! C signature is `audio_resampler_create(const struct resample_info *dst,
//! const struct resample_info *src)`; both C call sites pass them in that
//! order):
//!
//! - `dst: &[`crate::enums::ResampleInfo`]` — the destination sample info
//!   (`samples_per_sec`, `format`, `speakers`),
//! - `src: &[`crate::enums::ResampleInfo`]` — the source sample info (same
//!   shape).
//!
//! The factory has the shape
//! `audio_resampler_create(dst: &ResampleInfo, src: &ResampleInfo) ->
//! Result<Box<dyn Resampler>, ResamplerError>` — a `Resampler` is a trait
//! object (S-032 §9: the resampler algorithm is out of scope for the hook
//! conformance and exposed as a trait; the harness uses a zero-order-hold
//! stand-in).
//!
//! Output geometry (C `audio_resampler_create`, all derived from `dst`):
//! `output_ch = get_audio_channels(dst.speakers)`, `output_planes =
//! is_audio_planar(dst.format) ? output_ch : 1`, `output_freq =
//! dst.samples_per_sec`, `output_format = convert_audio_format(dst.format)`.
//!
//! The two creation sites (both `audio_resampler_create(&dst, &src)`):
//!
//! - **source path** (S-032 R02, `obs-source.c` `reset_resampler`): when a
//!   packet's `(rate, format, speakers)` differs from the source's stored
//!   `sample_info`, the source stores the new info, drops any resampler,
//!   resets `resample_offset = 0`, and — unless the packet already equals
//!   the output format — creates the resampler with `(dst = the
//!   `audio_output_get_info` format, src = the packet's info)`. Creation
//!   failure sets `audio_failed` (ERROR `creation of resampler failed`);
//!   D-2 covers the stale/empty packet that follows a failure.
//! - **audio-io path** (S-044 R76, `audio-io.c` `audio_input_init`):
//!   `(dst = input->conversion, src = the audio_output's info)`; failure →
//!   ERROR `audio_input_init: Failed to create resampler` and `connect`
//!   returns `false` (nothing registered).
//!
//! ### The format mapping (C `convert_audio_format`)
//!
//! The P2-06.2 implementation must copy this mapping **exactly** (the
//! output bytes depend on it):
//!
//! | `AudioFormat`   | `AVSampleFormat`     |
//! | --------------- | -------------------- |
//! | `Unknown`       | `AV_SAMPLE_FMT_S16`  |
//! | `U8Bit`         | `AV_SAMPLE_FMT_U8`   |
//! | `Bit16`         | `AV_SAMPLE_FMT_S16`  |
//! | `Bit32`         | `AV_SAMPLE_FMT_S32`  |
//! | `Float`         | `AV_SAMPLE_FMT_FLT`  |
//! | `U8BitPlanar`   | `AV_SAMPLE_FMT_U8P`  |
//! | `Bit16Planar`   | `AV_SAMPLE_FMT_S16P` |
//! | `Bit32Planar`   | `AV_SAMPLE_FMT_S32P` |
//! | `FloatPlanar`   | `AV_SAMPLE_FMT_FLTP` |
//!
//! (C's switch has no `default` arm; its trailing "shouldn't get here"
//! `return` is also `AV_SAMPLE_FMT_S16`.)
//!
//! ### The speaker-layout mapping (C `convert_speaker_layout`)
//!
//! Old API (libswresample < 4.5.100): `convert_speaker_layout` returns
//! FFmpeg channel-layout masks; the C source pins these exact choices —
//! tabulated in [`SPEAKER_TO_AV_CHANNEL_LAYOUT`] (P2-06.3) with two quirks
//! to copy as-is: `Point21` → `AV_CH_LAYOUT_SURROUND` (FFmpeg's 3.0
//! FL|FR|FC — *not* FL|FR|LFE) and `Point51` → `AV_CH_LAYOUT_5POINT1_BACK`
//! (BL/BR — *not* `AV_CH_LAYOUT_5POINT1_SIDE`). `Unknown` → 0 (no layout).
//! The mask *values* are FFmpeg's (not in the pinned OBS source — the
//! P2-06.2 wrapper resolves the symbols against the real FFmpeg headers).
//!
//! New API (>= 4.5.100): the C does **not** use the table above — it calls
//! `av_channel_layout_default(&layout, nb_ch)` with
//! `nb_ch = get_audio_channels(speakers)` for both ends, then overrides
//! `Point41` to `AV_CHANNEL_LAYOUT_4POINT1` (the 5-channel default order
//! differs from 4.1's). The mono-upmix block below applies on **both**
//! paths.
//!
//! ## `ts_offset` semantics (C `audio_resampler_resample`)
//!
//! Every call that passes the C `!rs` guard writes `*ts_offset =
//! swr_get_delay(context, 1000000000)` — the resampler's internal
//! buffering/filtering delay expressed in **nanoseconds** (the C passes
//! the 1e9 timebase). Note the write happens **before** `swr_convert`
//! runs, so even a call that later fails has already written it (only the
//! `!rs` early return writes neither out-param). The consumers apply it
//! to the packet timestamp:
//!
//! - source path (S-032 R03/R12): the value is stored into
//!   `source->resample_offset` on **every** call (overwritten, not
//!   accumulated) and `in.timestamp -= resample_offset` (wrapping `u64`)
//!   before the buffer write; the packet's stored `audio_data.timestamp`
//!   itself is the *unmodified* packet timestamp.
//! - audio-io path (`audio-io.c` `resample_audio_output`):
//!   `data->timestamp -= offset` immediately after the call.
//!
//! So `ts_offset` is the number of nanoseconds the resampler's output lags
//! its input (filter delay + internal buffering); subtracting it from the
//! input timestamp aligns the output packet with the true position of its
//! first sample. The exact delay a real swresample context reports is
//! implementation-defined (P2-06.2 copies the C arithmetic); the S-032
//! harness's stand-in reports a harness-chosen value
//! (`am_resampler_ts_offset`, `test/conformance/gen/audiomix_stubs.c`;
//! the S-044 avio fake similarly reports `avio_resampler_offset`) and
//! S-032 R12 pins the subtraction.
//!
//! The produced frame count (`*out_frames`) is what `swr_convert`
//! returned — the number of dst-rate frames (the C first sizes the output
//! buffer with `av_rescale_rnd(swr_get_delay(context, input_freq) +
//! in_frames, output_freq, input_freq, AV_ROUND_UP)`; P2-06.2 copies
//! that). On failure C returns `false`: `*ts_offset` has **already been
//! written** (above, before `swr_convert`), so only `*out_frames` is left
//! unwritten — and only the `!rs` early return writes neither out-param.
//! The Rust contract reports neither on `Err(Convert)` — note the
//! divergence: C's `obs-source.c` passes `&source->resample_offset`
//! directly as the out-param, so a failed call still updates it (S-032
//! R03 "on every call"); P2-06.2 must decide whether to mirror that (e.g.
//! an error payload or a `delay()` accessor) rather than silently dropping
//! it. See [`ResamplerError::Convert`].

use crate::enums::{MAX_AUDIO_CHANNELS, MAX_AV_PLANES, ResampleInfo, SpeakerLayout};

/// The resampler's error type. C has no status enum — `audio_resampler_
/// create` signals failure as `NULL` and `audio_resampler_resample` as
/// `false`; this is the typed Rust form of those two failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResamplerError {
    /// Creation failed — C `audio_resampler_create` returned `NULL`:
    /// `swr_alloc_set_opts` failure (ERROR `swr_alloc_set_opts failed`) or
    /// `swr_init` failure (ERROR `avresample_open failed: error code %d` —
    /// the C message keeps the historical "avresample" name for the
    /// swresample path). S-032 R02: the source sets `audio_failed` (ERROR
    /// `creation of resampler failed`) and the next packet runs the D-2
    /// stale/empty-packet path; S-044 R76: audio-io `connect` fails.
    Create,
    /// Conversion failed — C `audio_resampler_resample` returned `false`:
    /// `swr_convert` returned a negative error code (ERROR `swr_convert
    /// failed: %d`). The two C consumers differ: `audio-io.c` propagates
    /// the `false` (the mix skips this input for the tick), while
    /// `obs-source.c` `process_audio` **ignores** the return value — on
    /// failure `output[]` stays zeroed there and the reference then copies
    /// from null planes (undefined behaviour). C leaves only `*out_frames`
    /// unwritten on this path — `*ts_offset` was already written before
    /// `swr_convert`, and C's `obs-source.c` still updates
    /// `source->resample_offset` on the failed call (see the module docs'
    /// divergence note). The Rust port returns `Err(Convert)` and
    /// the caller decides — do NOT reproduce the null-plane copy.
    Convert,
}

/// A successful [`Resampler::resample`] result — S-032 §9: "the resampler
/// is a trait returning `(frames, ts_offset)`"; the C out-params
/// `out_frames` + `ts_offset` plus the `output[]` plane pointers.
#[derive(Debug, Clone, Copy)]
pub struct ResampleOutcome<'a> {
    /// C `output[]` (`uint8_t *output[MAX_AV_PLANES]`): the output planes,
    /// one per dst plane (`output_planes` = `is_audio_planar(dst.format) ?
    /// get_audio_channels(dst.speakers) : 1`, C); entries at or beyond the
    /// dst plane count are empty. The C resampler itself writes only
    /// `0..output_planes` — the NULLs both C consumers observe in the tail
    /// come from *their* `memset(output, 0, ...)` before the call
    /// (obs-source.c `process_audio`; audio-io.c `resample_audio_output`,
    /// which copies all `MAX_AV_PLANES` entries into `data->data[]` but
    /// consumes only `planes` — S-044 R86). The Rust contract is stronger:
    /// every entry is a valid slice, empty beyond the dst plane count.
    /// Borrowed from the resampler: valid only until the next `resample`
    /// call or destruction (C: `output[i]` points into `rs->output_buffer[i]`,
    /// reused across calls).
    pub planes: [&'a [u8]; MAX_AV_PLANES],
    /// C `*out_frames` — the dst-rate frames produced (C: `swr_convert`'s
    /// return value).
    pub frames: u32,
    /// C `*ts_offset` — the resampler's internal delay in nanoseconds (C:
    /// `swr_get_delay(context, 1000000000)`); the consumer subtracts it
    /// from the packet timestamp (S-032 R12 / `audio-io.c` — see the
    /// module docs). This is the `u64` timestamp offset the P2-06.1
    /// subtask text describes; `frames` rides along per S-032 §9.
    pub ts_offset: u64,
}

/// The audio resampler contract (C `struct audio_resampler` /
/// `audio_resampler_t`): converts audio from the creation-time `src`
/// sample info to the `dst` sample info — resampling the rate and
/// up-/down-mixing the speakers as configured at creation.
///
/// Object-safe by design — S-032 §9 exposes the resampler as a trait (the
/// algorithm is out of scope for the hook conformance, which drives it
/// with a zero-order-hold stand-in); the swresample implementation
/// (P2-06.2) is one implementation behind `Box<dyn Resampler>` — it
/// landed behind the `swresample` feature (off by default): available on
/// the dev host (FFmpeg 7.1.5), not yet in CI's default build.
///
/// # Threading
///
/// C calls `audio_resampler_resample` from the consumer's thread, but the
/// two paths differ on locking: the audio-io path holds a lock there
/// (`do_audio_output` runs under `audio->input_mutex`), while the source
/// path does **not** — `process_audio` runs on the capture thread with no
/// lock held (`filter_mutex`/`audio_mutex` are taken later, in
/// `obs_source_output_audio`/`source_output_audio_data`). What the trait
/// inherits is the operative contract, not a lock: one [`Resampler`] is
/// used by one consumer at a time, and the output planes it returns are
/// valid only until the next `resample` call or destruction.
pub trait Resampler {
    /// C `audio_resampler_resample(resampler, output[], out_frames,
    /// ts_offset, input[], in_frames)`.
    ///
    /// Converts `in_frames` frames from the `input` planes (the `src`
    /// geometry: one slice per plane —
    /// `get_audio_planes(src.format, src.speakers)` of them — C's
    /// `const uint8_t *const input[]`) into the `dst` geometry, and
    /// returns the output planes, the produced frame count and the
    /// timestamp offset in nanoseconds (see the module docs for the
    /// `ts_offset` semantics and the C consumers).
    ///
    /// Returns `Ok` on a completed conversion (C `true`);
    /// `Err(ResamplerError::Convert)` when `swr_convert` fails (C
    /// `false` — by then C has already written `*ts_offset`; only
    /// `*out_frames` is left unwritten. Neither is reported here — see the
    /// module docs' divergence note for the failure path).
    fn resample(
        &mut self,
        input: &[&[u8]],
        in_frames: u32,
    ) -> Result<ResampleOutcome<'_>, ResamplerError>;

    /// The `src` (input) [`ResampleInfo`] this resampler consumes — the
    /// `src` creation argument.
    ///
    /// The C struct keeps the geometry split across `input_freq`/
    /// `input_format`/`input_ch_layout` and the `output_*` fields and
    /// exposes neither side; this accessor surfaces the input side, which
    /// is what the S-032 R02 "drop the resampler when the packet's info
    /// changes" decision keys on. The `dst` info is fixed at creation (the
    /// source path stores its own copy — see the module docs); the avio
    /// fake (`test/conformance/gen/avio_stubs.c`) keeps both.
    fn sample_info(&self) -> ResampleInfo;
}

// ------------------------------------------------------------- mix tables

/// The fixed mono-upmix matrix from `audio-resampler-ffmpeg.c`
/// (`audio_resampler_create`), transcribed verbatim (P2-06.3). The pinned
/// C (the mono-upmix block — applies on **both** the old and the new
/// layout API):
///
/// ```c
/// if (input is mono && rs->output_ch > 1) {
///     const double matrix[MAX_AUDIO_CHANNELS][MAX_AUDIO_CHANNELS] = { ... };
///     if (swr_set_matrix(rs->context, matrix[rs->output_ch - 1], 1) < 0)
///         blog(LOG_DEBUG, "swr_set_matrix failed for mono upmix\n");
/// }
/// ```
///
/// When the input layout is mono and the output has more than one channel,
/// the C hands `swr_set_matrix` row `output_ch - 1` of this table with
/// stride 1: with a single input channel, output channel `i` (0-based, in
/// the destination layout's FFmpeg channel order) receives
/// `mono_in * MONO_UPMIX_MATRIX[output_ch - 1][i]` — see
/// [`mono_upmix_coefficients`]. A `swr_set_matrix` failure is **non-fatal**
/// (DEBUG log only — the resampler keeps swresample's default mono upmix).
///
/// The table is verbatim from the C (each C row is a designated-initialiser
/// list; the remaining entries are C's implicit `0.0`). Two things to
/// notice — copy the C exactly, do not "fix" it (P2-06.2):
///
/// - the LFE channel gets a `0` coefficient for 3-channel (row 2),
///   5-channel (row 4) and 8-channel (row 7) outputs — but **not** for
///   6-channel (row 5, 5.1: all ones, LFE included). The LFE *index*
///   depends on the row's layout: it is index 3 in the FL/FR/FC/LFE/...
///   order (rows 4, 5, 7) but index 2 for 2.1 (row 2, FL|FR|LFE — no
///   center, so index 3 there is implicit padding zero). The pinned
///   reference is inconsistent at row 5; the golden
///   (`test/golden/ref-dump/media.golden`, `# media/resampler`) pins it
///   as-is.
/// - rows 0 and 6 are unreachable through OBS layouts (row 0: the
///   `output_ch > 1` guard excludes mono output; row 6: 7-channel is not
///   an OBS layout — `SPEAKERS_7POINT1` is 8 channels) — tabulated anyway
///   because the C table is 8×8.
///
/// This is the **only** fixed mix matrix in the pinned C source. The
/// general up-/down-mix coefficients (stereo↔5.1↔7.1 etc.) are computed
/// inside libswresample's default rematrixing, not present in the pinned
/// source — P2-06.2 (landed behind the `swresample` feature) unblocked
/// tabulating them, and the P2-06.3 follow-up (2026-12-26) goldened them:
/// `test/swr-mix-ref/mix-coefficients.golden` +
/// `tests/resampler_mix_coefficients.rs` (version-gated; the delivered
/// resampler keeps using swr's internal conversion — these coefficients
/// pin/verify it, they are not consumed here).
pub const MONO_UPMIX_MATRIX: [[f64; MAX_AUDIO_CHANNELS]; MAX_AUDIO_CHANNELS] = [
    [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], // C row 0: {1}
    [1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], // C row 1: {1, 1}
    [1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], // C row 2: {1, 1, 0}
    [1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0], // C row 3: {1, 1, 1, 1}
    [1.0, 1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0], // C row 4: {1, 1, 1, 0, 1}
    [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0], // C row 5: {1, 1, 1, 1, 1, 1}
    [1.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 0.0], // C row 6: {1, 1, 1, 0, 1, 1, 1}
    [1.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0], // C row 7: {1, 1, 1, 0, 1, 1, 1, 1}
];

/// The mono-upmix coefficients C's `swr_set_matrix` call uses for an
/// `output_ch`-channel destination: row `output_ch - 1` of
/// [`MONO_UPMIX_MATRIX`], truncated to the first `output_ch` entries (the
/// stride-1 row read; C indexes `matrix[rs->output_ch - 1]`). `None` when
/// the C guard does not hold (`output_ch < 2` — the input is mono and the
/// output has more than one channel — or `output_ch > MAX_AUDIO_CHANNELS`).
pub fn mono_upmix_coefficients(output_ch: u32) -> Option<&'static [f64]> {
    let n = usize::try_from(output_ch).ok()?;
    if !(2..=MAX_AUDIO_CHANNELS).contains(&n) {
        return None;
    }
    Some(&MONO_UPMIX_MATRIX[n - 1][..n])
}

/// The `speaker_layout` → FFmpeg channel-layout mapping the pinned C
/// `convert_speaker_layout` returns (old API, libswresample < 4.5.100;
/// `audio-resampler-ffmpeg.c`), as the exact mask symbols the C switch
/// names (P2-06.3; goldened in `test/golden/ref-dump/media.golden`,
/// `# media/resampler`). `None` = C returns `0` (`SPEAKERS_UNKNOWN` — no
/// layout; the C switch's trailing "shouldn't get here" `return 0` covers
/// every undefined value the same way).
///
/// The mask *values* are FFmpeg's (not in the pinned OBS source — the
/// P2-06.2 wrapper resolves the symbols against the real FFmpeg headers);
/// the OBS-side mapping itself is what this table pins. Quirks to copy
/// exactly (module docs): `Point21` → `SURROUND` (FFmpeg's 3.0 FL|FR|FC,
/// not FL|FR|LFE), `Point51` → `5POINT1_BACK` (BL/BR, not SIDE). The
/// new-API path (>= 4.5.100) does not use this table — see the module
/// docs.
pub const SPEAKER_TO_AV_CHANNEL_LAYOUT: &[(SpeakerLayout, Option<&'static str>)] = &[
    (SpeakerLayout::Unknown, None),
    (SpeakerLayout::Mono, Some("AV_CH_LAYOUT_MONO")),
    (SpeakerLayout::Stereo, Some("AV_CH_LAYOUT_STEREO")),
    (SpeakerLayout::Point21, Some("AV_CH_LAYOUT_SURROUND")),
    (SpeakerLayout::Point40, Some("AV_CH_LAYOUT_4POINT0")),
    (SpeakerLayout::Point41, Some("AV_CH_LAYOUT_4POINT1")),
    (SpeakerLayout::Point51, Some("AV_CH_LAYOUT_5POINT1_BACK")),
    (SpeakerLayout::Point71, Some("AV_CH_LAYOUT_7POINT1")),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The trait is object-safe and usable as the injected dependency
    /// S-032 §9 describes: a stand-in behind `Box<dyn Resampler>` whose
    /// creation arguments and resample calls are observable (the S-032
    /// conformance harness's zero-order-hold stand-in plays the same role —
    /// `test/conformance/gen/audiomix_stubs.c`; the S-044 avio harness has
    /// a separate, non-ZOH, fake — `test/conformance/gen/avio_stubs.c`).
    #[test]
    fn trait_is_object_safe_with_a_fake() {
        struct HoldFake {
            src: ResampleInfo,
            out: Vec<u8>,
            calls: u32,
        }
        impl Resampler for HoldFake {
            fn resample(
                &mut self,
                input: &[&[u8]],
                in_frames: u32,
            ) -> Result<ResampleOutcome<'_>, ResamplerError> {
                self.calls += 1;
                // "Zero-order hold": repeat the first input plane's first
                // f32 sample across the produced frames of one output plane.
                let in0: &[u8] = input.first().copied().unwrap_or(&[]);
                let sample: [u8; 4] = in0.try_into().unwrap_or([0; 4]);
                let n = (in_frames as usize).min(self.out.len() / 4);
                for i in 0..n {
                    self.out[i * 4..i * 4 + 4].copy_from_slice(&sample);
                }
                let empty: &[u8] = &[];
                let mut planes: [&[u8]; MAX_AV_PLANES] = [empty; MAX_AV_PLANES];
                planes[0] = &self.out[..n * 4];
                Ok(ResampleOutcome {
                    planes,
                    frames: in_frames,
                    ts_offset: 0,
                })
            }
            fn sample_info(&self) -> ResampleInfo {
                self.src
            }
        }

        let src = ResampleInfo {
            samples_per_sec: 44100,
            format: crate::enums::AudioFormat::Float,
            speakers: SpeakerLayout::Mono,
        };
        let mut concrete = HoldFake {
            src,
            out: vec![0; 16],
            calls: 0,
        };
        let in_plane: [u8; 4] = [0x00, 0x00, 0x80, 0x3f]; // 1.0f32, LE
        let expected: Vec<u8> = [in_plane, in_plane].concat();
        // The unsized coercion to `dyn Resampler` is the object-safety
        // proof (the same dispatch the harness's fake gets via
        // `Box<dyn Resampler>`).
        let fake: &mut dyn Resampler = &mut concrete;
        let info = fake.sample_info();
        assert_eq!(info.samples_per_sec, src.samples_per_sec);
        assert_eq!(info.format, src.format);
        assert_eq!(info.speakers, src.speakers);
        let outcome = fake.resample(&[&in_plane], 2).expect("fake succeeds");
        assert_eq!(outcome.frames, 2);
        assert_eq!(outcome.ts_offset, 0);
        // One output plane, two held frames of 1.0f32; the rest empty.
        assert_eq!(outcome.planes[0], &expected[..]);
        assert!(outcome.planes[1..].iter().all(|p| p.is_empty()));
        assert_eq!(concrete.calls, 1);
    }

    /// [`mono_upmix_coefficients`] follows the C call shape
    /// (`matrix[output_ch - 1]`, stride 1, guard `output_ch > 1`): the
    /// first `output_ch` entries of row `output_ch - 1`; `None` outside
    /// 2..=8. Pins the 5.1 LFE quirk (row 5 keeps 1.0 at index 3) and the
    /// zeroed LFE rows. The golden test
    /// (`tests/resampler_mix_tables.rs`) pins the table itself against the
    /// C ref-dump.
    #[test]
    fn mono_upmix_coefficients_match_the_c_call_shape() {
        assert_eq!(mono_upmix_coefficients(0), None);
        assert_eq!(mono_upmix_coefficients(1), None); // C guard: output_ch > 1
        assert_eq!(mono_upmix_coefficients(9), None);
        assert_eq!(mono_upmix_coefficients(u32::MAX), None);

        // stereo: {1, 1}
        assert_eq!(mono_upmix_coefficients(2), Some(&[1.0, 1.0][..]));
        // 2.1: {1, 1, 0} — LFE zeroed
        assert_eq!(mono_upmix_coefficients(3), Some(&[1.0, 1.0, 0.0][..]));
        // 4.0: {1, 1, 1, 1} — no LFE in the layout
        assert_eq!(mono_upmix_coefficients(4), Some(&[1.0; 4][..]));
        // 4.1: {1, 1, 1, 0, 1} — LFE (index 3) zeroed
        assert_eq!(
            mono_upmix_coefficients(5),
            Some(&[1.0, 1.0, 1.0, 0.0, 1.0][..])
        );
        // 5.1: {1, 1, 1, 1, 1, 1} — the quirk: LFE (index 3) NOT zeroed
        assert_eq!(mono_upmix_coefficients(6), Some(&[1.0; 6][..]));
        // 7.1: {1, 1, 1, 0, 1, 1, 1, 1} — LFE (index 3) zeroed
        assert_eq!(
            mono_upmix_coefficients(8),
            Some(&[1.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0][..])
        );

        // The coefficients are the verbatim table rows (cross-checks the
        // helper's indexing against the table itself).
        for output_ch in 2..=MAX_AUDIO_CHANNELS as u32 {
            let n = output_ch as usize;
            assert_eq!(
                mono_upmix_coefficients(output_ch),
                Some(&MONO_UPMIX_MATRIX[n - 1][..n])
            );
        }
    }
}
