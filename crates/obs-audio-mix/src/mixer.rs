//! The mixing callback (P2-13): `audio_callback` from
//! `libobs/obs-audio.c` (721 lines), the function the audio thread invokes
//! once per 1024-frame tick. Spec S-032 §5.6 R30–R44 (+ §6.1 the buffering
//! algorithms, §8 the Q-1/Q-2/Q-8 pitfalls and D-3).
//!
//! Reference (read-only pin, OBS 33.0.1): `libobs/obs-audio.c` —
//! `push_audio_tree`/`push_audio_tree2` (R31), `mix_audio` (R40),
//! `ignore_audio` (R39), `discard_if_stopped`/`discard_audio`
//! (R41–R43), `audio_buffering_maxed`/`set_fixed_audio_buffering`/
//! `add_audio_buffering` (R35/R36, §6.1), `audio_buffer_insufficient`/
//! `find_min_ts`/`mark_invalid_sources`/`calc_min_ts` (R34/R38),
//! `should_silence_monitored_source`/`clear_audio_output_buf` (R37),
//! `execute_audio_tasks` (R44) and `audio_callback` itself.
//!
//! # Shape of the port
//!
//! C reaches into `obs_source_t` through pointers under five mutexes
//! (spec §7). Phase 2 ports the **algorithm**: [`AudioMixer`] owns the fake
//! sources ([`crate::source::Source`]) by index ([`SourceId`]), the scene
//! graph (the video mixes' views) and the callback state; the vectors are
//! single-threaded (spec §7: "the mixing algorithm is a function of the call
//! sequence and the fake clock only"), so there are no locks here — the C
//! lock scopes are preserved as *critical sections* in the code order
//! (render-order build → render → min-ts → buffering → mix → discard →
//! finish) and Phase 4 (P4-05) re-imposes the real lock discipline around
//! these same steps.
//!
//! The per-tick entry point is [`AudioMixer::tick`] (C `audio_callback`):
//!
//! 1. **R30** — clear `render_order`/`root_nodes`; push `(start, end)` to
//!    the BACK of `buffered_timestamps`, read the FRONT into `ts` (an entry
//!    pushed to the front by buffering is therefore processed first — the
//!    20/21/22 vectors' delayed `out_ts`), `min_ts = ts.start`.
//! 2. **R31/R32** — build the render order: per video mix with a view, per
//!    source channel (skip empty / inactive / removed): `mix_audio` mixes
//!    append the source to `root_nodes`; `enum_active_tree(source, add2)`
//!    (the fake sources enumerate their direct children — the conformance
//!    stub's one-level `am_enum_children`; the real scene's post-order
//!    recursion lands with P4-05); then `add1(source)`. Afterwards the
//!    audio-source list (newest first) gives every non-removed source an
//!    `add1` (audio sources in no view are rendered, never roots).
//!    `add2` tags an already-listed **individual** audio source as
//!    `audio_is_duplicated` and appends it to `root_nodes` again — Q-2: a
//!    root listed twice is mixed twice (`19_double_root`).
//! 3. **R33** — per source in render order: `obs_source_audio_render`
//!    ([`crate::source::Source::audio_render`], R23–R26); then
//!    `should_silence_monitored_source` (R37) + `clear_audio_output_buf`;
//!    then, when the buffering is **maxed** (R36, equality) and the source
//!    is behind (`audio_ts != 0 && audio_ts < ts.start`): an `audio_render`
//!    source is logged and marked pending; otherwise `ignore_audio` (R39)
//!    runs and a recovered source is re-rendered.
//!    Q-1 lives here: the monitoring-silence `muted` is the dup source's
//!    **audio-thread copy**, which R29 updates only when *that* source is
//!    rendered — a source rendered before it sees the old state for one
//!    tick (`37_monitoring`).
//! 4. **R34** — `calc_min_ts`: `find_min_ts` (the minimum `audio_ts` of the
//!    non-pending, timestamped sources) + `mark_invalid_sources`
//!    (`audio_buffer_insufficient`, R38 — Q-8: it marks sources pending as
//!    a side effect of the min-timestamp calculation,
//!    `20_buffering_dynamic`); re-run `find_min_ts` when anything was
//!    marked.
//! 5. **R35** — buffering: fixed mode → `set_fixed_audio_buffering` (when
//!    not maxed); else `min_ts < ts.start` → `add_audio_buffering` (§6.1 —
//!    D-3: `ticks == 0` leaves `ts` unchanged instead of C's uninitialised
//!    copy; unreachable through the vectors).
//! 6. **R40** — mix: while `buffering_wait_ticks == 0`, per root node in
//!    order: skip pending; `mix_audio` sums `output_buf` into **all six
//!    mixes** (the `mixers` argument is not consulted here) with the
//!    `start_point` offset of R40.
//! 7. **R41** — discard: per source of the audio-source list (newest
//!    first), `discard_audio` (R42) with `discard_if_stopped` (R43, the
//!    "pending stop trick" of `23_discard_stopped`).
//! 8. **R44** — pop the FRONT entry; `out_ts = ts.start`; while
//!    `buffering_wait_ticks > 0` decrement and return `false` (queued tasks
//!    do not run — `24_tasks`); else run all queued tasks (FIFO order) and
//!    return `true`.
//!
//! # Seams
//!
//! **Log sink** ([`LogSink`]): every `blog()` of the ported paths goes
//! through it with the exact C format text (the conformance harness renders
//! `log <level> <message>` lines, newlines inside a message becoming spaces
//! — `test/conformance/gen/harness.h`). The `DEBUG_AUDIO` /
//! `DEBUG_LAGGED_AUDIO` compile-time-disabled lines of C are not ported
//! (they do not exist in the reference build the vectors were generated
//! with).
//!
//! **Tasks** (R44): `Box<dyn FnOnce()>` closures (C: `(task, param)` pairs
//! run with the task mutex released — single-threaded here, the closure
//! simply runs; `24_tasks` pins the ordering).
//!
//! **Clock**: the fake `os_gettime_ns` lives on the mixer
//! ([`AudioMixer::set_clock_ns`]) because the ingestion side (R08–R12) and
//! the action queueing (R17–R19) read it; P4-05 replaces it with the
//! shared `Clock` seam (P2-10.1).
//!
//! Deviations (typed, documented): source references become indices (C holds
//! `obs_source_get_ref` references only for the duration of the call — spec
//! §9 suggests `Arc<Source>`; the phase-2 fake owns the sources, the
//! observable behaviour is identical); `render_order` entries carry no
//! reference bookkeeping to release at R44.
//!
//! Matrix: `docs/tests/obs-audio-mix-mixer.md`.

use std::collections::VecDeque;

use obs_media_io::audio::{ZeroSampleRate, audio_frames_to_ns, ns_to_audio_frames, util_mul_div64};
use obs_media_io::enums::{
    AUDIO_OUTPUT_FRAMES, MAX_AUDIO_CHANNELS, MAX_AUDIO_MIXES, SpeakerLayout,
};

use crate::source::{MAX_AUDIO_FRAMES, Source, SourceCtx, SourceKind, close_float};

/// A source handle: the index into [`AudioMixer::sources`] (C: an
/// `obs_source_t *`).
pub type SourceId = usize;

/// C `struct ts_info` (`obs-audio.c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TsInfo {
    /// `start`.
    pub start: u64,
    /// `end`.
    pub end: u64,
}

/// The log levels of the ported `blog()` calls (the conformance harness
/// renders them as `error`/`warning`/`info`/`debug`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// `LOG_ERROR`.
    Error,
    /// `LOG_WARNING`.
    Warning,
    /// `LOG_INFO`.
    Info,
    /// `LOG_DEBUG`.
    Debug,
}

/// The `blog()` seam: every message the mixer logs goes through it (the C
/// reference logs to the global handler; the harness renders `log <level>
/// <message>`).
pub trait LogSink {
    /// Log `msg` at `level` (the message text is the exact C format string
    /// result, including any trailing newline C embeds).
    fn log(&mut self, level: LogLevel, msg: &str);
}

/// The audio output geometry the callback reads (R30: "R, C are read from
/// the audio output"; the ingestion side also compares the format — R02).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputInfo {
    /// `samples_per_sec` (R).
    pub sample_rate: u32,
    /// `format` (the fake core is always float planar).
    pub format: obs_media_io::enums::AudioFormat,
    /// `speakers` (C = `get_audio_channels(speakers)`).
    pub speakers: SpeakerLayout,
}

impl OutputInfo {
    /// C `audio_output_get_channels`.
    #[must_use]
    pub fn channels(&self) -> usize {
        obs_media_io::audio::get_audio_channels(self.speakers) as usize
    }
}

/// One mix of the output: `MAX_AUDIO_CHANNELS` consecutive channel planes of
/// 1024 floats — C's `struct audio_output_data` points its planes into one
/// contiguous `MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES` array (the mixes
/// table of `audio-io.c`).
pub type MixPlanes = [f32; MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES];

/// The six mixes handed to the callback (C: `struct audio_output_data
/// *mixes`, pre-zeroed by the caller).
pub type MixBuffers = [MixPlanes; MAX_AUDIO_MIXES];

/// A queued audio task (R44; C: `struct obs_task_info { task, param }`).
pub type Task = Box<dyn FnOnce()>;

/// The result of [`AudioMixer::tick`] (C: the return value + `*out_ts`).
#[derive(Debug, Clone, Copy)]
pub struct TickOutcome {
    /// `false` while buffering (queued tasks do not run).
    pub ret: bool,
    /// `out_ts` = the working `ts.start` after the front entry is popped.
    pub out_ts: u64,
}

/// Construction options: the output geometry + the buffering configuration
/// (`am_core_reset` + the `init` command's `max_buffering_ticks` /
/// `fixed_buffer` arguments; C defaults: 45 ticks, dynamic).
#[derive(Debug, Clone, Copy)]
pub struct MixerOptions {
    /// The audio output geometry (R/C/format/speakers).
    pub output: OutputInfo,
    /// `max_buffering_ticks` (default 45).
    pub max_buffering_ticks: i32,
    /// `fixed_buffer`.
    pub fixed_buffer: bool,
}

impl Default for MixerOptions {
    fn default() -> Self {
        Self {
            output: OutputInfo {
                sample_rate: 48_000,
                format: obs_media_io::enums::AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
            },
            max_buffering_ticks: 45,
            fixed_buffer: false,
        }
    }
}

/// C `MAX_CHANNELS` — the source channels of a view (`obs-video.h`; spec
/// S-032 §2).
pub const MAX_VIEW_CHANNELS: usize = 64;

/// One video mix: the view's 64 source channels + the `mix_audio` flag
/// (C: `obs->video.mixes.array[j]` = `{view, mix_audio}`; the fake core
/// creates the view together with the mix — `am_add_video_mix`).
#[derive(Debug)]
pub struct VideoMix {
    /// The view's source channels (empty slot = `None`).
    pub channels: Vec<Option<SourceId>>,
    /// `mix_audio`: top-level channel sources become `root_nodes`.
    pub mix_audio: bool,
}

impl VideoMix {
    fn new() -> Self {
        Self {
            channels: vec![None; MAX_VIEW_CHANNELS],
            mix_audio: false,
        }
    }
}

/// The mixing callback (P2-13). Owns the fake sources, the scene graph and
/// the callback state; [`AudioMixer::tick`] is one 1024-frame tick.
pub struct AudioMixer {
    output: OutputInfo,
    channels: usize,
    /// The fake `os_gettime_ns`.
    clock_ns: u64,
    /// All sources (C: `obs->data.sources`); the audio-source list holds
    /// indices into it.
    pub sources: Vec<Source>,
    /// The audio-source list, **newest first** (C: `first_audio_source`
    /// singly-linked list, inserted at the head).
    audio_sources: Vec<SourceId>,
    /// The video mixes (C: `obs->video.mixes`).
    video_mixes: Vec<VideoMix>,
    // ------------------------------------------------------------- callback state (§3.1 A)
    /// `render_order` (rebuilt every tick; C holds references for the
    /// duration of the call — the port holds indices).
    render_order: Vec<SourceId>,
    /// `root_nodes` (may list a source twice — Q-2).
    root_nodes: Vec<SourceId>,
    /// `buffered_ts`.
    buffered_ts: u64,
    /// `buffered_timestamps` (C: a deque of `ts_info`).
    buffered_timestamps: VecDeque<TsInfo>,
    /// `buffering_wait_ticks`.
    buffering_wait_ticks: u64,
    /// `total_buffering_ticks` (C: `int`).
    total_buffering_ticks: i32,
    /// `max_buffering_ticks` (C: `int`).
    max_buffering_ticks: i32,
    /// `fixed_buffer`.
    fixed_buffer: bool,
    /// `tasks` (R44).
    tasks: VecDeque<Task>,
    /// `monitoring_duplicating_source` (R37; the audio-output-capture
    /// source whose render-time mute state silences monitored sources).
    monitoring_duplicating_source: Option<SourceId>,
}

impl std::fmt::Debug for AudioMixer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The task closures are not Debug (C: bare function pointers).
        f.debug_struct("AudioMixer")
            .field("output", &self.output)
            .field("channels", &self.channels)
            .field("clock_ns", &self.clock_ns)
            .field("sources", &self.sources)
            .field("audio_sources", &self.audio_sources)
            .field("video_mixes", &self.video_mixes)
            .field("render_order", &self.render_order)
            .field("root_nodes", &self.root_nodes)
            .field("buffered_ts", &self.buffered_ts)
            .field("buffered_timestamps", &self.buffered_timestamps)
            .field("buffering_wait_ticks", &self.buffering_wait_ticks)
            .field("total_buffering_ticks", &self.total_buffering_ticks)
            .field("max_buffering_ticks", &self.max_buffering_ticks)
            .field("fixed_buffer", &self.fixed_buffer)
            .field("tasks_len", &self.tasks.len())
            .field(
                "monitoring_duplicating_source",
                &self.monitoring_duplicating_source,
            )
            .finish()
    }
}

impl AudioMixer {
    /// Build the callback state. `output.sample_rate == 0` is rejected:
    /// C would SIGFPE in the unguarded `audio_frames_to_ns` (the typed
    /// deviation of S-013 D-3; no vector uses rate 0).
    ///
    /// # Errors
    /// [`ZeroSampleRate`] when `options.output.sample_rate == 0`.
    pub fn new(options: &MixerOptions) -> Result<Self, ZeroSampleRate> {
        if options.output.sample_rate == 0 {
            return Err(ZeroSampleRate);
        }
        Ok(Self {
            output: options.output,
            channels: options.output.channels(),
            clock_ns: 0,
            sources: Vec::new(),
            audio_sources: Vec::new(),
            video_mixes: Vec::new(),
            render_order: Vec::new(),
            root_nodes: Vec::new(),
            buffered_ts: 0,
            buffered_timestamps: VecDeque::new(),
            buffering_wait_ticks: 0,
            total_buffering_ticks: 0,
            max_buffering_ticks: options.max_buffering_ticks,
            fixed_buffer: options.fixed_buffer,
            tasks: VecDeque::new(),
            monitoring_duplicating_source: None,
        })
    }

    // ------------------------------------------------------------- scene/source graph

    /// Add a source (C: `obs_source_create` + `obs_source_init_finalize` —
    /// every AUDIO-flag source joins the audio-source list at the HEAD, so
    /// iteration is newest first).
    pub fn add_source(&mut self, name: &str, kind: SourceKind) -> SourceId {
        let id = self.sources.len();
        self.sources.push(Source::new(name, kind));
        self.audio_sources.insert(0, id);
        id
    }

    /// The source (read).
    #[must_use]
    pub fn source(&self, id: SourceId) -> &Source {
        &self.sources[id]
    }

    /// The source (mutable).
    pub fn source_mut(&mut self, id: SourceId) -> &mut Source {
        &mut self.sources[id]
    }

    /// Add a video mix (C: `am_add_video_mix`); returns its index.
    pub fn add_video_mix(&mut self, mix_audio: bool) -> usize {
        let mut mix = VideoMix::new();
        mix.mix_audio = mix_audio;
        self.video_mixes.push(mix);
        self.video_mixes.len() - 1
    }

    /// Set a view's source channel (C: `am_set_channel`; `None` clears the
    /// slot — the runner's `-` source).
    ///
    /// # Panics
    /// Panics when `mix` is not a video-mix index or `channel >= 64` (a
    /// script error, not a reachable C state).
    pub fn set_channel_option(&mut self, mix: usize, channel: u32, source: Option<SourceId>) {
        assert!(
            mix < self.video_mixes.len(),
            "video mix {mix} does not exist"
        );
        assert!(
            (channel as usize) < MAX_VIEW_CHANNELS,
            "source channel {channel} >= {MAX_VIEW_CHANNELS}"
        );
        if let Some(id) = source {
            assert!(id < self.sources.len(), "source {id} does not exist");
        }
        self.video_mixes[mix].channels[channel as usize] = source;
    }

    /// Set a view's source channel (C: `am_set_channel`).
    ///
    /// # Panics
    /// Panics when `mix` is not a video-mix index, `channel >= 64` or
    /// `source` is not a source index.
    pub fn set_channel(&mut self, mix: usize, channel: u32, source: SourceId) {
        self.set_channel_option(mix, channel, Some(source));
    }

    /// Set `monitoring_duplicating_source` (R37; the harness `dup_source`
    /// command).
    pub fn set_monitoring_duplicating_source(&mut self, source: Option<SourceId>) {
        self.monitoring_duplicating_source = source;
    }

    /// The fake clock value (`os_gettime_ns`).
    #[must_use]
    pub fn clock_ns(&self) -> u64 {
        self.clock_ns
    }

    /// Set the fake clock value (the harness `clock` command).
    pub fn set_clock_ns(&mut self, ns: u64) {
        self.clock_ns = ns;
    }

    /// The audio output geometry (R/C/format/speakers).
    #[must_use]
    pub fn output_info(&self) -> &OutputInfo {
        &self.output
    }

    /// Queue an audio task (R44; the harness `task` command). Tasks run at
    /// the end of a tick that returns `true`, FIFO order.
    pub fn queue_task(&mut self, task: Task) {
        self.tasks.push_back(task);
    }

    // ------------------------------------------------------------- state getters (the
    // runner's per-tick printout)

    /// `render_order` (the harness prints the names, `*`-flagging
    /// `audio_is_duplicated`).
    #[must_use]
    pub fn render_order(&self) -> &[SourceId] {
        &self.render_order
    }

    /// `root_nodes` (may contain duplicates — Q-2).
    #[must_use]
    pub fn root_nodes(&self) -> &[SourceId] {
        &self.root_nodes
    }

    /// `buffering_wait_ticks`.
    #[must_use]
    pub fn buffering_wait_ticks(&self) -> u64 {
        self.buffering_wait_ticks
    }

    /// `total_buffering_ticks`.
    #[must_use]
    pub fn total_buffering_ticks(&self) -> i32 {
        self.total_buffering_ticks
    }

    /// The `buffered_timestamps` entry count (the runner's `bufq=`).
    #[must_use]
    pub fn buffered_timestamps_len(&self) -> usize {
        self.buffered_timestamps.len()
    }

    // ------------------------------------------------------------- the callback (R30–R44)

    /// One tick — C `audio_callback`.
    ///
    /// `start`/`end` are the input tick timestamps; `mixers` the active-mix
    /// mask; `mixes` the six pre-zeroed output mixes (the caller zeroes
    /// them — C: `audio-io.c` `input_and_output`); `log` the `blog` sink.
    /// `tick_start` for the fake sources' [`TsSpec::TickStart`](crate::source::TsSpec::TickStart)
    /// resolution is `start` (the stub's `am_tick_start`).
    pub fn tick(
        &mut self,
        start: u64,
        end: u64,
        mixers: u32,
        mixes: &mut MixBuffers,
        log: &mut dyn LogSink,
    ) -> TickOutcome {
        let sample_rate = self.output.sample_rate;
        let channels = self.channels;

        // ------------------------------------------------ R30 (setup)
        self.render_order.clear();
        self.root_nodes.clear();
        self.buffered_timestamps.push_back(TsInfo { start, end });
        let mut ts = self.buffered_timestamps[0];
        let mut min_ts = ts.start;

        // ------------------------------------------------ R31/R32 (render order)
        // (C walks `obs->video.mixes` under `mixes_mutex` + each view's
        // `channels_mutex`; the port takes the mixes out so the per-channel
        // `add1`/`add2`/root pushes can borrow `self` mutably — the C lock
        // discipline lands with P4-05.)
        let video_mixes = std::mem::take(&mut self.video_mixes);
        for mix in &video_mixes {
            for slot in mix.channels.iter() {
                let Some(id) = *slot else { continue };
                if self.source(id).activate_refs == 0 || self.source(id).removed {
                    continue;
                }
                // First, add top-level sources as root_nodes.
                if mix.mix_audio {
                    self.root_nodes.push(id);
                }
                // Build the audio tree, tag duplicate individual sources.
                self.enum_active_tree(id, log);
                // Add the top-level source to the audio tree.
                self.add1(id);
            }
        }
        self.video_mixes = video_mixes;
        // R32: the audio-source list (newest first); audio sources in no
        // view are rendered but never roots.
        let mut k = 0;
        while k < self.audio_sources.len() {
            let id = self.audio_sources[k];
            if !self.source(id).removed {
                self.add1(id);
            }
            k += 1;
        }

        // ------------------------------------------------ R33 (render)
        let audio_size = AUDIO_OUTPUT_FRAMES * 4; // C: bytes.
        let mut i = 0;
        while i < self.render_order.len() {
            let id = self.render_order[i];
            {
                let mut ctx = self.source_ctx(&mut *log);
                self.sources[id].audio_render(
                    mixers,
                    channels,
                    sample_rate,
                    audio_size,
                    start,
                    &mut ctx,
                );
            }
            if self.should_silence_monitored_source(id) {
                self.clear_audio_output_buf(id);
            }

            // If a source has gone backward in time and we can no longer
            // buffer, drop some or all of its audio.
            if self.audio_buffering_maxed()
                && self.source(id).audio_ts != 0
                && self.source(id).audio_ts < ts.start
            {
                if self.source(id).kind.has_audio_render() {
                    log.log(
                        LogLevel::Debug,
                        &format!(
                            "render audio source {} timestamp has gone backwards",
                            self.source(id).name
                        ),
                    );
                    // Just avoid further damage.
                    self.source_mut(id).audio_pending = true;
                } else {
                    let rerender = {
                        let mut ctx = self.source_ctx(&mut *log);
                        ignore_audio(
                            &mut self.sources[id],
                            channels,
                            sample_rate,
                            ts.start,
                            &mut ctx,
                        )
                    };
                    // If we (potentially) recovered, re-render.
                    if rerender {
                        let mut ctx = self.source_ctx(&mut *log);
                        self.sources[id].audio_render(
                            mixers,
                            channels,
                            sample_rate,
                            audio_size,
                            start,
                            &mut ctx,
                        );
                    }
                }
            }
            i += 1;
        }

        // ------------------------------------------------ R34 (min timestamp)
        let buffering_name = self.calc_min_ts(sample_rate, &mut min_ts);

        // ------------------------------------------------ R35 (buffering)
        if self.fixed_buffer {
            if !self.audio_buffering_maxed() {
                self.set_fixed_audio_buffering(sample_rate, &mut ts, log);
            }
        } else if min_ts < ts.start {
            self.add_audio_buffering(sample_rate, &mut ts, min_ts, buffering_name.as_deref(), log);
        }

        // ------------------------------------------------ R40 (mix)
        if self.buffering_wait_ticks == 0 {
            for id in self.root_nodes.iter().copied() {
                if self.source(id).audio_pending {
                    continue;
                }
                if self.source(id).output_buf.is_some() && self.source(id).audio_ts != 0 {
                    mix_audio(mixes, &self.sources[id], channels, sample_rate, &ts);
                }
            }
        }

        // ------------------------------------------------ R41 (discard)
        let mut k = 0;
        while k < self.audio_sources.len() {
            let id = self.audio_sources[k];
            discard_audio(&mut self.sources[id], channels, sample_rate, &ts);
            k += 1;
        }

        // ------------------------------------------------ R44 (finish)
        // (C releases the render-order references here; the port owns the
        // sources — nothing to release.)
        self.buffered_timestamps.pop_front();
        let out_ts = ts.start;

        if self.buffering_wait_ticks > 0 {
            self.buffering_wait_ticks -= 1;
            return TickOutcome { ret: false, out_ts };
        }

        // execute_audio_tasks (C: the task mutex is released while a task
        // runs; single-threaded here, the closure simply runs).
        while let Some(task) = self.tasks.pop_front() {
            task();
        }

        TickOutcome { ret: true, out_ts }
    }

    /// Borrow the source context (output + clock + log) for a source call.
    /// The output info and the clock are `Copy`, so the returned context
    /// borrows only the log sink — callers reborrow `log` (`&mut *log`) to
    /// keep it usable after the context drops.
    fn source_ctx<'a>(&self, log: &'a mut dyn LogSink) -> SourceCtx<'a> {
        SourceCtx {
            output: self.output,
            clock_ns: self.clock_ns,
            log,
        }
    }

    // ------------------------------------------------------------- R31 helpers

    /// `obs_source_enum_active_tree(source, add2)`: the fake sources
    /// enumerate their **direct children** in order (the conformance stub's
    /// `am_enum_children`); sources without children contribute nothing.
    /// Only [`SourceKind::has_enum_active_sources`] kinds are enumerated —
    /// C's `obs_source_enum_active_tree` early-returns unless
    /// `info.enum_active_sources != NULL` (the stub's `AM_CUSTOM` only),
    /// even though `am_add_child` accepts children on any kind. (The real
    /// scene's post-order recursion — spec R31 — lands with the P4-05
    /// scene port.)
    fn enum_active_tree(&mut self, parent: SourceId, _log: &mut dyn LogSink) {
        if !self.sources[parent].kind.has_enum_active_sources() {
            return;
        }
        let children: Vec<SourceId> = self.sources[parent].children.clone();
        for child in children {
            self.add2(child);
        }
    }

    /// `push_audio_tree` (`add1`): append to `render_order` (clearing the
    /// duplicate flag) when not already listed.
    fn add1(&mut self, id: SourceId) {
        if !self.render_order.contains(&id) {
            self.render_order.push(id);
            self.sources[id].audio_is_duplicated = false;
        }
    }

    /// `push_audio_tree2` (`add2`): skip removed sources; first sighting →
    /// `add1`; already listed **and** an individual audio source → append to
    /// `root_nodes` again and set `audio_is_duplicated` (Q-2).
    fn add2(&mut self, id: SourceId) {
        if self.source(id).removed {
            return;
        }
        match self.render_order.iter().position(|&s| s == id) {
            None => self.add1(id),
            Some(_) => {
                let individual = self.source(id).kind.is_individual_audio_source();
                if individual && !self.source(id).audio_is_duplicated {
                    self.root_nodes.push(id);
                    self.sources[id].audio_is_duplicated = true;
                }
            }
        }
    }

    // ------------------------------------------------------------- R36/R37 helpers

    /// R36 `audio_buffering_maxed`: **equality**, not `>=`.
    #[must_use]
    fn audio_buffering_maxed(&self) -> bool {
        self.total_buffering_ticks == self.max_buffering_ticks
    }

    /// R37 `should_silence_monitored_source`: false without an active dup
    /// source; else `unmuted && src.monitoring_enabled && src != dup`, where
    /// `unmuted = !dup.muted && |dup.volume| <= 1e-4` — the dup's
    /// **audio-thread** copies (Q-1: applied only when the dup is rendered).
    fn should_silence_monitored_source(&self, id: SourceId) -> bool {
        let Some(&dup) = self.monitoring_duplicating_source.as_ref() else {
            return false;
        };
        if self.source(dup).activate_refs == 0 {
            return false;
        }
        let fader_muted = close_float(self.source(dup).volume, 0.0, 0.0001);
        let output_capture_unmuted = !self.source(dup).muted && !fader_muted;
        output_capture_unmuted && self.source(id).monitoring_enabled && id != dup
    }

    /// `clear_audio_output_buf` (R33): zero channels 0..7 of `output_buf[m]`
    /// for every mix set in **both** the dup's and the source's `audio_mixers`.
    fn clear_audio_output_buf(&mut self, id: SourceId) {
        let Some(&dup) = self.monitoring_duplicating_source.as_ref() else {
            return;
        };
        let aoc_mixers = self.source(dup).audio_mixers;
        let source_mixers = self.source(id).audio_mixers;
        for mix in 0..MAX_AUDIO_MIXES {
            let bit = 1u32 << mix;
            if aoc_mixers & bit != 0 && source_mixers & bit != 0 {
                for ch in 0..MAX_AUDIO_CHANNELS {
                    // C skips a NULL plane; the port's planes exist exactly
                    // when the source allocated output buffers.
                    if self.sources[id].output_plane(mix, ch).is_some() {
                        self.sources[id].output_plane_mut(mix, ch).fill(0.0);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------- R34/R38 helpers

    /// R34 `calc_min_ts`: `find_min_ts` + `mark_invalid_sources` (re-running
    /// `find_min_ts` when R38 marked anything — Q-8).
    fn calc_min_ts(&mut self, sample_rate: u32, min_ts: &mut u64) -> Option<String> {
        let mut name = self.find_min_ts(min_ts);
        if self.mark_invalid_sources(sample_rate, *min_ts) {
            name = self.find_min_ts(min_ts);
        }
        name
    }

    /// R34 `find_min_ts`: the minimum `audio_ts` of the non-pending,
    /// timestamped sources (strictly below the current minimum — ties keep
    /// the first found, i.e. the newest source); `None` when no source
    /// lowered it.
    fn find_min_ts(&self, min_ts: &mut u64) -> Option<String> {
        let mut name = None;
        for &id in &self.audio_sources {
            let src = &self.sources[id];
            if !src.audio_pending && src.audio_ts != 0 && src.audio_ts < *min_ts {
                *min_ts = src.audio_ts;
                name = Some(src.name.clone());
            }
        }
        name
    }

    /// R34 `mark_invalid_sources`: R38 on every source; `true` when any was
    /// marked (→ re-run `find_min_ts`).
    fn mark_invalid_sources(&mut self, sample_rate: u32, min_ts: u64) -> bool {
        let mut recalculate = false;
        for &id in &self.audio_sources {
            if audio_buffer_insufficient(&mut self.sources[id], sample_rate, min_ts) {
                recalculate = true;
            }
        }
        recalculate
    }

    // ------------------------------------------------------------- R35/§6.1 helpers

    /// §6.1 `add_audio_buffering` (dynamic): round the lag up to ticks,
    /// clamp at `max_buffering_ticks` (WARNING + the INFO line), push one
    /// buffered window per tick to the FRONT and replace `ts` with the last
    /// one. D-3: `ticks == 0` leaves `ts` unchanged (C copies an
    /// uninitialised `new_ts`; unreachable through the vectors).
    fn add_audio_buffering(
        &mut self,
        sample_rate: u32,
        ts: &mut TsInfo,
        min_ts: u64,
        buffering_name: Option<&str>,
        log: &mut dyn LogSink,
    ) {
        if self.audio_buffering_maxed() {
            return;
        }

        if self.buffering_wait_ticks == 0 {
            self.buffered_ts = ts.start;
        }

        let offset = ts.start.wrapping_sub(min_ts);
        let frames = ns_to_audio_frames(sample_rate as usize, offset);
        let mut ticks = frames.div_ceil(AUDIO_OUTPUT_FRAMES as u64) as i32;

        self.total_buffering_ticks = self.total_buffering_ticks.wrapping_add(ticks);

        if self.total_buffering_ticks >= self.max_buffering_ticks {
            ticks -= self.total_buffering_ticks - self.max_buffering_ticks;
            self.total_buffering_ticks = self.max_buffering_ticks;
            log.log(LogLevel::Warning, "Max audio buffering reached!");
        }

        let ms = (ticks as u64)
            .wrapping_mul(AUDIO_OUTPUT_FRAMES as u64)
            .wrapping_mul(1000)
            / u64::from(sample_rate);
        let total_ms = (self.total_buffering_ticks as u64)
            .wrapping_mul(AUDIO_OUTPUT_FRAMES as u64)
            .wrapping_mul(1000)
            / u64::from(sample_rate);

        log.log(
            LogLevel::Info,
            &format!(
                "adding {} milliseconds of audio buffering, total audio buffering is now {} milliseconds (source: {})\n",
                ms,
                total_ms,
                // C logs `buffering_name` (a possibly-NULL `const char *`
                // from `find_min_ts` — e.g. the Q-8 re-run marks the
                // lowering source pending) with `%s`: glibc renders NULL
                // as `(null)`, which is what the reference build prints.
                buffering_name.unwrap_or("(null)")
            ),
        );

        let mut new_ts = TsInfo {
            start: self.buffered_ts
                - frames_to_ns(
                    sample_rate,
                    self.buffering_wait_ticks * (AUDIO_OUTPUT_FRAMES as u64),
                ),
            end: 0,
        };

        let pushed = ticks > 0;
        while ticks > 0 {
            ticks -= 1;
            self.buffering_wait_ticks += 1;
            let cur_ticks = self.buffering_wait_ticks;
            new_ts.end = new_ts.start;
            new_ts.start = self.buffered_ts
                - frames_to_ns(sample_rate, cur_ticks * (AUDIO_OUTPUT_FRAMES as u64));
            self.buffered_timestamps.push_front(new_ts);
        }

        if pushed {
            *ts = new_ts;
        }
    }

    /// §6.1 `set_fixed_audio_buffering`: the whole remaining
    /// `max - total` buffering is added at once (one INFO line). D-3 as
    /// above.
    fn set_fixed_audio_buffering(
        &mut self,
        sample_rate: u32,
        ts: &mut TsInfo,
        log: &mut dyn LogSink,
    ) {
        if self.audio_buffering_maxed() {
            return;
        }

        if self.buffering_wait_ticks == 0 {
            self.buffered_ts = ts.start;
        }

        let mut ticks = self.max_buffering_ticks - self.total_buffering_ticks;
        self.total_buffering_ticks = self.max_buffering_ticks;

        let total_ms = (self.total_buffering_ticks as u64)
            .wrapping_mul(AUDIO_OUTPUT_FRAMES as u64)
            .wrapping_mul(1000)
            / u64::from(sample_rate);

        log.log(
            LogLevel::Info,
            &format!(
                "Enabling fixed audio buffering, total audio buffering is now {} milliseconds",
                total_ms
            ),
        );

        let mut new_ts = TsInfo {
            start: self.buffered_ts
                - frames_to_ns(
                    sample_rate,
                    self.buffering_wait_ticks * (AUDIO_OUTPUT_FRAMES as u64),
                ),
            end: 0,
        };

        let pushed = ticks > 0;
        while ticks > 0 {
            ticks -= 1;
            self.buffering_wait_ticks += 1;
            let cur_ticks = self.buffering_wait_ticks;
            new_ts.end = new_ts.start;
            new_ts.start = self.buffered_ts
                - frames_to_ns(sample_rate, cur_ticks * (AUDIO_OUTPUT_FRAMES as u64));
            self.buffered_timestamps.push_front(new_ts);
        }

        if pushed {
            *ts = new_ts;
        }
    }
}

/// `frames_to_ns` (the unguarded `audio_frames_to_ns` inline; the mixer's
/// rate is validated non-zero at construction).
fn frames_to_ns(sample_rate: u32, frames: u64) -> u64 {
    audio_frames_to_ns(sample_rate as usize, frames).unwrap_or(0)
}

/// R38 *buffer insufficient* (`audio_buffer_insufficient`): false for an
/// `audio_render` source, a pending source or `audio_ts == 0`; else the
/// frames still needed to cover `min_ts` (the `start_point` arithmetic of
/// §6.1); a short FIFO marks the source **pending** (Q-8) and returns true.
fn audio_buffer_insufficient(src: &mut Source, sample_rate: u32, min_ts: u64) -> bool {
    let mut total_floats = AUDIO_OUTPUT_FRAMES;

    if src.kind.has_audio_render() || src.audio_pending || src.audio_ts == 0 {
        return false;
    }

    if src.audio_ts != min_ts && src.audio_ts != min_ts.wrapping_sub(1) {
        let start_point =
            ns_to_audio_frames(sample_rate as usize, src.audio_ts.wrapping_sub(min_ts));
        if start_point >= AUDIO_OUTPUT_FRAMES as u64 {
            return false;
        }
        total_floats -= start_point as usize;
    }

    if src.input_frames() < total_floats {
        src.audio_pending = true;
        return true;
    }

    false
}

/// R39 *ignore_audio*: drop the lagging samples (or clear a timestamp-less
/// FIFO); a source that catches up returns true (→ re-render), a source
/// that cannot is restarted (`audio_ts = 0`, pending, `timing_set` cleared).
pub(crate) fn ignore_audio(
    src: &mut Source,
    channels: usize,
    sample_rate: u32,
    start_ts: u64,
    ctx: &mut SourceCtx<'_>,
) -> bool {
    let num_floats = src.input_frames();

    if src.audio_ts == 0 && num_floats > 0 {
        // No timestamp, but audio available: discard it.
        for buf in src.input_buf.iter_mut().take(channels) {
            buf.clear();
        }
        src.last_input_size = 0;
        return false;
    }

    if num_floats > 0 {
        // Round up the number of samples to drop.
        let mut drop = util_mul_div64(
            start_ts.wrapping_sub(src.audio_ts).wrapping_sub(1),
            u64::from(sample_rate),
            1_000_000_000,
        ) + 1;
        if drop > num_floats as u64 {
            drop = num_floats as u64;
        }

        for buf in src.input_buf.iter_mut().take(channels) {
            let n = (drop as usize).min(buf.len());
            buf.drain(..n);
        }

        src.last_input_size = 0;
        src.audio_ts =
            src.audio_ts
                .wrapping_add(util_mul_div64(drop, 1_000_000_000, u64::from(sample_rate)));
        ctx.log.log(
            crate::mixer::LogLevel::Debug,
            &format!(
                "[src: {}] ts lag after ignoring: {}",
                src.name,
                start_ts.wrapping_sub(src.audio_ts)
            ),
        );

        // Rounding error, adjust.
        if src.audio_ts == start_ts.wrapping_sub(1) {
            src.audio_ts = start_ts;
        }

        // Source is back in sync.
        if src.audio_ts >= start_ts {
            return true;
        }
    }

    if !src.audio_pending || num_floats > 0 {
        ctx.log.log(
            crate::mixer::LogLevel::Warning,
            &format!(
                "Source {} audio is lagging (over by {:.2} ms) at max audio buffering. Restarting source audio.",
                src.name,
                (start_ts.wrapping_sub(src.audio_ts) as f64) / 1_000_000.0
            ),
        );
    }

    src.audio_pending = true;
    src.audio_ts = 0;
    // Tell the timestamp adjustment code in source_output_audio_data to
    // reset everything, and hopefully fix the timestamps.
    src.timing_set = false;
    false
}

/// R40 *mix_audio*: sum the source's `output_buf` into **all six mixes**,
/// channels 0..C-1, at the `start_point` offset of R40 (the `mixers`
/// argument is not consulted here — a duplicated root is added twice, Q-2).
fn mix_audio(mixes: &mut MixBuffers, src: &Source, channels: usize, sample_rate: u32, ts: &TsInfo) {
    let mut total_floats = AUDIO_OUTPUT_FRAMES;
    let mut start_point = 0usize;

    if src.audio_ts < ts.start || ts.end <= src.audio_ts {
        return;
    }

    if src.audio_ts != ts.start {
        start_point =
            ns_to_audio_frames(sample_rate as usize, src.audio_ts.wrapping_sub(ts.start)) as usize;
        // C's `==` guard + `total_floats -= start_point`: a start_point
        // above 1024 frames slips past the `==` and underflows
        // `total_floats` (C: size_t wrap → the out-of-bounds read below;
        // the port: usize underflow). Unreachable while the tick window is
        // at most one buffer (`ts.end - ts.start <= 1024 frames` ⇒
        // `start_point <= 1023` — `ts.end <= audio_ts` returned above);
        // the port keeps C's operands verbatim.
        if start_point == AUDIO_OUTPUT_FRAMES {
            return;
        }
        total_floats -= start_point;
    }

    for (mix, mix_planes) in mixes.iter_mut().enumerate() {
        for ch in 0..channels {
            let Some(out) = src.output_plane(mix, ch) else {
                continue;
            };
            let mix_plane =
                &mut mix_planes[ch * AUDIO_OUTPUT_FRAMES..(ch + 1) * AUDIO_OUTPUT_FRAMES];
            for (i, &sample) in out[..total_floats].iter().enumerate() {
                mix_plane[start_point + i] += sample;
            }
        }
    }
}

/// R42 *discard_audio* + R43 `discard_if_stopped` (the "pending stop
/// trick"): pop the consumed frames of every source of the audio list, or
/// clear a source whose audio has stopped.
fn discard_audio(src: &mut Source, channels: usize, sample_rate: u32, ts: &TsInfo) {
    let mut total_floats = AUDIO_OUTPUT_FRAMES;

    if src.kind.has_audio_render() {
        src.audio_ts = 0;
        return;
    }

    if ts.end <= src.audio_ts {
        return;
    }

    if src.audio_ts < ts.start.wrapping_sub(1) {
        if src.audio_pending
            && src.input_frames() < MAX_AUDIO_FRAMES
            && discard_if_stopped(src, channels)
        {
            return;
        }
        return;
    }

    if src.audio_ts != ts.start && src.audio_ts != ts.start.wrapping_sub(1) {
        let start_point =
            ns_to_audio_frames(sample_rate as usize, src.audio_ts.wrapping_sub(ts.start));
        // Deliberate hardening over C's `==` here: C only catches
        // start_point == 1024, so a larger start_point underflows
        // `total_floats` (size_t wrap → out-of-bounds drain); `>=` fails
        // safe instead (upstream is self-inconsistent —
        // audio_buffer_insufficient uses `>=`). Unreachable while the tick
        // window is at most one buffer (`ts.end - ts.start <= 1024 frames`
        // ⇒ `start_point <= 1023`).
        if start_point >= AUDIO_OUTPUT_FRAMES as u64 {
            return;
        }
        total_floats -= start_point as usize;
    }

    if src.input_frames() < total_floats {
        if discard_if_stopped(src, channels) {
            return;
        }
        src.audio_ts = ts.end;
        return;
    }

    for buf in src.input_buf.iter_mut().take(channels) {
        let n = total_floats.min(buf.len());
        buf.drain(..n);
    }

    src.last_input_size = 0;
    src.pending_stop = false;
    src.audio_ts = ts.end;
}

/// R43 `discard_if_stopped`: two consecutive ticks with an unchanged FIFO
/// size mean the audio has stopped — the second tick clears it and returns
/// true (the caller then resets `audio_ts`).
fn discard_if_stopped(src: &mut Source, channels: usize) -> bool {
    let last_size = src.last_input_size;
    let size = src.input_frames();

    if size == 0 {
        return false;
    }

    // If perpetually pending data, it means the audio has stopped, so
    // clear the audio data.
    if last_size == size {
        if !src.pending_stop {
            src.pending_stop = true;
            return false;
        }

        for buf in src.input_buf.iter_mut().take(channels) {
            buf.clear();
        }

        src.pending_stop = false;
        src.audio_ts = 0;
        src.last_input_size = 0;
        return true;
    }

    src.last_input_size = size;
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use obs_media_io::enums::AudioFormat;

    struct NullLog;
    impl LogSink for NullLog {
        fn log(&mut self, _level: LogLevel, _msg: &str) {}
    }

    struct VecLog(Vec<(LogLevel, String)>);
    impl LogSink for VecLog {
        fn log(&mut self, level: LogLevel, msg: &str) {
            self.0.push((level, msg.to_owned()));
        }
    }

    fn mixer() -> AudioMixer {
        AudioMixer::new(&MixerOptions::default()).unwrap()
    }

    fn zeroed() -> MixBuffers {
        [const { [0.0; MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES] }; MAX_AUDIO_MIXES]
    }

    /// R30/R31/R32: the 14_render_order shape — channels in order, inactive/
    /// removed skipped, audio sources outside any view rendered but not
    /// roots, a `mix_audio=0` view contributes no roots, a child shared with
    /// a direct channel is flagged duplicated and becomes an extra root.
    #[test]
    fn render_order_build() {
        let mut m = mixer();
        let a = m.add_source("a", SourceKind::Input);
        let b = m.add_source("b", SourceKind::Input);
        let c = m.add_source("c", SourceKind::Input);
        let d = m.add_source("d", SourceKind::Input);
        let scene = m.add_source("scene", SourceKind::Custom);
        let e = m.add_source("e", SourceKind::Input);
        let scene2 = m.add_source("scene2", SourceKind::Custom);
        m.source_mut(scene2).children.push(a);
        m.source_mut(scene).children.push(a);
        m.source_mut(scene).children.push(b);
        let v0 = m.add_video_mix(true);
        let v1 = m.add_video_mix(false);
        m.set_channel(v0, 0, scene);
        m.set_channel(v0, 1, a);
        m.set_channel(v0, 2, c);
        m.set_channel(v0, 3, d);
        m.set_channel(v1, 0, e);
        m.set_channel(v1, 1, scene2);
        for &id in &[scene2, scene, a, b, d, e] {
            m.source_mut(id).activate_refs = 1;
        }
        m.source_mut(d).removed = true;

        let mut log = NullLog;
        let mut mixes = zeroed();
        m.tick(1_000_000_000, 1_021_333_333, 1, &mut mixes, &mut log);

        let names: Vec<String> = m
            .render_order()
            .iter()
            .map(|&id| {
                let s = m.source(id);
                if s.audio_is_duplicated {
                    format!("{}*", s.name)
                } else {
                    s.name.clone()
                }
            })
            .collect();
        assert_eq!(names, ["a*", "b", "scene", "e", "scene2", "c"]);
        let roots: Vec<&str> = m
            .root_nodes()
            .iter()
            .map(|&id| m.source(id).name.as_str())
            .collect();
        assert_eq!(roots, ["scene", "a", "a"]);
    }

    /// Q-2 (19_double_root): a source in two `mix_audio` views (three roots
    /// total) is mixed three times — amplitude ×3.
    #[test]
    fn double_root_mixed_thrice() {
        let mut m = mixer();
        let a = m.add_source("a", SourceKind::Input);
        m.source_mut(a).activate_refs = 1;
        // Data: one 1024-frame block of 0.25 (ch0) at the tick start.
        m.source_mut(a).audio_ts = 1_000_000_000;
        m.source_mut(a).input_buf[0].extend(std::iter::repeat_n(0.25, 1024));
        m.source_mut(a).input_buf[1].extend(std::iter::repeat_n(0.25 * 0.75, 1024));

        let v0 = m.add_video_mix(true);
        let v1 = m.add_video_mix(true);
        m.set_channel(v0, 0, a);
        m.set_channel(v1, 0, a);
        m.set_channel(v1, 5, a);

        let mut log = NullLog;
        let mut mixes = zeroed();
        let out = m.tick(1_000_000_000, 1_021_333_333, 1, &mut mixes, &mut log);
        assert!(out.ret);
        // Three roots × 0.25 = 0.75 peak (the vector's `peak=0.75`).
        for (i, &v) in mixes[0][..AUDIO_OUTPUT_FRAMES].iter().enumerate() {
            assert!((v - 0.75).abs() < 1e-6, "frame {i}: {v}");
        }
    }

    /// R34/R35/R38 + Q-8 (20_buffering_dynamic): a source 30 ms behind
    /// adds 2 ticks of buffering; nothing mixes while waiting.
    #[test]
    fn dynamic_buffering_two_ticks() {
        let mut m = mixer();
        let a = m.add_source("a", SourceKind::Input);
        m.source_mut(a).activate_refs = 1;
        let v0 = m.add_video_mix(true);
        m.set_channel(v0, 0, a);
        // Six 1024-frame blocks starting 30 ms before the timeline.
        for k in 0..6u64 {
            let ts = 970_000_000 + k * 21_333_333;
            m.source_mut(a).audio_ts = ts;
            m.source_mut(a).input_buf[0].extend(std::iter::repeat_n(0.25, 1024));
            m.source_mut(a).input_buf[1].extend(std::iter::repeat_n(0.25 * 0.75, 1024));
        }
        m.source_mut(a).audio_ts = 970_000_000;

        let mut log = VecLog(vec![]);
        let mut mixes = zeroed();
        // Tick 0: min_ts = 970000000 < 1e9 → 2 ticks buffered; wait 2→1.
        let t0 = m.tick(1_000_000_000, 1_021_333_333, 1, &mut mixes, &mut log);
        assert!(!t0.ret);
        assert_eq!(t0.out_ts, 957_333_334);
        assert_eq!(m.buffering_wait_ticks(), 1);
        assert_eq!(m.total_buffering_ticks(), 2);
        assert_eq!(m.buffered_timestamps_len(), 2);
        assert!(
            log.0.iter().any(|(l, msg)| {
                *l == LogLevel::Info && msg.starts_with("adding 42 milliseconds")
            })
        );
        // Tick 1: the delayed window 978666667 is processed; wait 1→0.
        let t1 = m.tick(1_021_333_333, 1_042_666_666, 1, &mut mixes, &mut log);
        assert!(!t1.ret);
        assert_eq!(t1.out_ts, 978_666_667);
        // Tick 2: the original window 1e9 mixes.
        for p in mixes[0].iter_mut() {
            *p = 0.0;
        }
        let t2 = m.tick(1_042_666_666, 1_064_000_000, 1, &mut mixes, &mut log);
        assert!(t2.ret);
        assert_eq!(t2.out_ts, 1_000_000_000);
        assert!(mixes[0].iter().any(|&s| s != 0.0));
    }

    /// R43 (23_discard_stopped): two identical partial FIFO sizes trigger
    /// the pending-stop trick — the data is cleared, `audio_ts = 0`.
    #[test]
    fn discard_stopped_trick() {
        let mut m = mixer();
        let a = m.add_source("a", SourceKind::Input);
        m.source_mut(a).activate_refs = 1;
        let v0 = m.add_video_mix(true);
        m.set_channel(v0, 0, a);
        m.source_mut(a).audio_ts = 1_000_000_000;
        m.source_mut(a).input_buf[0].extend(std::iter::repeat_n(0.25, 1500));
        m.source_mut(a).input_buf[1].extend(std::iter::repeat_n(0.25 * 0.75, 1500));

        let mut log = NullLog;
        let mut mixes = zeroed();
        let mut ts = 1_000_000_000u64;
        for _ in 0..6 {
            let end = ts + 21_333_333;
            let _ = m.tick(ts, end, 1, &mut mixes, &mut log);
            ts = end;
        }
        let src = m.source(a);
        assert_eq!(src.audio_ts, 0);
        assert!(src.audio_pending);
        assert_eq!(src.input_frames(), 0);
        assert!(!src.pending_stop);
    }

    /// R36: `maxed` is equality, not `>=` — a total that overshoots the cap
    /// is clamped to it (the clamp keeps the equality true).
    #[test]
    fn maxed_is_equality() {
        let mut m = AudioMixer::new(&MixerOptions {
            max_buffering_ticks: 2,
            ..MixerOptions::default()
        })
        .unwrap();
        let a = m.add_source("a", SourceKind::Input);
        m.source_mut(a).activate_refs = 1;
        let v0 = m.add_video_mix(true);
        m.set_channel(v0, 0, a);
        m.source_mut(a).audio_ts = 900_000_000;
        m.source_mut(a).input_buf[0].extend(std::iter::repeat_n(0.25, 4096));
        m.source_mut(a).input_buf[1].extend(std::iter::repeat_n(0.25 * 0.75, 4096));

        let mut log = VecLog(vec![]);
        let mut mixes = zeroed();
        let t0 = m.tick(1_000_000_000, 1_021_333_333, 1, &mut mixes, &mut log);
        assert!(!t0.ret);
        assert_eq!(m.total_buffering_ticks(), 2); // clamped from 5
        assert!(
            log.0
                .iter()
                .any(|(l, msg)| *l == LogLevel::Warning && msg == "Max audio buffering reached!")
        );
    }

    /// R37 (Q-1 machinery): the monitoring silence reads the dup source's
    /// audio-thread `muted` copy — stale until the dup is rendered.
    #[test]
    fn monitoring_silence_uses_audio_thread_copy() {
        let mut m = mixer();
        let a = m.add_source("a", SourceKind::Input);
        let cap = m.add_source("cap", SourceKind::Input);
        m.source_mut(a).activate_refs = 1;
        m.source_mut(cap).activate_refs = 1;
        m.source_mut(a).monitoring_enabled = true;
        m.set_monitoring_duplicating_source(Some(cap));
        let v0 = m.add_video_mix(true);
        m.set_channel(v0, 0, a);
        m.set_channel(v0, 1, cap);
        for (id, amp) in [(a, 0.25), (cap, 0.5)] {
            m.source_mut(id).audio_ts = 1_000_000_000;
            m.source_mut(id).input_buf[0].extend(std::iter::repeat_n(amp, 1024));
            m.source_mut(id).input_buf[1].extend(std::iter::repeat_n(amp * 0.75, 1024));
        }

        let mut log = NullLog;
        let mut mixes = zeroed();
        // a is rendered (and silence-checked) before cap: cap.muted is
        // still false → a is silenced, cap mixes.
        m.tick(1_000_000_000, 1_021_333_333, 1, &mut mixes, &mut log);
        assert_eq!(mixes[0][0], 0.5); // cap only (a silenced)

        // Now mute cap (the audio-thread copy updates when cap renders).
        m.source_mut(cap).set_muted(true, 1_000_000_000);
        for p in mixes[0].iter_mut() {
            *p = 0.0;
        }
        m.source_mut(a).audio_ts = 1_021_333_333;
        m.source_mut(cap).audio_ts = 1_021_333_333;
        m.source_mut(a).input_buf[0].extend(std::iter::repeat_n(0.25, 1024));
        m.source_mut(cap).input_buf[0].extend(std::iter::repeat_n(0.5, 1024));
        m.tick(1_021_333_333, 1_042_666_666, 1, &mut mixes, &mut log);
        // cap's mute applied during its render → cap silent (vol 0), a
        // still silenced this tick (it was checked before cap rendered).
        assert_eq!(mixes[0][0], 0.0);
    }

    /// R39 arithmetic pin (18_ignore_audio_no_ts): the drop/advance
    /// operands are `(rate, 1e9)` / `(1e9, rate)` — swapping them is the
    /// classic porting bug.
    #[test]
    fn ignore_audio_lag_restart() {
        let mut m = AudioMixer::new(&MixerOptions {
            max_buffering_ticks: 1,
            ..MixerOptions::default()
        })
        .unwrap();
        let a = m.add_source("a", SourceKind::Input);
        m.source_mut(a).activate_refs = 1;
        let v0 = m.add_video_mix(true);
        m.set_channel(v0, 0, a);
        m.source_mut(a).input_buf[0].extend(std::iter::repeat_n(0.5, 2048));
        m.source_mut(a).input_buf[1].extend(std::iter::repeat_n(0.5, 2048));
        m.source_mut(a).audio_ts = 1;

        let mut log = VecLog(vec![]);
        let mut mixes = zeroed();
        let t0 = m.tick(1_000_000_000, 1_021_333_333, 1, &mut mixes, &mut log);
        assert!(!t0.ret);
        assert_eq!(t0.out_ts, 978_666_667);
        let t1 = m.tick(1_021_333_333, 1_042_666_666, 1, &mut mixes, &mut log);
        assert!(t1.ret);
        assert_eq!(t1.out_ts, 1_000_000_000);
        let lag = log
            .0
            .iter()
            .find(|(l, msg)| *l == LogLevel::Debug && msg.contains("ts lag after ignoring"))
            .map(|(_, msg)| msg.clone());
        assert_eq!(
            lag.as_deref(),
            Some("[src: a] ts lag after ignoring: 957333333")
        );
        let src = m.source(a);
        assert_eq!(src.audio_ts, 0);
        assert!(src.audio_pending);
        assert!(!src.timing_set);
    }

    /// The zero-rate construction guard (C: SIGFPE).
    #[test]
    fn zero_rate_rejected() {
        let opts = MixerOptions {
            output: OutputInfo {
                sample_rate: 0,
                format: AudioFormat::FloatPlanar,
                speakers: SpeakerLayout::Stereo,
            },
            ..MixerOptions::default()
        };
        assert!(AudioMixer::new(&opts).is_err());
    }
}
