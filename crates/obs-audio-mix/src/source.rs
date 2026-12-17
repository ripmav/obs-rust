//! The source side of the audio pipeline (P2-13): the fake [`Source`] the
//! mixer consumes, plus the source-audio parts of `libobs/obs-source.c` that
//! the mixing callback (P2-13, spec S-032 §5.6) reaches into.
//!
//! Reference (read-only pin, OBS 33.0.1): `libobs/obs-source.c` —
//! `obs_source_audio_render` (R23–R26), `custom_audio_render` (R24),
//! `audio_submix` (R25), `process_audio_source_tick` (R26),
//! `apply_audio_volume`/`apply_audio_actions`/`get_source_volume`
//! (R20/R21/R28/R29), `obs_source_output_audio` +
//! `source_output_audio_data` (ingestion R01–R16), `source_output_audio_place`
//! /`_push_back` (R15/R16) and the resampler hook (R02/R03, D-2).
//!
//! # What this module is (and is not)
//!
//! In the C build the mixer (`obs-audio.c`, [`crate::mixer`]) reaches into
//! `obs_source_t` fields under per-source mutexes. Phase 2 ports the
//! **algorithm** with a fake source (the P2-13 subtask: "the source buffers
//! are supplied by a fake source here; P4-05's allocation is out of scope"),
//! so [`Source`] owns the per-source audio state of spec S-032 §3.1 as plain
//! fields — no object model, no mutexes (the vectors are single-threaded;
//! spec §7: "the mixing algorithm is a function of the call sequence and the
//! fake clock only"). Phase 4 (P4-05) replaces this with the real
//! `obs_source_t` integration; the field set and the arithmetic here are the
//! faithful port.
//!
//! Ported surface (spec S-032 R-numbers):
//!
//! - **Render** (what the mixer receives, §5.5): [`Source::audio_render`] =
//!   `obs_source_audio_render` (R23 no-output-buf, R24 custom render, R25
//!   submix feed-back, R26 the FIFO tick), including the Q-7 behaviour (a
//!   custom render only zeroes the mixes in `mixers`; stale data in other
//!   mixes survives).
//! - **Volume/actions** (§5.4/§5.5): [`Source::set_volume`]/[`Source::set_muted`]
//!   (R17/R18 queueing), [`get_source_volume`](Source::get_source_volume)
//!   (R21), `apply_audio_action` (R20), `apply_audio_actions` (R29, the
//!   per-frame volume ramp) and `apply_audio_volume` (R28). These are
//!   nominally P2-16 surface, but the P2-13.3 pitfall **Q-1** (vector
//!   `37_monitoring`: the monitoring-silence `muted` is the audio-thread
//!   copy, applied only when that source is rendered) is only observable
//!   through them — they are ported here for P2-13.3's done-when. P2-16
//!   **consolidated** the buffer arithmetic of the volume path (R28/R29's
//!   multiplies, the tick's mixer-mask clear/replicate) into
//!   [`crate::kernels`]: the methods here keep the stateful orchestration
//!   (the action queue, [`Source::get_source_volume`]) and delegate the
//!   buffer work — one copy of the arithmetic, no divergence.
//! - **Ingestion** (§5.1–5.3): [`Source::output_audio`] =
//!   `obs_source_output_audio` — R01 (absent planes), R02/R03 (the
//!   resampler **hook**: sample-info change detection, the output-format
//!   fast path, D-2's stale/empty re-ingest on failure), R07–R14
//!   (`source_output_audio_data`: the timing rules R08–R12 incl. the ts-jump
//!   and smoothing branches, R13 append-vs-place), R15 (append) and R16
//!   (place: zero-filled gap + truncate).
//!
//! Deliberately **not** ported (deferred, with the owning subtask):
//!
//! - R06 filters (the filter-chain kernel — P4-05). The fake source
//!   applies none; no filters exist. (R04 balance / R05 force-mono landed
//!   with P2-16 — [`crate::kernels`], wired into [`Source::output_audio`];
//!   no in-scope vector exercises them: balance defaults to 0.5 = the dead
//!   band, no source sets FORCE_MONO.)
//! - R02/R03's resampler **numerics** and the creation factory (P2-06.2 /
//!   P4-05): a packet whose `(rate, format, speakers)` differs from the
//!   output format marks `audio_failed` (the ERROR line of the failed
//!   `audio_resampler_create`) and runs D-2; the hook contract is ported,
//!   the conversion is not. No in-scope vector resamples (every packet is
//!   the output format).
//! - R14 capture callbacks + R22 `source_muted`: **ported for P2-14** (the
//!   volmeter registers a capture callback per attach; `output_audio`
//!   fires them newest first with the unadjusted packet and the R22
//!   flag). The rest of the capture surface (the callback list's real
//!   object-model home) stays with P4-05.
//! - Signals: the `"volume"` signal (R17, the Q-3 calldata rewrite) and
//!   the `"destroy"` signal are **ported for P2-14** (the fader/volmeter
//!   connect here; [`Source::set_volume`] fires the handlers in connection
//!   order). The full `signal_handler` system (the other signals, the
//!   calldata types) stays with P4-05; the other setters (`mute`, …) keep
//!   the no-handler path of C.
//!
//! The conformance vectors are the audiomix scripts of
//! `test/conformance/scripts/audiomix/`; the replay harness
//! (`tests/audiomix_vectors.rs`) pins this module's output against the
//! committed C-generated vectors, including the Q-1/Q-2/Q-8 pitfalls.
//!
//! Matrix: `docs/tests/obs-audio-mix-mixer.md`.

use std::collections::VecDeque;
use std::rc::Rc;

use obs_media_io::audio::{
    get_audio_channels, is_audio_planar, ns_to_audio_frames, util_mul_div64,
};
use obs_media_io::enums::{
    AUDIO_OUTPUT_FRAMES, AudioFormat, MAX_AUDIO_CHANNELS, MAX_AUDIO_MIXES, SpeakerLayout,
};

use crate::kernels::{self, BalanceType};
use crate::mixer::{LogSink, OutputInfo};

/// C `MAX_TS_VAR` (`obs-source.c`): the window inside which an ingested
/// timestamp counts as "directly set" (R08).
pub const MAX_TS_VAR: u64 = 2_000_000_000;

/// C `TS_SMOOTHING_THRESHOLD` (`obs-source.c`, R09/R11).
pub const TS_SMOOTHING_THRESHOLD: u64 = 70_000_000;

/// C `MAX_BUF_SIZE` (`obs-source.c`): the per-channel input FIFO cap, in
/// **bytes** (`1000 * AUDIO_OUTPUT_FRAMES * sizeof(float)`). The port stores
/// the FIFOs as `f32` (frames), so the cap is expressed in frames below.
pub const MAX_BUF_FRAMES: usize = 1000 * AUDIO_OUTPUT_FRAMES;

/// C `MAX_AUDIO_SIZE` (`obs-audio.c`, `discard_audio`): 1024 frames in
/// bytes; the port compares frames directly.
pub const MAX_AUDIO_FRAMES: usize = AUDIO_OUTPUT_FRAMES;

/// C `struct audio_action` types (R20).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AudioAction {
    /// `AUDIO_ACTION_VOL` — sets the audio-thread `volume` copy.
    Vol { timestamp: u64, vol: f32 },
    /// `AUDIO_ACTION_MUTE` — sets the audio-thread `muted` copy.
    Mute { timestamp: u64, set: bool },
    /// `AUDIO_ACTION_PTT` — sets the audio-thread `push_to_talk_pressed`.
    Ptt { timestamp: u64, set: bool },
    /// `AUDIO_ACTION_PTM` — sets the audio-thread `push_to_mute_pressed`.
    Ptm { timestamp: u64, set: bool },
}

impl AudioAction {
    /// The action's wall-clock timestamp (R17–R19: `os_gettime_ns()` at the
    /// setter call).
    #[must_use]
    pub fn timestamp(&self) -> u64 {
        match *self {
            Self::Vol { timestamp, .. }
            | Self::Mute { timestamp, .. }
            | Self::Ptt { timestamp, .. }
            | Self::Ptm { timestamp, .. } => timestamp,
        }
    }

    /// The `Vol` action's volume (the **original** value — Q-3: a
    /// signal-handler rewrite changes `user_volume` only, the queued action
    /// keeps the value the setter was called with).
    #[must_use]
    pub fn vol(&self) -> f32 {
        match *self {
            Self::Vol { vol, .. } => vol,
            other => panic!("AudioAction::{other:?} is not a Vol"),
        }
    }
}

/// A connected control's identity token (P2-14): the port's stand-in for
/// C's `(function, void *param)` signal-handler pair — the fader/volmeter
/// hand their own shared state as the param, so the connection identity is
/// the control's registration token. A uniquely-allocated shared cell:
/// [`Rc::ptr_eq`] is unique while any holder lives (the registered closure
/// keeps the token alive), which is what `detach_source` needs to find the
/// control's entries again.
#[derive(Clone, Debug)]
pub struct HandlerToken(Rc<HandlerTokenInner>);

#[derive(Debug)]
struct HandlerTokenInner;

impl HandlerToken {
    /// A fresh, unique token (one per connection site — C: one fader/meter
    /// allocation per `obs_fader_create`/`obs_volmeter_create`).
    #[must_use]
    pub fn new() -> Self {
        Self(Rc::new(HandlerTokenInner))
    }
}

impl Default for HandlerToken {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for HandlerToken {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for HandlerToken {}

/// A `"volume"` signal handler (P2-14 subset of the signal system — the
/// real `signal_handler` comes with P4-05): the calldata float **in**, the
/// possibly-rewritten float **out** (C: `signal_handler_signal(sh, "volume",
/// &cd)` — handlers run in connection order and may rewrite the calldata;
/// Q-3: the rewrite reaches `user_volume`, not the queued action).
pub type VolumeHandler = Box<dyn FnMut(f32) -> f32>;

/// One `"volume"` connection (C: one `signal_handler_connect` entry).
pub struct VolumeHandlerSlot {
    /// The connecting control's identity ([`HandlerToken`]).
    pub token: HandlerToken,
    /// The handler.
    pub handler: VolumeHandler,
}

impl std::fmt::Debug for VolumeHandlerSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolumeHandlerSlot")
            .field("token", &self.token)
            .finish_non_exhaustive()
    }
}

impl VolumeHandlerSlot {
    /// A slot without a control identity (the runner's `sig_halve` test
    /// handler — C: `signal_handler_connect(..., sig_halve, NULL)`; such a
    /// connection is never detached by a fader/meter `detach`).
    #[must_use]
    pub fn anonymous(handler: VolumeHandler) -> Self {
        Self {
            token: HandlerToken::new(),
            handler,
        }
    }
}

/// A `"destroy"` signal handler (P2-14 subset): the fader/volmeter detach
/// handlers (R47/R50 — `fader_source_destroyed` /
/// `volmeter_source_destroyed`).
pub type DestroyHandler = Box<dyn FnMut()>;

/// One `"destroy"` connection (identity as [`VolumeHandlerSlot`]).
pub struct DestroyHandlerSlot {
    /// The connecting control's identity.
    pub token: HandlerToken,
    /// The handler.
    pub handler: DestroyHandler,
}

impl std::fmt::Debug for DestroyHandlerSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DestroyHandlerSlot")
            .field("token", &self.token)
            .finish_non_exhaustive()
    }
}

/// An audio capture callback (R14): C calls
/// `callback(param, source, in, muted)` — the port passes the two source
/// fields the volmeter reads instead of the source itself (`user_muted`,
/// for R51's `muted && !user_muted`) plus the **unadjusted** stored packet
/// and the [`Source::source_muted`] flag.
pub type AudioCaptureCallback = Box<dyn FnMut(&AudioDataStore, bool, bool)>;

/// One audio-capture-callback registration (R14; the volmeter registers one
/// per attach — C: `obs_source_add_audio_capture_callback`; invocation is
/// **newest registration first**, [`Source`] fires them so).
impl std::fmt::Debug for CaptureCallbackSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptureCallbackSlot")
            .field("token", &self.token)
            .finish_non_exhaustive()
    }
}
pub struct CaptureCallbackSlot {
    /// The registering control's identity.
    pub token: HandlerToken,
    /// The callback.
    pub callback: AudioCaptureCallback,
}

/// The fake source's kind — the conformance stub's `enum am_kind`
/// (`test/conformance/gen/audiomix_stubs.c`), i.e. the `info.type` +
/// `info.output_flags` + callback combination the vectors exercise.
///
/// `Filter` (`am_kind` 4, used by vector 36 only) is **deferred** (R06 is a
/// P4-05 kernel); the harness rejects it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// `OBS_SOURCE_TYPE_INPUT` + `OBS_SOURCE_AUDIO`.
    Input,
    /// INPUT + AUDIO + COMPOSITE, with `audio_render` **and**
    /// `enum_active_sources` (the stub's scene stand-in).
    Custom,
    /// INPUT + AUDIO with `audio_render` (no composite flag).
    CustomAudio,
    /// INPUT + AUDIO + SUBMIX, with `audio_mix`.
    Submix,
}

impl SourceKind {
    /// C `info.output_flags & OBS_SOURCE_AUDIO` — every kind carries it.
    #[must_use]
    pub fn has_audio_flag(&self) -> bool {
        true
    }

    /// C `info.output_flags & OBS_SOURCE_COMPOSITE`.
    #[must_use]
    pub fn is_composite(&self) -> bool {
        matches!(self, Self::Custom)
    }

    /// C `info.output_flags & OBS_SOURCE_SUBMIX`.
    #[must_use]
    pub fn is_submix(&self) -> bool {
        matches!(self, Self::Submix)
    }

    /// C `info.audio_render != NULL` (R24/R33 dispatch).
    #[must_use]
    pub fn has_audio_render(&self) -> bool {
        matches!(self, Self::Custom | Self::CustomAudio)
    }

    /// C `info.audio_mix != NULL` (R25 dispatch).
    #[must_use]
    pub fn has_audio_mix(&self) -> bool {
        matches!(self, Self::Submix)
    }

    /// C `info.enum_active_sources != NULL` — the conformance stub sets it
    /// for `AM_CUSTOM` only (`am_enum_children`); C's
    /// `obs_source_enum_active_tree` early-returns for every other kind
    /// (`am_add_child` accepts children on any kind, but they are never
    /// enumerated).
    #[must_use]
    pub fn has_enum_active_sources(&self) -> bool {
        matches!(self, Self::Custom)
    }

    /// C `is_individual_audio_source`: type INPUT, AUDIO flag, **not**
    /// COMPOSITE (R31 `add2` duplicate tagging).
    #[must_use]
    pub fn is_individual_audio_source(&self) -> bool {
        self.has_audio_flag() && !self.is_composite()
    }

    /// C `is_audio_source || is_composite_source` — the output-buffer
    /// allocation condition (`obs_source_init`).
    #[must_use]
    pub fn allocates_output_buf(&self) -> bool {
        self.has_audio_flag() || self.is_composite()
    }
}

/// The fake source's scripted render behaviour — the stub's `struct am_src`
/// `ok`/`ts`/`value` fields, set by the harness `custom` command (`am_cfg`).
/// `gain`/`drop` (the filter stub) are deferred with R06.
#[derive(Debug, Clone, Copy)]
pub struct RenderConfig {
    /// `am_src.ok` — the `audio_render`/`audio_mix` result.
    pub ok: bool,
    /// `am_src.ts` — the reported timestamp; [`TsSpec::TickStart`] is the
    /// stub's `AM_TS_TICK` (the start of the tick being mixed).
    pub ts: TsSpec,
    /// `am_src.value` — the sample value written (× channel+1).
    pub value: f32,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            ok: true,
            ts: TsSpec::TickStart,
            value: 0.0,
        }
    }
}

/// `am_src.ts`: a fixed timestamp, or the tick start (`AM_TS_TICK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TsSpec {
    /// `AM_TS_TICK` — resolve to the current tick's start timestamp.
    TickStart,
    /// A fixed timestamp.
    Fixed(u64),
}

/// An ingested packet (the `output` command's shape: `struct obs_source_audio`
/// with owned float planes).
#[derive(Debug, Clone)]
pub struct AudioPacket {
    /// `samples_per_sec`.
    pub samples_per_sec: u32,
    /// `format` (the stub always sends `AUDIO_FORMAT_FLOAT_PLANAR`).
    pub format: AudioFormat,
    /// `speakers`.
    pub speakers: SpeakerLayout,
    /// `frames`.
    pub frames: u32,
    /// `timestamp`.
    pub timestamp: u64,
    /// The planes (at most `MAX_AV_PLANES`); indices at or beyond
    /// `get_audio_planes(format, speakers)` are treated as absent (R01).
    pub planes: Vec<Vec<f32>>,
}

/// The source's stored post-conversion packet (`source->audio_data`,
/// `copy_audio_data`; D-2 makes a failure re-ingest the previous — or an
/// empty — stored packet).
#[derive(Debug, Clone, Default)]
pub struct AudioDataStore {
    /// `frames`.
    pub frames: u32,
    /// `timestamp` (the **unadjusted** packet timestamp).
    pub timestamp: u64,
    /// The planes (one per output plane copied).
    pub planes: Vec<Vec<f32>>,
}

/// The per-source context the render/ingest paths need from the fake core:
/// the audio output geometry (R/C + format, "read from the audio output"),
/// the fake clock (`os_gettime_ns`) and the log sink (`blog`). The output
/// info is owned (it is `Copy`) so the context never borrows the mixer.
pub struct SourceCtx<'a> {
    /// The audio output info (sample rate / format / speakers).
    pub output: OutputInfo,
    /// The fake clock value (`os_gettime_ns()`).
    pub clock_ns: u64,
    /// The log sink (`blog`).
    pub log: &'a mut dyn LogSink,
}

/// `close_float(f1, f2, precision)` (`libobs/graphics/math-defs.h`).
#[must_use]
pub fn close_float(f1: f32, f2: f32, precision: f32) -> bool {
    (f1 - f2).abs() <= precision
}

/// C `conv_frames_to_time` (`obs-source.c`): guarded (`rate == 0` → 0).
#[must_use]
pub fn conv_frames_to_time(sample_rate: u32, frames: u64) -> u64 {
    if sample_rate == 0 {
        return 0;
    }
    util_mul_div64(frames, 1_000_000_000, u64::from(sample_rate))
}

/// C `conv_time_to_frames` (`obs-source.c`).
#[must_use]
pub fn conv_time_to_frames(sample_rate: u32, duration: u64) -> usize {
    util_mul_div64(duration, u64::from(sample_rate), 1_000_000_000) as usize
}

/// C `uint64_diff` (`obs-source.c`): `|a - b|` without wrapping.
#[must_use]
pub fn uint64_diff(a: u64, b: u64) -> u64 {
    a.abs_diff(b)
}

/// One fake source: the per-source audio state of spec S-032 §3.1 plus the
/// scripted render behaviour. Fields are public — this is the phase-2 fake
/// (P4-05 replaces the struct with the real object); the **arithmetic** in
/// the methods below is the faithful port.
#[derive(Debug)]
pub struct Source {
    /// The source name (`context.name`).
    pub name: String,
    /// The kind (flags + callbacks).
    pub kind: SourceKind,
    /// The scripted render behaviour (`am_src.ok/ts/value`).
    pub render: RenderConfig,
    /// The children enumerated by `enum_active_sources` (R31; `Custom`
    /// only — the stub enumerates direct children, one level, in order).
    pub children: Vec<usize>,

    // ------------------------------------------------------------- mixer state (§3.1)
    /// `audio_ts` (0 = none).
    pub audio_ts: u64,
    /// `audio_pending`.
    pub audio_pending: bool,
    /// `pending_stop` (R43).
    pub pending_stop: bool,
    /// `audio_input_buf[8]` — the per-channel input FIFOs (C: deques of
    /// bytes; the port stores frames).
    pub input_buf: [VecDeque<f32>; MAX_AUDIO_CHANNELS],
    /// `last_audio_input_buf_size` (R43; C: bytes — the port stores frames).
    pub last_input_size: usize,
    /// `audio_output_buf[6][8][1024]` as one flat buffer, mix-major
    /// (`ptr + mix * 1024 * 8 + 1024 * ch`, exactly C's allocation); `None`
    /// for a source without the AUDIO/COMPOSITE flag (R23).
    pub output_buf: Option<Vec<f32>>,
    /// `audio_mix_buf` (the submix scratch, R25); `None` unless SUBMIX.
    pub mix_buf: Option<Vec<f32>>,
    /// `audio_mixers` (default `0xFF`).
    pub audio_mixers: u32,
    /// `volume` — the **audio-thread** copy (R20 applies VOL actions here).
    pub volume: f32,
    /// `muted` — the audio-thread copy (Q-1: updated only when the source
    /// is rendered, via R29).
    pub muted: bool,
    /// `push_to_talk_pressed` — the audio-thread copy.
    pub ptt_pressed: bool,
    /// `push_to_mute_pressed` — the audio-thread copy.
    pub ptm_pressed: bool,
    /// `user_volume` (R17: the value read back from the signal; no handler
    /// in the fake source → the set value).
    pub user_volume: f32,
    /// `user_muted` (R18).
    pub user_muted: bool,
    /// `user_push_to_talk_pressed` (R19; read by R22 `source_muted`).
    pub user_ptt_pressed: bool,
    /// `user_push_to_mute_pressed` (R19).
    pub user_ptm_pressed: bool,
    /// `enabled` (R21: a disabled source is muted).
    pub enabled: bool,
    /// `push_to_mute_enabled`.
    pub push_to_mute_enabled: bool,
    /// `push_to_mute_delay` (ms).
    pub push_to_mute_delay_ms: u64,
    /// `push_to_talk_enabled`.
    pub push_to_talk_enabled: bool,
    /// `push_to_talk_delay` (ms).
    pub push_to_talk_delay_ms: u64,
    /// `push_to_mute_stop_time` (R21 side effect).
    pub push_to_mute_stop_time: u64,
    /// `push_to_talk_stop_time` (R21 side effect).
    pub push_to_talk_stop_time: u64,
    /// `balance` (default 0.5; R04 — the sine-law balance kernel, P2-16;
    /// applied in [`Source::output_audio`] outside the 0.49/0.51 dead band).
    pub balance: f32,
    /// `sync_offset` (R12).
    pub sync_offset: i64,
    /// `last_sync_offset` (R12).
    pub last_sync_offset: i64,
    /// `OBS_SOURCE_FLAG_FORCE_MONO` (R05 — the mono downmix kernel, P2-16;
    /// applied in [`Source::output_audio`]).
    pub force_mono: bool,
    /// `monitoring_type` (0 none, 1 monitor-only, 2 monitor-and-output;
    /// R13: monitor-only sources store nothing).
    pub monitoring_type: u8,
    /// `monitoring_enabled` (R37).
    pub monitoring_enabled: bool,
    /// `timing_set` (R08/R09).
    pub timing_set: bool,
    /// `timing_adjust` (wrapping `u64`, R09/R10).
    pub timing_adjust: u64,
    /// `resample_offset` (R03 hook; always 0 in the fake source — no
    /// resampler numerics).
    pub resample_offset: u64,
    /// `next_audio_ts_min` (R10).
    pub next_audio_ts_min: u64,
    /// `next_audio_sys_ts_min` (R11/R12).
    pub next_audio_sys_ts_min: u64,
    /// `sample_info` (R02; C starts all-zero = `(0, Unknown, Unknown)`).
    pub sample_info: (u32, AudioFormat, SpeakerLayout),
    /// `audio_failed` (R02; D-2).
    pub audio_failed: bool,
    /// `audio_data` — the last stored packet (D-2).
    pub audio_data: AudioDataStore,
    /// `audio_actions` — the queue (R17–R19 push; R29 drains).
    pub audio_actions: VecDeque<AudioAction>,
    /// `audio_is_duplicated` (R31: set by `add2`, cleared when the source
    /// is (re-)added to the render order; persists across ticks).
    pub audio_is_duplicated: bool,
    /// `activate_refs` (`obs_source_active`: `!= 0`).
    pub activate_refs: i32,
    /// `removed` (`obs_source_removed`).
    pub removed: bool,
    /// `async_unbuffered` (R09 smoothing branch).
    pub async_unbuffered: bool,
    /// `async_decoupled` (R09 smoothing branch).
    pub async_decoupled: bool,

    // --------------------------------------------- P2-14 control connections
    /// The connected `"volume"` signal handlers, in **connection order**
    /// (P2-14: the fader/volmeter attach here; the runner's `sig_halve`
    /// too). [`Self::set_volume`] fires them (Q-3: a handler may rewrite
    /// the calldata volume). C: the source's `signal_handler` list for the
    /// `"volume"` signal — the real signal system comes with P4-05; the
    /// port keeps the one signal the faders/volmeters use.
    pub volume_handlers: Vec<VolumeHandlerSlot>,
    /// The connected `"destroy"` signal handlers, in connection order
    /// (R47/R50: the fader/volmeter detach handlers). [`Self::destroy`]
    /// fires them and drops every connection (C: the source's signal
    /// handler dies with the source).
    pub destroy_handlers: Vec<DestroyHandlerSlot>,
    /// The registered audio capture callbacks, in **registration order**
    /// (R14; the volmeter registers one per attach). [`Self::output_audio`]
    /// fires them newest registration first with the unadjusted packet and
    /// the [`Self::source_muted`] flag.
    pub audio_capture_callbacks: Vec<CaptureCallbackSlot>,
}

impl Source {
    /// A fresh source with the C initial state (`obs_source_init` +
    /// `obs_source_init_finalize` + the stub's `am_source_create`):
    /// `volume = user_volume = 1.0`, `balance = 0.5`, `audio_mixers = 0xFF`,
    /// `enabled = true`, output buffer allocated for AUDIO/COMPOSITE kinds,
    /// the submix scratch for SUBMIX, `render` = the stub's `am_src`
    /// defaults (`ok = true`, `ts = AM_TS_TICK`, `value = 0`).
    #[must_use]
    pub fn new(name: &str, kind: SourceKind) -> Self {
        Self {
            name: name.to_owned(),
            kind,
            render: RenderConfig::default(),
            children: Vec::new(),
            audio_ts: 0,
            audio_pending: false,
            pending_stop: false,
            input_buf: Default::default(),
            last_input_size: 0,
            output_buf: kind
                .allocates_output_buf()
                .then(|| vec![0.0f32; MAX_AUDIO_MIXES * MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES]),
            mix_buf: kind
                .is_submix()
                .then(|| vec![0.0f32; MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES]),
            audio_mixers: 0xFF,
            volume: 1.0,
            muted: false,
            ptt_pressed: false,
            ptm_pressed: false,
            user_volume: 1.0,
            user_muted: false,
            user_ptt_pressed: false,
            user_ptm_pressed: false,
            enabled: true,
            push_to_mute_enabled: false,
            push_to_mute_delay_ms: 0,
            push_to_talk_enabled: false,
            push_to_talk_delay_ms: 0,
            push_to_mute_stop_time: 0,
            push_to_talk_stop_time: 0,
            balance: 0.5,
            sync_offset: 0,
            last_sync_offset: 0,
            force_mono: false,
            monitoring_type: 0,
            monitoring_enabled: false,
            timing_set: false,
            timing_adjust: 0,
            resample_offset: 0,
            next_audio_ts_min: 0,
            next_audio_sys_ts_min: 0,
            sample_info: (0, AudioFormat::Unknown, SpeakerLayout::Unknown),
            audio_failed: false,
            audio_data: AudioDataStore::default(),
            audio_actions: VecDeque::new(),
            audio_is_duplicated: false,
            activate_refs: 0,
            removed: false,
            async_unbuffered: false,
            async_decoupled: false,
            volume_handlers: Vec::new(),
            destroy_handlers: Vec::new(),
            audio_capture_callbacks: Vec::new(),
        }
    }

    // ------------------------------------------------------------- output_buf planes

    /// The plane `output_buf[mix][ch]` (C: a `float *` of 1024 samples), or
    /// `None` when the source has no output buffer (R23).
    #[must_use]
    pub fn output_plane(&self, mix: usize, ch: usize) -> Option<&[f32]> {
        let buf = self.output_buf.as_ref()?;
        let start = (mix * MAX_AUDIO_CHANNELS + ch) * AUDIO_OUTPUT_FRAMES;
        Some(&buf[start..start + AUDIO_OUTPUT_FRAMES])
    }

    /// The mutable plane `output_buf[mix][ch]`.
    ///
    /// # Panics
    /// Panics when the source has no output buffer or the indices are out
    /// of range (the callers in C would crash on the NULL plane too).
    pub fn output_plane_mut(&mut self, mix: usize, ch: usize) -> &mut [f32] {
        let buf = self
            .output_buf
            .as_mut()
            .expect("source has no output buffer");
        let start = (mix * MAX_AUDIO_CHANNELS + ch) * AUDIO_OUTPUT_FRAMES;
        &mut buf[start..start + AUDIO_OUTPUT_FRAMES]
    }

    /// The number of frames in the channel-0 input FIFO (`input_buf[0].size`
    /// in C — bytes; the port counts frames).
    #[must_use]
    pub fn input_frames(&self) -> usize {
        self.input_buf[0].len()
    }

    fn zero_output_planes(&mut self, mix: usize, channels: usize) {
        for ch in 0..channels {
            self.output_plane_mut(mix, ch).fill(0.0);
        }
    }

    // ------------------------------------------------------------- ingestion (R01–R16)

    /// `obs_source_output_audio` (R01–R16; R04/R05 apply the balance /
    /// force-mono kernels to the stored packet — P2-16; R06 filters are
    /// still deferred; R14 fires the registered capture callbacks).
    ///
    /// `pkt` is the incoming packet; `ctx` carries the output geometry, the
    /// fake clock and the log sink.
    pub fn output_audio(&mut self, pkt: &AudioPacket, ctx: &mut SourceCtx<'_>) {
        // R01: planes at index >= get_audio_planes(format, speakers) are
        // treated as absent. The stub's `output` command hands out exactly
        // get_audio_channels(speakers) planes; a packet with more is trimmed
        // here (C NULLs the tail pointers).
        let pkt_planes = get_audio_planes_count(pkt.format, pkt.speakers);
        let data: Vec<Vec<f32>> = pkt.planes.iter().take(pkt_planes).cloned().collect();

        // R02/R03 (process_audio): the resampler hook. A packet whose
        // (rate, format, speakers) differs from the stored sample_info
        // resets the hook; the fake source has no resampler numerics
        // (P2-06.2/P4-05 own them), so a non-matching packet marks
        // `audio_failed` exactly like a failed `audio_resampler_create`.
        if self.sample_info != (pkt.samples_per_sec, pkt.format, pkt.speakers) {
            self.sample_info = (pkt.samples_per_sec, pkt.format, pkt.speakers);
            self.resample_offset = 0;
            let matches_output = pkt.samples_per_sec == ctx.output.sample_rate
                && pkt.format == ctx.output.format
                && pkt.speakers == ctx.output.speakers;
            if matches_output {
                self.audio_failed = false;
            } else {
                self.audio_failed = true;
                ctx.log.log(
                    crate::mixer::LogLevel::Error,
                    "creation of resampler failed",
                );
            }
        }

        if self.audio_failed {
            // D-2: the failure path continues past the conversion with the
            // *stored* packet — the previous one for an established source,
            // an empty packet (frames 0) for a fresh one — and the timing
            // logic runs on it.
            let store = self.audio_data.clone();
            self.ingest(&store, ctx);
            return;
        }

        // R03 (no resampler): copy the planes. C copies
        // `audio_output_get_planes` planes from the packet (a missing plane
        // is a zero-length-from-NULL copy — UB, unreachable through the
        // vectors: every packet matches the output geometry); the port
        // zero-fills the missing tail instead.
        let out_planes = get_audio_planes_count(ctx.output.format, ctx.output.speakers);
        let planes: Vec<Vec<f32>> = (0..out_planes)
            .map(|i| {
                data.get(i)
                    .cloned()
                    .unwrap_or_else(|| vec![0.0; pkt.frames as usize])
            })
            .collect();
        self.audio_data = AudioDataStore {
            frames: pkt.frames,
            timestamp: pkt.timestamp,
            planes,
        };

        // R04/R05 (process_audio): the balance + force-mono kernels run on
        // the stored packet — C mutates `source->audio_data` in place after
        // `copy_audio_data`, before the filter/ingest step.
        self.apply_balance_mono(ctx);

        // R06: no filter chain in the fake source (deferred) —
        // `filter_async_audio` returns the stored packet unchanged.
        let store = self.audio_data.clone();
        self.ingest(&store, ctx);
    }

    /// R04/R05 (`process_audio`'s post-copy step, P2-16): apply the balance
    /// and force-mono kernels to the stored packet, in C's order — the
    /// sine-law balance first (only when the output is **not** mono, the
    /// geometry is stereo and the balance is outside C's `[0.49, 0.51]`
    /// dead band), then the force-mono downmix to the output channel count
    /// (only when the output is not mono and `OBS_SOURCE_FLAG_FORCE_MONO`
    /// is set). The kernels are [`crate::kernels`]' pure functions over the
    /// stored planes.
    fn apply_balance_mono(&mut self, ctx: &SourceCtx<'_>) {
        // C: `mono_output = audio_output_get_channels(obs->audio.audio) == 1`.
        if ctx.output.channels() == 1 {
            return;
        }
        let frames = self.audio_data.frames as usize;
        if self.sample_info.2 == SpeakerLayout::Stereo
            && (self.balance > 0.51 || self.balance < 0.49)
        {
            let mut planes: Vec<&mut [f32]> =
                self.audio_data.planes.iter_mut().map(Vec::as_mut).collect();
            kernels::process_audio_balancing(
                &mut planes,
                frames,
                self.balance,
                BalanceType::SineLaw,
            );
        }
        if self.force_mono {
            let channels = ctx.output.channels();
            let mut planes: Vec<&mut [f32]> =
                self.audio_data.planes.iter_mut().map(Vec::as_mut).collect();
            kernels::downmix_to_mono_planar(&mut planes, channels, frames);
        }
    }

    /// `source_output_audio_data` (R07–R14) + R15/R16 (the buffer writes).
    fn ingest(&mut self, data: &AudioDataStore, ctx: &mut SourceCtx<'_>) {
        let sample_rate = ctx.output.sample_rate;
        let channels = get_audio_channels(ctx.output.speakers) as usize;
        let os_time = ctx.clock_ns;
        let mut in_ts = data.timestamp;
        let mut using_direct_ts = false;

        // R08: 'directly' set timestamps within MAX_TS_VAR.
        if uint64_diff(in_ts, os_time) < MAX_TS_VAR {
            self.timing_adjust = 0;
            self.timing_set = true;
            using_direct_ts = true;
        }

        // R09: the timing rules.
        if !self.timing_set {
            self.timing_set = true;
            self.timing_adjust = os_time.wrapping_sub(in_ts);
        } else if self.next_audio_ts_min != 0 {
            let diff = uint64_diff(self.next_audio_ts_min, in_ts);
            if diff > MAX_TS_VAR && !using_direct_ts {
                // handle_ts_jump: log, re-time, reset the stored data.
                ctx.log.log(
                    crate::mixer::LogLevel::Debug,
                    &format!(
                        "Timestamp for source '{}' jumped by '{}', expected value {}, input value {}",
                        self.name, diff, self.next_audio_ts_min, in_ts
                    ),
                );
                self.timing_set = true;
                self.timing_adjust = os_time.wrapping_sub(in_ts);
                self.reset_audio_data(os_time);
            } else if diff < TS_SMOOTHING_THRESHOLD {
                if self.async_unbuffered && self.async_decoupled {
                    self.timing_adjust = os_time.wrapping_sub(in_ts);
                }
                in_ts = self.next_audio_ts_min;
            } else {
                ctx.log.log(
                    crate::mixer::LogLevel::Debug,
                    &format!(
                        "Audio timestamp for '{}' exceeded TS_SMOOTHING_THRESHOLD, diff={} ns, expected {}, input {}",
                        self.name, diff, self.next_audio_ts_min, in_ts
                    ),
                );
            }
        }

        // R10.
        self.next_audio_ts_min =
            in_ts.wrapping_add(conv_frames_to_time(sample_rate, u64::from(data.frames)));
        in_ts = in_ts.wrapping_add(self.timing_adjust);

        // R11: append-vs-place decision.
        let mut push_back = false;
        if self.next_audio_sys_ts_min == in_ts {
            push_back = true;
        } else if self.next_audio_sys_ts_min != 0 {
            let diff = uint64_diff(self.next_audio_sys_ts_min, in_ts);
            if diff < TS_SMOOTHING_THRESHOLD {
                push_back = true;
            } else if diff > MAX_TS_VAR {
                // A timestamp jump across the sys boundary: re-time from the
                // *unmodified* packet timestamp and re-place.
                self.timing_set = true;
                self.timing_adjust = os_time.wrapping_sub(data.timestamp);
                in_ts = data.timestamp.wrapping_add(self.timing_adjust);
            }
        }

        // R12: sync offset + resampler offset, the sys-min update and the
        // sync-offset-change rule.
        in_ts = in_ts.wrapping_add(self.sync_offset as u64);
        in_ts = in_ts.wrapping_sub(self.resample_offset);
        self.next_audio_sys_ts_min = self.next_audio_ts_min.wrapping_add(self.timing_adjust);
        if self.last_sync_offset != self.sync_offset {
            if self.last_sync_offset != 0 {
                push_back = false;
            }
            self.last_sync_offset = self.sync_offset;
        }

        // R13: store (monitor-only sources keep nothing). Note C passes
        // the **adjusted** `in` (packet ts + timing_adjust + sync_offset -
        // resample_offset) to the buffer writes.
        if self.monitoring_type != 1
        /* OBS_MONITORING_TYPE_MONITOR_ONLY */
        {
            if push_back && self.audio_ts != 0 {
                self.push_back_audio(data, channels);
            } else {
                self.place_audio(data, in_ts, channels, sample_rate);
            }
        }

        // R14: after the buffer write, invoke every registered capture
        // callback (**newest registration first**) with the **unadjusted**
        // stored packet and `muted = source_muted(os_time)` (R22) — even
        // for monitor-only sources. The port's callbacks take the source
        // fields they read (`user_muted`, R51) instead of the source.
        let muted = self.source_muted(os_time);
        let user_muted = self.user_muted;
        for slot in self.audio_capture_callbacks.iter_mut().rev() {
            (slot.callback)(data, muted, user_muted);
        }
    }

    /// R22 `source_muted` (the capture-callback flag): the **user** copies
    /// — `!enabled || user_muted || (ptm_enabled && (user_ptm_pressed ||
    /// os_time < ptm_stop)) || (ptt_enabled && !(user_ptt_pressed ||
    /// os_time < ptt_stop))`, after first updating the push-to-mute/talk
    /// stop times from the pressed flags (the side effect the C has; R21
    /// [`Self::get_source_volume`] is the audio-thread-copy analogue).
    pub fn source_muted(&mut self, os_time: u64) -> bool {
        if self.push_to_mute_enabled && self.user_ptm_pressed {
            self.push_to_mute_stop_time =
                os_time.wrapping_add(self.push_to_mute_delay_ms.wrapping_mul(1_000_000));
        }
        if self.push_to_talk_enabled && self.user_ptt_pressed {
            self.push_to_talk_stop_time =
                os_time.wrapping_add(self.push_to_talk_delay_ms.wrapping_mul(1_000_000));
        }
        let ptm_active = self.user_ptm_pressed || os_time < self.push_to_mute_stop_time;
        let ptt_active = self.user_ptt_pressed || os_time < self.push_to_talk_stop_time;
        !self.enabled
            || self.user_muted
            || (self.push_to_mute_enabled && ptm_active)
            || (self.push_to_talk_enabled && !ptt_active)
    }

    /// The source's `"destroy"` signal (P2-14 structural port of R47/R50:
    /// the fader/volmeter connect a detach handler): fire every destroy
    /// handler in connection order, then drop **all** connections (C: the
    /// source's signal handler + capture-callback list die with the
    /// source). P4-05's object model calls this when the source is
    /// destroyed; no conformance vector destroys a source (the runner has
    /// no command for it).
    pub fn destroy(&mut self) {
        for slot in self.destroy_handlers.iter_mut() {
            (slot.handler)();
        }
        self.destroy_handlers.clear();
        self.volume_handlers.clear();
        self.audio_capture_callbacks.clear();
    }

    /// `reset_audio_data` (R16's reset branch): clear every channel FIFO
    /// (C loops all `MAX_AUDIO_CHANNELS`), `last_input_size = 0`,
    /// `audio_ts = os_time`, `next_audio_sys_ts_min = os_time`.
    fn reset_audio_data(&mut self, os_time: u64) {
        for buf in &mut self.input_buf {
            buf.clear();
        }
        self.last_input_size = 0;
        self.audio_ts = os_time;
        self.next_audio_sys_ts_min = os_time;
    }

    /// R15 *append* (`source_output_audio_push_back`).
    fn push_back_audio(&mut self, data: &AudioDataStore, channels: usize) {
        let size = u64::from(data.frames) * 4;
        // C: `input_buf[0].size + size > MAX_BUF_SIZE` → drop silently.
        if (self.input_buf[0].len() as u64) * 4 + size > MAX_BUF_FRAMES as u64 * 4 {
            return;
        }
        for (ch, buf) in self.input_buf.iter_mut().take(channels).enumerate() {
            let src: &[f32] = data.planes.get(ch).map_or(&[], Vec::as_slice);
            // C: `deque_push_back(&buf, in->data[i], size)` copies exactly
            // `in->frames * sizeof(float)` bytes — a plane longer than the
            // declared frame count is truncated (mirror place_audio's
            // clamp; the harness's gen_fill always produces exact-length
            // planes, so this only matters for a longer plane via the
            // public output_audio API).
            let n = src.len().min(data.frames as usize);
            buf.extend(src[..n].iter().copied());
        }
        self.last_input_size = 0;
    }

    /// R16 *place* (`source_output_audio_place`): reset when the packet is
    /// older than the stored ts, write at the frame offset with a zero-filled
    /// gap, then truncate to exactly `off + frames`. `ts` is the **adjusted**
    /// packet timestamp (R10–R12).
    fn place_audio(&mut self, data: &AudioDataStore, ts: u64, channels: usize, sample_rate: u32) {
        let size_frames = data.frames as usize;
        if self.audio_ts == 0 || ts < self.audio_ts {
            self.reset_audio_data(ts);
        }
        let off = ns_to_audio_frames(sample_rate as usize, ts.wrapping_sub(self.audio_ts));
        // C: `(buf_placement + size) > MAX_BUF_SIZE` (bytes) → drop silently
        // (`last_input_size` unchanged).
        if off.saturating_add(size_frames as u64) > MAX_BUF_FRAMES as u64 {
            return;
        }
        let off = off as usize;
        for (ch, dq) in self.input_buf.iter_mut().take(channels).enumerate() {
            let src: &[f32] = data.planes.get(ch).map_or(&[], Vec::as_slice);
            let n = src.len().min(size_frames);
            // deque_place: upsize (zero-fill the gap) + overwrite; then
            // `deque_pop_back(size - (placement + size))` truncates anything
            // stored after the written region. (VecDeque has no range
            // indexing — the writes go through element indexing.)
            let end = off + n;
            if dq.len() < end {
                dq.resize(end, 0.0);
            }
            for (i, &s) in src[..n].iter().enumerate() {
                dq[off + i] = s;
            }
            dq.truncate(end);
        }
        self.last_input_size = 0;
    }

    // ------------------------------------------------------------- render (R23–R26)

    /// `obs_source_audio_render` (R23–R26): what the mixer receives.
    ///
    /// `size` is the render size in **bytes** (C: `4096` = 1024 floats; the
    /// port compares the FIFO in frames, so `size / 4` frames are required
    /// and peeked). `tick_start` resolves [`TsSpec::TickStart`] (the stub's
    /// `am_tick_start` — the *input* start of the tick being mixed, which
    /// may differ from the working `ts.start` when buffered timestamps are
    /// pending).
    pub fn audio_render(
        &mut self,
        mixers: u32,
        channels: usize,
        sample_rate: u32,
        size: usize,
        tick_start: u64,
        ctx: &mut SourceCtx<'_>,
    ) {
        // R23: no output buffer (a non-audio, non-composite source).
        if self.output_buf.is_none() {
            self.audio_pending = true;
            return;
        }

        // R24: a source with `audio_render`.
        if self.kind.has_audio_render() {
            // C checks `!source->context.data` here; the fake source always
            // has its context data, so the pending branch is unreachable.
            self.custom_audio_render(mixers, channels, sample_rate, tick_start);
            return;
        }

        // R25: a submix source feeds its `audio_mix` output back through the
        // normal ingestion, then continues with R26.
        if self.kind.has_audio_mix() {
            self.audio_submix(channels, sample_rate, tick_start, ctx);
        }

        if self.audio_ts == 0 {
            self.audio_pending = true;
            return;
        }

        self.process_audio_source_tick(mixers, channels, sample_rate, size);
    }

    /// `custom_audio_render` (R24 + the Q-7 stale-mix behaviour).
    fn custom_audio_render(
        &mut self,
        mixers: u32,
        channels: usize,
        sample_rate: u32,
        tick_start: u64,
    ) {
        // Zero the mixes the source belongs to *and* that are rendered.
        for mix in 0..MAX_AUDIO_MIXES {
            let bit = 1u32 << mix;
            if self.audio_mixers & mixers & bit != 0 {
                self.zero_output_planes(mix, channels);
            }
        }

        // The scripted `audio_render` callback (the stub's `am_render`):
        // add `value * (ch + 1)` to every frame of the rendered mixes.
        let ok = self.render.ok;
        let ts = match self.render.ts {
            TsSpec::TickStart => tick_start,
            TsSpec::Fixed(v) => v,
        };
        if ok {
            for mix in 0..MAX_AUDIO_MIXES {
                if mixers & (1u32 << mix) == 0 {
                    continue;
                }
                for ch in 0..channels {
                    let v = self.render.value * (ch as f32 + 1.0);
                    let plane = self.output_plane_mut(mix, ch);
                    for s in plane.iter_mut() {
                        *s += v;
                    }
                }
            }
        }

        self.audio_ts = if ok { ts } else { 0 };
        self.audio_pending = !ok;

        if !ok || self.audio_ts == 0 || mixers == 0 {
            return;
        }

        // Zero the mixes that are rendered but the source does not belong to.
        for mix in 0..MAX_AUDIO_MIXES {
            let bit = 1u32 << mix;
            if mixers & bit != 0 && self.audio_mixers & bit == 0 {
                self.zero_output_planes(mix, channels);
            }
        }
        // Mixes not in `mixers` are untouched (Q-7).

        // R28 (the volume application — the buffer arithmetic is the P2-16
        // kernel, crate::kernels).
        self.apply_audio_volume(mixers, channels, sample_rate);
    }

    /// `audio_submix` (R25): call the scripted `audio_mix` into the zeroed
    /// scratch buffer and feed the result back through the ingestion as a
    /// float-planar packet at `R`, speakers = `channels`, 1024 frames, the
    /// reported timestamp.
    fn audio_submix(
        &mut self,
        channels: usize,
        sample_rate: u32,
        tick_start: u64,
        ctx: &mut SourceCtx<'_>,
    ) {
        let ok = self.render.ok;
        let ts = match self.render.ts {
            TsSpec::TickStart => tick_start,
            TsSpec::Fixed(v) => v,
        };
        // The scratch (`audio_mix_buf`) is zeroed before the call; the
        // scripted callback assigns `value * (ch + 1)`.
        if let Some(buf) = self.mix_buf.as_mut() {
            for ch in 0..channels {
                let start = ch * AUDIO_OUTPUT_FRAMES;
                let plane = &mut buf[start..start + AUDIO_OUTPUT_FRAMES];
                if ok {
                    let v = self.render.value * (ch as f32 + 1.0);
                    for s in plane.iter_mut() {
                        *s = v;
                    }
                } else {
                    plane.fill(0.0);
                }
            }
        }
        if !ok {
            return;
        }

        let planes: Vec<Vec<f32>> = self
            .mix_buf
            .as_ref()
            .map(|buf| {
                (0..channels)
                    .map(|ch| {
                        buf[ch * AUDIO_OUTPUT_FRAMES..(ch + 1) * AUDIO_OUTPUT_FRAMES].to_vec()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let speakers = SpeakerLayout::try_from(channels as i32).unwrap_or(SpeakerLayout::Unknown);
        let pkt = AudioPacket {
            samples_per_sec: sample_rate,
            format: AudioFormat::FloatPlanar,
            speakers,
            frames: AUDIO_OUTPUT_FRAMES as u32,
            timestamp: ts,
            planes,
        };
        self.output_audio(&pkt, ctx);
    }

    /// `process_audio_source_tick` (R26): peek 1024 frames of the FIFO into
    /// `output_buf[0]`, replicate into the other mixes per the masks (the
    /// submix variant fills mix 1 from bit 0 only), apply the volume (R28),
    /// clear `audio_pending`.
    fn process_audio_source_tick(
        &mut self,
        mixers: u32,
        channels: usize,
        sample_rate: u32,
        size: usize,
    ) {
        let audio_submix = self.kind.is_submix();
        let frames = size / 4; // C compares/copies `size` bytes.

        if self.input_buf[0].len() < frames {
            self.audio_pending = true;
            return;
        }

        // Non-destructive peek of the first `frames` samples of each channel
        // (C: `deque_peek_front` into `audio_output_buf[0][ch]`). The two
        // fields are borrowed directly (disjoint) — no `&mut self` method
        // call may overlap the input-FIFO borrow.
        for ch in 0..channels {
            let dq = &self.input_buf[ch];
            let Some(buf) = self.output_buf.as_mut() else {
                self.audio_pending = true;
                return;
            };
            let plane = &mut buf[ch * AUDIO_OUTPUT_FRAMES..(ch + 1) * AUDIO_OUTPUT_FRAMES];
            for (i, &s) in dq.iter().take(frames).enumerate() {
                plane[i] = s;
            }
        }

        // R26: the mixer-mask replication/clearing — the P2-16 kernel
        // (mix >= 1: clear on a mask miss, else copy plane-by-plane from
        // mix 0; the submix variant forces mix 1 from bit 0 and stops
        // after it; then — non-submix only — mix 0 itself is cleared
        // unless both masks select it).
        if let Some(buf) = self.output_buf.as_mut() {
            kernels::clear_or_replicate_mixes(
                buf,
                frames,
                channels,
                self.audio_mixers,
                mixers,
                audio_submix,
            );
        }

        if audio_submix {
            self.audio_pending = false;
            return;
        }

        // R28 — the volume application (the Q-1 action flush happens here).
        self.apply_audio_volume(mixers, channels, sample_rate);
        self.audio_pending = false;
    }

    // ------------------------------------------------------------- volume / actions

    /// R21 `get_source_volume` (the audio-thread copy at `os_time` = the
    /// source's `audio_ts`): updates the push-to-mute/talk stop times from
    /// the pressed flags, then mutes on `!enabled || muted || (ptm &&
    /// active) || (ptt && !active)`; `0` when muted or `|volume| <= 1e-4`,
    /// `1` when `|volume - 1| <= 1e-4`, else `volume`.
    pub fn get_source_volume(&mut self, os_time: u64) -> f32 {
        if self.push_to_mute_enabled && self.ptm_pressed {
            self.push_to_mute_stop_time =
                os_time.wrapping_add(self.push_to_mute_delay_ms.wrapping_mul(1_000_000));
        }
        if self.push_to_talk_enabled && self.ptt_pressed {
            self.push_to_talk_stop_time =
                os_time.wrapping_add(self.push_to_talk_delay_ms.wrapping_mul(1_000_000));
        }
        let ptm_active = self.ptm_pressed || os_time < self.push_to_mute_stop_time;
        let ptt_active = self.ptt_pressed || os_time < self.push_to_talk_stop_time;
        let muted = !self.enabled
            || self.muted
            || (self.push_to_mute_enabled && ptm_active)
            || (self.push_to_talk_enabled && !ptt_active);

        if muted || close_float(self.volume, 0.0, 0.0001) {
            0.0
        } else if close_float(self.volume, 1.0, 0.0001) {
            1.0
        } else {
            self.volume
        }
    }

    /// R28 `apply_audio_volume`: run the queued actions when the first one
    /// lands inside the tick (R29), else apply the scalar volume — the
    /// buffer arithmetic (the `vol == 1.0` early return, the **entire**
    /// output-buffer zeroing on `0`/no mixers, the masked-mix gain) is the
    /// P2-16 kernel [`kernels::apply_audio_volume`] (consolidated — one
    /// copy of the arithmetic).
    pub fn apply_audio_volume(&mut self, mixers: u32, channels: usize, sample_rate: u32) {
        let actions_pending = !self.audio_actions.is_empty();
        if actions_pending {
            let first_ts = self.audio_actions[0].timestamp();
            let duration = conv_frames_to_time(sample_rate, AUDIO_OUTPUT_FRAMES as u64);
            if first_ts < self.audio_ts.wrapping_add(duration) {
                self.apply_audio_actions(channels, sample_rate);
                return;
            }
        }

        let vol = self.get_source_volume(self.audio_ts);
        if let Some(buf) = self.output_buf.as_mut() {
            kernels::apply_audio_volume(buf, self.audio_mixers, mixers, channels, vol);
        }
    }

    /// R29 `apply_audio_actions`: drain the queue while the action's frame
    /// lands inside the 1024-frame tick, building the per-frame volume ramp
    /// (`vol_data`), applying each action (R20) at its frame, and
    /// multiplying **every** mix in `audio_mixers` (the `mixers` argument is
    /// NOT consulted) by the ramp.
    fn apply_audio_actions(&mut self, channels: usize, sample_rate: u32) {
        let mut vol_data = [0.0f32; AUDIO_OUTPUT_FRAMES];
        let mut cur_vol = self.get_source_volume(self.audio_ts);
        let mut frame_num = 0usize;

        // C: `for (i = 0; i < num; i++) { ... da_erase(array, i--); ... }`
        // — the erase plus `i--`/`i++` means every iteration inspects the
        // head of the (shrinking) queue.
        while !self.audio_actions.is_empty() {
            let action = self.audio_actions[0];
            let mut timestamp = action.timestamp();
            if timestamp < self.audio_ts {
                timestamp = self.audio_ts;
            }
            let new_frame_num =
                conv_time_to_frames(sample_rate, timestamp.wrapping_sub(self.audio_ts));
            if new_frame_num >= AUDIO_OUTPUT_FRAMES {
                break;
            }
            self.audio_actions.pop_front();
            self.apply_audio_action(&action);
            if new_frame_num > frame_num {
                while frame_num < new_frame_num {
                    vol_data[frame_num] = cur_vol;
                    frame_num += 1;
                }
            }
            cur_vol = self.get_source_volume(timestamp);
        }

        while frame_num < AUDIO_OUTPUT_FRAMES {
            vol_data[frame_num] = cur_vol;
            frame_num += 1;
        }

        if let Some(buf) = self.output_buf.as_mut() {
            for mix in 0..MAX_AUDIO_MIXES {
                if self.audio_mixers & (1u32 << mix) != 0 {
                    let start = mix * MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES;
                    kernels::multiply_vol_data(&mut buf[start..], channels, &vol_data);
                }
            }
        }
    }

    /// R20 `apply_audio_action`.
    fn apply_audio_action(&mut self, action: &AudioAction) {
        match *action {
            AudioAction::Vol { vol, .. } => self.volume = vol,
            AudioAction::Mute { set, .. } => self.muted = set,
            AudioAction::Ptt { set, .. } => self.ptt_pressed = set,
            AudioAction::Ptm { set, .. } => self.ptm_pressed = set,
        }
    }

    // ------------------------------------------------------------- setters (R17–R19)

    /// R17 `obs_source_set_volume`: the `"volume"` signal fires first —
    /// the connected handlers (the fader/volmeter `"volume"` handlers, the
    /// runner's `sig_halve`) run in **connection order** and may rewrite
    /// the calldata volume (Q-3: the rewrite reaches `user_volume` and the
    /// handlers that run *after* the rewriter, **not** the queued action —
    /// the action keeps the original value).
    pub fn set_volume(&mut self, vol: f32, clock_ns: u64) {
        let mut cur = vol;
        for slot in self.volume_handlers.iter_mut() {
            cur = (slot.handler)(cur);
        }
        self.audio_actions.push_back(AudioAction::Vol {
            timestamp: clock_ns,
            vol,
        });
        self.user_volume = cur;
    }

    /// R18 `obs_source_set_muted` (no signal).
    pub fn set_muted(&mut self, muted: bool, clock_ns: u64) {
        self.user_muted = muted;
        self.audio_actions.push_back(AudioAction::Mute {
            timestamp: clock_ns,
            set: muted,
        });
    }

    /// R18 `obs_source_set_balance_value` (no signal).
    pub fn set_balance_value(&mut self, balance: f32) {
        self.balance = balance;
    }

    /// R18 `obs_source_set_sync_offset` (no signal).
    pub fn set_sync_offset(&mut self, offset: i64) {
        self.sync_offset = offset;
    }

    /// R18 `obs_source_set_audio_mixers`: early-return when the value is
    /// equal or the source lacks the AUDIO flag (every fake kind has it).
    pub fn set_audio_mixers(&mut self, mixers: u32) {
        if self.audio_mixers == mixers || !self.kind.has_audio_flag() {
            return;
        }
        self.audio_mixers = mixers;
    }

    /// R19 hotkey press (C: the `libobs.push-to-mute` hotkey callback
    /// `obs_source_hotkey_push_to_mute` — the state + action-queue part;
    /// the signals are deferred — P4-05/38). The runner's `hotkey` command
    /// (the press path) stays unimplemented; the harness's `set ptm` maps
    /// to [`Self::enable_push_to_mute`] (the C runner's `set_prop`).
    pub fn hotkey_push_to_mute(&mut self, pressed: bool, clock_ns: u64) {
        self.user_ptm_pressed = pressed;
        self.audio_actions.push_back(AudioAction::Ptm {
            timestamp: clock_ns,
            set: pressed,
        });
    }

    /// R19 push-to-talk hotkey press (as [`Self::hotkey_push_to_mute`];
    /// C: `obs_source_hotkey_push_to_talk`).
    pub fn hotkey_push_to_talk(&mut self, pressed: bool, clock_ns: u64) {
        self.user_ptt_pressed = pressed;
        self.audio_actions.push_back(AudioAction::Ptt {
            timestamp: clock_ns,
            set: pressed,
        });
    }

    /// `obs_source_enable_push_to_mute`: set the enable flag + the
    /// changed-only INFO log (C logs when the source carries the AUDIO
    /// flag — every fake kind does — and the value changed; the
    /// `push_to_mute_changed` signal is deferred — P4-05). This is
    /// what the runner's `set <src> ptm <v>` maps to (not the hotkey
    /// press — that is the unimplemented `hotkey` command).
    pub fn enable_push_to_mute(&mut self, enabled: bool, ctx: &mut SourceCtx<'_>) {
        let changed = self.push_to_mute_enabled != enabled;
        if self.kind.has_audio_flag() && changed {
            ctx.log.log(
                crate::mixer::LogLevel::Info,
                &format!(
                    "source '{}' {} push-to-mute",
                    self.name,
                    if enabled { "enabled" } else { "disabled" }
                ),
            );
        }
        self.push_to_mute_enabled = enabled;
    }

    /// `obs_source_enable_push_to_talk` (as [`Self::enable_push_to_mute`]).
    pub fn enable_push_to_talk(&mut self, enabled: bool, ctx: &mut SourceCtx<'_>) {
        let changed = self.push_to_talk_enabled != enabled;
        if self.kind.has_audio_flag() && changed {
            ctx.log.log(
                crate::mixer::LogLevel::Info,
                &format!(
                    "source '{}' {} push-to-talk",
                    self.name,
                    if enabled { "enabled" } else { "disabled" }
                ),
            );
        }
        self.push_to_talk_enabled = enabled;
    }

    /// R27 `obs_source_audio_pending`: `true` for removed sources and for
    /// sources that are neither composite nor audio; otherwise the stored
    /// `audio_pending`. (The fake sources are all valid.)
    #[must_use]
    pub fn audio_pending_public(&self) -> bool {
        if self.removed {
            return true;
        }
        if !self.kind.is_composite() && !self.kind.has_audio_flag() {
            return true;
        }
        self.audio_pending
    }
}

/// C `get_audio_planes(format, speakers)` (audio-io.h): planar → channels,
/// interleaved → 1, unknown → 0.
#[must_use]
fn get_audio_planes_count(format: AudioFormat, speakers: SpeakerLayout) -> usize {
    let channels = get_audio_channels(speakers) as usize;
    if is_audio_planar(format) { channels } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NullLog;
    impl LogSink for NullLog {
        fn log(&mut self, _level: crate::mixer::LogLevel, _msg: &str) {}
    }

    fn out48() -> OutputInfo {
        OutputInfo {
            sample_rate: 48_000,
            format: AudioFormat::FloatPlanar,
            speakers: SpeakerLayout::Stereo,
        }
    }

    fn ctx<'a>(out: &'a OutputInfo, log: &'a mut dyn LogSink) -> SourceCtx<'a> {
        SourceCtx {
            output: *out,
            clock_ns: 1_000_000_000,
            log,
        }
    }

    /// R16 *place* then R15 *append* on a fixed clock: the 10_basic_mix
    /// ingestion shape (3072 frames at `audio_ts = 1e9`).
    #[test]
    fn ingest_place_then_append() {
        let mut log = NullLog;
        let out = out48();
        let mut src = Source::new("a", SourceKind::Input);
        let packet = |ts: u64| AudioPacket {
            samples_per_sec: 48_000,
            format: AudioFormat::FloatPlanar,
            speakers: SpeakerLayout::Stereo,
            frames: 1024,
            timestamp: ts,
            planes: vec![vec![0.25; 1024]; 2],
        };
        src.output_audio(&packet(1_000_000_000), &mut ctx(&out, &mut log));
        assert_eq!(src.audio_ts, 1_000_000_000);
        assert_eq!(src.input_frames(), 1024);
        assert!(src.timing_set);
        assert_eq!(src.timing_adjust, 0);
        assert_eq!(src.next_audio_ts_min, 1_021_333_333);
        src.output_audio(&packet(1_021_333_333), &mut ctx(&out, &mut log));
        src.output_audio(&packet(1_042_666_666), &mut ctx(&out, &mut log));
        assert_eq!(src.input_frames(), 3072);
        assert_eq!(src.audio_ts, 1_000_000_000);
        assert_eq!(src.next_audio_ts_min, 1_063_999_999);
    }

    /// R21 `get_source_volume`: the mute/1e-4 dead bands.
    #[test]
    fn get_source_volume_bands() {
        let mut src = Source::new("a", SourceKind::Input);
        assert_eq!(src.get_source_volume(0), 1.0);
        src.volume = 0.99995; // |v - 1| <= 1e-4 → 1.0
        assert_eq!(src.get_source_volume(0), 1.0);
        src.volume = 0.5;
        assert_eq!(src.get_source_volume(0), 0.5);
        src.volume = 0.0;
        assert_eq!(src.get_source_volume(0), 0.0);
        src.volume = 0.5;
        src.muted = true;
        assert_eq!(src.get_source_volume(0), 0.0);
        src.muted = false;
        src.enabled = false;
        assert_eq!(src.get_source_volume(0), 0.0);
    }

    /// Q-1 machinery: a queued MUTE action updates the audio-thread `muted`
    /// copy only when R29 runs (i.e. inside a render), and the ramp zeroes
    /// the output from the action's frame on.
    #[test]
    fn mute_action_applies_at_frame() {
        let mut src = Source::new("a", SourceKind::Input);
        src.output_buf = Some(vec![
            1.0;
            MAX_AUDIO_MIXES
                * MAX_AUDIO_CHANNELS
                * AUDIO_OUTPUT_FRAMES
        ]);
        src.audio_ts = 1_000_000_000;
        // The action lands 10 ms into the tick → frame 480 (17_volume_actions).
        src.set_muted(true, 1_010_000_000);
        assert!(!src.muted); // not applied yet (Q-1)
        src.apply_audio_volume(1, 2, 48_000);
        assert!(src.muted); // applied during the "render"
        assert!(src.audio_actions.is_empty());
        for ch in 0..2 {
            let plane = src.output_plane(0, ch).unwrap();
            for (i, &s) in plane.iter().enumerate() {
                assert_eq!(s, if i < 480 { 1.0 } else { 0.0 }, "frame {i} ch {ch}");
            }
        }
    }

    /// R39's drop arithmetic guard rails: the mul_div operands are not
    /// swappable (`drop` uses (rate, 1e9), the ts advance uses (1e9, rate)).
    #[test]
    fn drop_arithmetic_direction() {
        // 18_ignore_audio_no_ts: audio_ts=1, start=1e9, 2048 frames.
        let drop = util_mul_div64(1_000_000_000 - 1 - 1, 48_000, 1_000_000_000) + 1;
        assert_eq!(drop, 48_000); // clamped to 2048 by the caller
        let advance = util_mul_div64(2048, 1_000_000_000, 48_000);
        assert_eq!(advance, 42_666_666);
        assert_eq!(1 + advance, 42_666_667); // the vector's lag base
    }
}
