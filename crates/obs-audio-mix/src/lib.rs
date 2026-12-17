//! obs-audio-mix: the audio mixer callback and the source-audio pipeline
//! (OBS 33.0.1 `libobs/obs-audio.c` + the audio parts of `obs-source.c`).
//!
//! Ported piece by piece in Phase 2 (spec
//! `docs/rust-rewrite/specs/S-032-audio-mixer-controls.md`). Landed so far:
//!
//! - [`mixer`]: the P2-13 mixing callback — `audio_callback` R30–R44: the
//!   render-order build (R31/R32, the Q-2 duplicate-root tagging), the
//!   render loop (R33, the R37 monitoring silence + the R39 lagged-source
//!   recovery), `calc_min_ts`/`find_min_ts`/`mark_invalid_sources` (R34,
//!   the Q-8 pending side effect of R38), the buffering algorithms
//!   (§6.1 `add_audio_buffering`/`set_fixed_audio_buffering`, R35/R36, D-3),
//!   `mix_audio` (R40, summation only — volume/mute/mask are applied
//!   source-side), `discard_audio`/`discard_if_stopped` (R41–R43) and the
//!   finish/tasks step (R44).
//! - [`source`]: the fake source the mixer consumes (the P2-13 subtask:
//!   "the source buffers are supplied by a fake source here") — the
//!   `obs_source_audio_render` dispatch (R23–R26), the volume/action
//!   machinery (R17–R21, R28/R29 — ported for the P2-13.3 Q-1 pitfall),
//!   the `"volume"`/`"destroy"` signal connections + the audio-capture
//!   callbacks (R14/R22 — ported for P2-14's volmeter), and the ingestion
//!   stand-in (`obs_source_output_audio` R01–R16 minus the deferred
//!   kernels).
//! - [`fader`]: the P2-14.1 faders — the cubic / IEC 60268-18 / log
//!   curves (R45), `set_db`/`set_deflection`/`set_mul` + the clamping
//!   (R46), `attach_source`/`detach_source` (R47, the Q-6 ignore quirk),
//!   the `"volume"` handler (R48) and `db_to_def` (R49).
//! - [`volmeter`]: the P2-14.2/.3 volmeters — `create`/`attach_source`/
//!   `add_callback`/`set_peak_meter_type` (R50–R55), the sample-peak +
//!   magnitude processing (the Q-4 quirks) and the §6.2 true-peak
//!   interpolation (the Whittaker–Shannon coefficients exactly as in the
//!   C).
//! - [`kernels`]: the P2-16 obs-source audio kernels — the per-mix volume
//!   gain (`multiply_output_audio`/`multiply_vol_data`/`apply_audio_volume`,
//!   R28/R29's buffer steps — consolidated from the P2-13/P2-14 volume
//!   port), the tick's mixer-mask clear/replicate block (R26), the balance
//!   kernel (R04, the sine-law pan matrix) and the mono downmix (R05),
//!   all as pure functions over fake buffers.
//!
//! Not ported yet (later subtasks / deferred with reasons): the ingestion
//! filter chain (R06 — P4-05), the resampler numerics (R02/R03 hook only —
//! P2-06.2), and the real `obs_source_t` object-model integration (P4-05).
//!
//! The reference sources are the pinned checkout
//! `/home/ripmav/projects/obs-studio/libobs/` (tag 33.0.1). The conformance
//! vectors are the audiomix scripts (`test/conformance/scripts/audiomix/`,
//! runner `gen/audiomix_runner.c`); the replay harness
//! (`tests/audiomix_vectors.rs`) pins this crate's output against the
//! committed C-generated vectors. The P2-16 kernel goldens
//! (`tests/kernels.rs` + `test/golden/p216-kernels.golden`) pin the
//! kernels against a verbatim-copy C harness. Matrix:
//! `docs/tests/obs-audio-mix-mixer.md`,
//! `docs/tests/obs-audio-mix-kernels.md`.

pub mod fader;
pub mod kernels;
pub mod mixer;
pub mod source;
pub mod volmeter;
