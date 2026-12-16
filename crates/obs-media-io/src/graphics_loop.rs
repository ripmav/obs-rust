//! The graphics-thread frame loop (P2-10.2/.3).
//!
//! Port of `libobs/obs-video.c`'s frame-loop arithmetic — C
//! `obs_graphics_thread_loop` (line 1094), `video_sleep` (line 805),
//! `stop_requested` (line 1081), `update_active_states` (R02),
//! `tick_sources` (R04), `output_frames` (R10), `render_displays` (R20),
//! `execute_graphics_tasks` (R21), `obs_graphics_thread` (R26) and the
//! `obs_get_video_frame_time` / `obs_get_active_fps` /
//! `obs_get_average_frame_time_ns` getters (`obs.c` lines 2890–2900,
//! P2-10.3) — per spec S-058 §5.1 (R01–R03), §5.5 (R20–R25), §5.6 (R26),
//! §6 (the pseudocode) and §9 ("Keep the loop a plain function over a
//! context struct so that a deterministic clock/sleep can be injected").
//!
//! # Scope
//!
//! The **timing and control-flow arithmetic** is ported in full:
//!
//! - R01 the per-frame order (frame-start clock read → active states →
//!   tick → output frames → displays → tasks → frame-time measure →
//!   sleep → statistics → `!stop_requested()`);
//! - R02 the active-state latches and their rising-edge resets;
//! - R04 the tick arithmetic (first tick = exactly one interval, wrapping
//!   `u64` delta, `f32` seconds, **reverse** tick-callback order, the
//!   source snapshot + removed-recheck);
//! - R10 the mix array walk with the no-view free-and-erase;
//! - R20/R21 the `data.valid`-gated display pass and the FIFO task drain
//!   (the task mutex is released while a task runs — a task queued by a
//!   task runs in the **same** drain);
//! - R22 the fps / average-frame-time accumulators and their publication
//!   at ≥ 1 s;
//! - R23 [`GraphicsLoop::video_sleep`] — the C `video_sleep` arithmetic
//!   (deadline reached → `count = 1`; otherwise the clamped catch-up
//!   `count = clamped / interval`, `lagged_frames += count - 1`), the
//!   one-frame-late `vframe_info` push (timestamp = the **pre-update**
//!   `video_time`), and the ready-encoder-group start gate;
//! - R24 [`GraphicsLoop::stop_requested`] — true iff **every** mix's video
//!   output is stopped; **Q-1**: with no mixes this is vacuously true, so
//!   the loop returns `false` after one executed frame;
//! - R25 [`GraphicsLoop::add_ready_encoder_group`];
//! - R26 [`GraphicsLoop::graphics_thread`] (the thread entry minus the
//!   Windows message pump / macOS autorelease pool, which the vectors do
//!   not cover) + the profiler-root name
//!   [`graphics_thread_profiler_name`] (`%g` + NBSP).
//!
//! **Not in P2-10 scope** (documented seams, not omissions): the render
//! pipeline R11–R19 (`render_video`, `download_frame`, `output_video_data`,
//! the GPU encode hand-off) needs the graphics device — Phase 3
//! (`obs-graphics`); the loop therefore runs the per-mix render step inert
//! (the vectors' fake graphics device is equally inert — only `ev` lines)
//! and keeps the stateful loop arithmetic around it (`cur_texture`
//! rotation, mix erase). The `gs_*` / source-profiler calls of R01 are
//! inert hooks. The §7 lock structure (the graphics thread is one writer;
//! consumers write the activity counters) is modelled as single-owner
//! `&mut self` state plus the `Atomic` counters C writes from other
//! threads; the threaded integration lands with Phase 4 (the vectors drive
//! the loop single-threaded — the runner's `loop`/`thread` commands).
//!
//! # The clock seam and the sleep branch
//!
//! All timing goes through [`Clock`] (S-044 §9; P2-10.1): the frame reads
//! the clock at frame start and after the render steps (R22's frame time),
//! and [`video_sleep`](GraphicsLoop::video_sleep) sleeps through
//! [`Clock::sleep_until`]. C's `video_sleep` branches on the **result** of
//! `os_sleepto_ns(t)`; the Rust loop reconstructs the same branch from the
//! clock alone, exactly mirroring the real `os_sleepto_ns` contract
//! (`platform-nix.c`: false iff `t < now` at entry, true after the
//! deadline is reached):
//!
//! ```text
//! cur = video_time; t = cur + interval
//! now = clock.now_ns()                 // C: os_sleepto_ns reads `current`
//! if now < t { clock.sleep_until(t); video_time = t; count = 1 }
//! else       { diff = (now - cur) as i64;   // a clock behind cur is negative
//!              clamped = max(diff, interval); count = clamped / interval;
//!              video_time = cur + interval * count }
//! ```
//!
//! This reproduces every committed obsvideo timing vector **including**
//! the runner's scripted `sleep_result 0` sections: a scripted failure
//! with the clock behind the deadline takes the sleep branch in both (the
//! C catch-up clamps `diff < interval` to one interval → the same
//! `count = 1`, same `video_time`), and a scripted failure with the clock
//! ahead takes the catch-up branch in both. The read pattern matches the
//! **real** `os_sleepto_ns` (one `now` read inside it, plus the catch-up
//! branch's `diff` read); the runner's clock fake does not read inside
//! `sleepto`, which only shifts absolute fake-clock values the outputs
//! never depend on (verified against the C runner for the 1000-frame
//! traces — see `tests/graphics_loop.rs`).
//!
//! Reference: `/home/ripmav/projects/obs-studio/libobs/obs-video.c`,
//! `obs-internal.h` (`obs_graphics_context`, `obs_core_video`,
//! `obs_core_video_mix`, `obs_vframe_info`), `obs.c` (the getters);
//! vectors `test/conformance/vectors/obsvideo/10…24`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use crate::clock::Clock;

/// C `NUM_TEXTURES` (`obs-internal.h`): the render-texture rotation
/// (`cur_texture` is 0/1; the raw consumer reads the *previous* slot —
/// R11/R16, Phase 3).
pub const NUM_TEXTURES: usize = 2;

/// C `struct obs_vframe_info` (`obs-internal.h`): one frame's delivery
/// token — `timestamp` = the frame's `video_time`, `count` = how many
/// intervals it covers (R23: `count ≥ 2` means the loop lagged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VframeInfo {
    /// C `timestamp` — the `video_time` **before** the sleep update (R23).
    pub timestamp: u64,
    /// C `count` (C `int`) — the interval count the frame covers.
    pub count: i32,
}

/// Which of a mix's two vframe-info buffers (C `vframe_info_buffer` /
/// `vframe_info_buffer_gpu`; the raw vs GPU consumer queues, R23).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VframeBuffer {
    /// C `vframe_info_buffer` (the raw consumer).
    Raw,
    /// C `vframe_info_buffer_gpu` (the GPU encode consumer).
    Gpu,
}

/// The per-mix video-output seam: C `video_output_stopped(mix.video)`
/// (R24). The real object is [`crate::video_output::VideoOutput`] (P2-09,
/// S-044 R60–R62); the loop only needs the stopped predicate, so it is a
/// trait (S-058 §9: "Model `video_output`, `gs_*`, sources and encoders as
/// traits").
pub trait VideoOutputStopped: Send + Sync {
    /// C `video_output_stopped`: true once the output has been stopped.
    fn stopped(&self) -> bool;
}

impl VideoOutputStopped for crate::video_output::VideoOutput {
    fn stopped(&self) -> bool {
        crate::video_output::VideoOutput::stopped(self)
    }
}

/// A source the graphics thread ticks (C `obs_source_video_tick`, R04).
/// Sources are Phase-4 objects (`obs-core`); the loop needs the tick and
/// the removed predicate — including the snapshot/recheck discipline: a
/// source removed **between** the snapshot and its tick is skipped (the
/// runner's `source_removes` scripts exactly that).
pub trait SourceTick: Send + Sync {
    /// C `obs_source_video_tick(source, seconds)` — `seconds` is the C
    /// `f32` frame delta (R04).
    fn video_tick(&self, seconds: f32);
    /// C `obs_source_removed`.
    fn removed(&self) -> bool;
}

/// One display (C `struct obs_display`, rendered by `render_display` —
/// `obs-display.c`, graphics territory). The loop only needs the list
/// order and the `data.valid` gate (R20); `render` is the seam the
/// graphics device fills in (Phase 3).
pub trait Display: Send + Sync {
    /// C `render_display(display)`.
    fn render(&self);
}

/// A graphics task (C `struct obs_task_info`: function + param — the
/// closure captures the param).
pub type TaskFn = Arc<dyn Fn() + Send + Sync>;

/// A tick callback (C `struct tick_callback`: `tick(param, seconds)` —
/// the closure captures the param; R04 calls them in **reverse**
/// registration order).
pub type TickCallback = Arc<dyn Fn(f32) + Send + Sync>;

/// The graphics task queue (C `video->tasks` + `task_mutex`, R21).
/// Shareable ([`Clone`]) so a running task can queue another — the C drain
/// releases the mutex **while the task runs**, so a task queued by a task
/// runs in the same drain.
#[derive(Clone, Default)]
pub struct TaskQueue {
    inner: Arc<Mutex<VecDeque<TaskFn>>>,
}

impl TaskQueue {
    /// C `obs_queue_task`'s enqueue side (`deque_push_back`).
    pub fn queue(&self, task: TaskFn) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(task);
    }

    /// C `execute_graphics_tasks` (R21): pop FIFO, run **outside** the
    /// lock, repeat until empty (tasks queued during the drain run in the
    /// same drain).
    fn drain(&self) {
        loop {
            let task = self
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front();
            let Some(task) = task else { break };
            // The C mutex is released here (a task may queue another).
            task();
        }
    }
}

/// The resolved-encoder outcome of a ready-list entry (R23/R25).
pub enum ResolvedEncoder {
    /// C: the weak ref resolved to NULL — the encoder died (skipped; the
    /// ready list is still cleared).
    Dead,
    /// Alive, no group (C `encoder->encoder_group == NULL`).
    NoGroup,
    /// Alive with a group — the loop applies the start gate (R23).
    Group(Arc<dyn EncoderGroupGate>),
}

/// One ready-encoder-group entry (R25 `add_ready_encoder_group`: a weak
/// encoder reference, C `obs_weak_encoder_t *`). Encoders are Phase-4
/// objects; the loop resolves the weak ref during `video_sleep` and
/// applies the group gate.
pub trait ReadyEncoder: Send + Sync {
    /// C `obs_weak_encoder_get_encoder` + `obs_weak_encoder_release`
    /// (the weak ref is released right after the resolve, before the
    /// gate).
    fn resolve(&self) -> ResolvedEncoder;
}

/// The group start gate of a resolved encoder (C `encoder->encoder_group`,
/// `struct obs_encoder_group`).
pub trait EncoderGroupGate: Send + Sync {
    /// C (R23), under `group->mutex`: if
    /// `num_encoders_started >= group->encoders.num` and
    /// `start_timestamp == 0`, set `start_timestamp = video_time` (the
    /// **new** `video_time`, after the sleep). An already-set timestamp is
    /// never overwritten.
    fn try_start(&self, video_time: u64);
}

/// The concrete encoder group with C's gate arithmetic. The Phase-4
/// encoder objects drive `num_encoders_started`; the P2-10 scope (and the
/// vectors' `enc_group` command) sets the counters directly.
#[derive(Debug)]
pub struct EncoderGroup {
    state: Mutex<GroupState>,
}

#[derive(Debug)]
struct GroupState {
    num_encoders: u32,
    num_encoders_started: u32,
    start_timestamp: u64,
}

impl EncoderGroup {
    /// A group of `num_encoders` encoders, none started (C
    /// `group->encoders.num`).
    #[must_use]
    pub fn new(num_encoders: u32) -> Self {
        Self {
            state: Mutex::new(GroupState {
                num_encoders,
                num_encoders_started: 0,
                start_timestamp: 0,
            }),
        }
    }

    /// C `group->num_encoders_started` (the Phase-4 encoder start path /
    /// the vectors' `enc_group` field).
    pub fn set_started(&self, num_encoders_started: u32) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .num_encoders_started = num_encoders_started;
    }

    /// C `group->start_timestamp` write (the vectors' `enc_group` reset —
    /// `start_ts 0` re-arms the gate).
    pub fn set_start_timestamp(&self, start_timestamp: u64) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .start_timestamp = start_timestamp;
    }

    /// C `group->start_timestamp` read (the vectors' `group_ts`).
    #[must_use]
    pub fn start_timestamp(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .start_timestamp
    }
}

impl EncoderGroupGate for EncoderGroup {
    fn try_start(&self, video_time: u64) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // C: `num_encoders_started >= encoders.num && !start_timestamp`.
        if st.num_encoders_started >= st.num_encoders && st.start_timestamp == 0 {
            st.start_timestamp = video_time;
        }
    }
}

/// C `struct obs_graphics_context` (`obs-internal.h` line 589): the loop
/// context — `ctx_new INTERVAL [LAST_TIME]` creates it; the interval is
/// fixed for the thread's life (R26). `video_thread_name` (the profiler
/// root) has no Rust counterpart here; see
/// [`graphics_thread_profiler_name`].
#[derive(Debug, Clone)]
pub struct GraphicsContext {
    /// C `last_time` — the previous frame's tick time (R04).
    pub last_time: u64,
    /// C `interval` — the frame interval (`context->interval`; the loop
    /// passes it to `video_sleep`).
    pub interval: u64,
    /// C `frame_time_total_ns` (R22 accumulator).
    pub frame_time_total_ns: u64,
    /// C `fps_total_ns` (R22 accumulator).
    pub fps_total_ns: u64,
    /// C `fps_total_frames` (C `uint32_t`; R22 accumulator).
    pub fps_total_frames: u32,
}

impl GraphicsContext {
    fn new(interval: u64) -> Self {
        Self {
            last_time: 0,
            interval,
            frame_time_total_ns: 0,
            fps_total_ns: 0,
            fps_total_frames: 0,
        }
    }
}

/// One video mix (C `struct obs_core_video_mix`, P2-10 subset: the
/// activity latches, the texture rotation and the two vframe-info
/// buffers — the render-pipeline fields (copy surfaces, encode queues,
/// textures) land with Phase 3). The activity counters are `Atomic`s: C
/// `volatile long`, written by the consumer threads, read once per frame
/// (S-058 §7).
pub struct Mix {
    view_present: bool,
    video: Arc<dyn VideoOutputStopped>,
    /// C `raw_active` (`volatile long`; `> 0` = active, R02 — negative
    /// and zero both mean inactive).
    raw_active: AtomicI64,
    /// C `gpu_encoder_active`.
    gpu_encoder_active: AtomicI64,
    /// C `raw_was_active` latch (R02).
    raw_was_active: bool,
    /// C `gpu_was_active` latch.
    gpu_was_active: bool,
    /// C `was_active` latch.
    was_active: bool,
    /// C `cur_texture` (0/1; R11 rotates it every rendered frame).
    cur_texture: i32,
    /// C `texture_rendered` (R02 base reset clears it).
    texture_rendered: bool,
    /// C `texture_converted` (R02 base reset clears it; Q-2: only the
    /// base reset clears it — Phase 3).
    texture_converted: bool,
    /// C `textures_copied[NUM_TEXTURES]` (R02 raw rising edge clears).
    textures_copied: [bool; NUM_TEXTURES],
    /// C `vframe_info_buffer` (the raw consumer's delivery tokens, R23).
    vframe_info_buffer: VecDeque<VframeInfo>,
    /// C `vframe_info_buffer_gpu`.
    vframe_info_buffer_gpu: VecDeque<VframeInfo>,
}

impl Mix {
    fn new(view_present: bool, video: Arc<dyn VideoOutputStopped>) -> Self {
        Self {
            view_present,
            video,
            raw_active: AtomicI64::new(0),
            gpu_encoder_active: AtomicI64::new(0),
            raw_was_active: false,
            gpu_was_active: false,
            was_active: false,
            cur_texture: 0,
            texture_rendered: false,
            texture_converted: false,
            textures_copied: [false; NUM_TEXTURES],
            vframe_info_buffer: VecDeque::new(),
            vframe_info_buffer_gpu: VecDeque::new(),
        }
    }

    /// C `video->raw_active = N` (the runner's `mix_active NAME RAW GPU`;
    /// the consumer threads write it — `> 0` means active, R02).
    pub fn set_raw_active(&self, value: i64) {
        self.raw_active.store(value, Ordering::SeqCst);
    }

    /// C `video->gpu_encoder_active = N`.
    pub fn set_gpu_active(&self, value: i64) {
        self.gpu_encoder_active.store(value, Ordering::SeqCst);
    }

    /// C `video->raw_was_active` (the latch R02 stored; `video_sleep`
    /// pushes vframe tokens to the buffer this latch selected).
    #[must_use]
    pub fn raw_was_active(&self) -> bool {
        self.raw_was_active
    }

    /// C `video->gpu_was_active`.
    #[must_use]
    pub fn gpu_was_active(&self) -> bool {
        self.gpu_was_active
    }

    /// C `video->was_active`.
    #[must_use]
    pub fn was_active(&self) -> bool {
        self.was_active
    }

    /// C `video->cur_texture` (the runner's `mix_dump` field).
    #[must_use]
    pub fn cur_texture(&self) -> i32 {
        self.cur_texture
    }

    /// C `video->texture_rendered`.
    #[must_use]
    pub fn texture_rendered(&self) -> bool {
        self.texture_rendered
    }

    /// C `video->texture_converted`.
    #[must_use]
    pub fn texture_converted(&self) -> bool {
        self.texture_converted
    }

    /// C `video->textures_copied[]`.
    #[must_use]
    pub fn textures_copied(&self) -> [bool; NUM_TEXTURES] {
        self.textures_copied
    }

    /// The vframe-info tokens of one buffer (the runner's `vframes=` /
    /// `vframes_gpu=` counts + the `vframe_push`/`vframe_clear` entries).
    #[must_use]
    pub fn vframes(&self, which: VframeBuffer) -> Vec<VframeInfo> {
        match which {
            VframeBuffer::Raw => self.vframe_info_buffer.iter().copied().collect(),
            VframeBuffer::Gpu => self.vframe_info_buffer_gpu.iter().copied().collect(),
        }
    }
}

/// The graphics-thread core (C `obs_core_video` + the `obs_core_data`
/// fields the loop touches + the [`GraphicsContext`]): the frame loop, its
/// mixes, callbacks, sources, displays, tasks and the ready-encoder-group
/// list. Timing goes through [`Clock`] only (P2-10.1).
pub struct GraphicsLoop {
    // --- C obs_core_video (P2-10 fields) ---
    /// C `video_frame_interval_ns` (the `core INTERVAL_NS` value; R04's
    /// first-tick delta and R26 read **this** one).
    video_frame_interval_ns: u64,
    /// C `video_time` — the video clock `video_sleep` advances (R23);
    /// C `obs_get_video_frame_time` returns it (P2-10.3).
    video_time: u64,
    /// C `video_fps` (R22 publication).
    video_fps: f64,
    /// C `video_avg_frame_time_ns` (R22 publication).
    video_avg_frame_time_ns: u64,
    /// C `total_frames` (C `uint32_t`; R23).
    total_frames: u32,
    /// C `lagged_frames` (C `uint32_t`; R23).
    lagged_frames: u32,
    /// C `mixes` (the mix array, `mixes_mutex`-guarded in C).
    mixes: Vec<Mix>,
    /// C `ready_encoder_groups` (R25; `encoder_group_mutex`-guarded).
    ready_encoder_groups: Vec<Arc<dyn ReadyEncoder>>,
    /// The no-view mixes the R10 erase path freed (the runner's `freed`
    /// command counts the fake `obs_free_video_mix` calls).
    freed_mixes: usize,

    // --- C obs_core_data (P2-10 fields) ---
    /// C `data.valid` (R20 gate).
    data_valid: bool,
    /// C `data.tick_callbacks` (R04; called in reverse registration
    /// order).
    tick_callbacks: Vec<TickCallback>,
    /// C `data.sources` (the UUID table; R04). The C iteration order is
    /// the hash table's (unspecified); the runner fixes it to "most
    /// recently added first" (`obsvideo_runner.c`'s `hh_uuid.next`
    /// prepend), which the vectors pin — this port ticks in **reverse
    /// registration order** to match.
    sources: Vec<Arc<dyn SourceTick>>,
    /// C `data.first_display` list (R20; list order).
    displays: Vec<Arc<dyn Display>>,
    /// C `video.tasks` (R21).
    tasks: TaskQueue,

    // --- C obs_graphics_context ---
    /// The loop context (`ctx_new`).
    context: GraphicsContext,
}

impl GraphicsLoop {
    /// C `core_reset(interval)`: a fresh core with the frame interval (the
    /// context starts with the same interval — the runner's `core` +
    /// `ctx_new` pair; [`GraphicsLoop::new_context`] overrides it like the
    /// runner's `ctx_new INTERVAL [LAST_TIME]`).
    #[must_use]
    pub fn new(video_frame_interval_ns: u64) -> Self {
        Self {
            video_frame_interval_ns,
            video_time: 0,
            video_fps: 0.0,
            video_avg_frame_time_ns: 0,
            total_frames: 0,
            lagged_frames: 0,
            mixes: Vec::new(),
            ready_encoder_groups: Vec::new(),
            freed_mixes: 0,
            data_valid: true,
            tick_callbacks: Vec::new(),
            sources: Vec::new(),
            displays: Vec::new(),
            tasks: TaskQueue::default(),
            context: GraphicsContext::new(video_frame_interval_ns),
        }
    }

    // --- getters (the C `counters` line + the obs.c API) ---

    /// C `obs->video.video_frame_interval_ns`.
    #[must_use]
    pub fn video_frame_interval(&self) -> u64 {
        self.video_frame_interval_ns
    }

    /// C `obs_get_video_frame_time` (`obs.c` line 2890): the video clock
    /// (P2-10.3).
    #[must_use]
    pub fn video_frame_time(&self) -> u64 {
        self.video_time
    }

    /// The runner's `video_time T` command: seed the video clock.
    pub fn set_video_time(&mut self, ns: u64) {
        self.video_time = ns;
    }

    /// C `obs_get_active_fps` (`obs.c`): the last published fps (R22).
    #[must_use]
    pub fn active_fps(&self) -> f64 {
        self.video_fps
    }

    /// C `obs_get_average_frame_time_ns` (`obs.c`): the last published
    /// average (R22).
    #[must_use]
    pub fn average_frame_time_ns(&self) -> u64 {
        self.video_avg_frame_time_ns
    }

    /// C `obs->video.total_frames` (R23; C `uint32_t`, wraps).
    #[must_use]
    pub fn total_frames(&self) -> u32 {
        self.total_frames
    }

    /// C `obs->video.lagged_frames` (R23).
    #[must_use]
    pub fn lagged_frames(&self) -> u32 {
        self.lagged_frames
    }

    /// The loop context (the runner's `loop ->` line prints its fields).
    #[must_use]
    pub fn context(&self) -> &GraphicsContext {
        &self.context
    }

    /// C `ctx_new INTERVAL [LAST_TIME]`: a fresh context (the runner
    /// memsets it; `last_time` defaults to 0).
    pub fn new_context(&mut self, interval: u64, last_time: u64) {
        self.context = GraphicsContext {
            interval,
            last_time,
            ..GraphicsContext::new(interval)
        };
    }

    /// C `obs->data.valid = V` (the runner's `data_valid` command).
    pub fn set_data_valid(&mut self, valid: bool) {
        self.data_valid = valid;
    }

    // --- registration ---

    /// C `mix_add NAME HASVIEW ...`: add a mix. `view` = `mix->view !=
    /// NULL` (R10: a mix without a view is freed, not rendered); `video`
    /// is the mix's video output (C `mix->video`, the R24 `stopped()`
    /// source). Returns the mix index.
    pub fn add_mix(&mut self, view: bool, video: Arc<dyn VideoOutputStopped>) -> usize {
        self.mixes.push(Mix::new(view, video));
        self.mixes.len() - 1
    }

    /// The mix array (R10 iteration order = array order).
    #[must_use]
    pub fn mixes(&self) -> &[Mix] {
        &self.mixes
    }

    /// C `obs_register_tick_callback` (the runner's `cb_add tick`): the
    /// callback runs in **reverse** registration order (R04).
    pub fn add_tick_callback(&mut self, callback: TickCallback) {
        self.tick_callbacks.push(callback);
    }

    /// C source registration for the tick walk (the runner's `source_add
    /// NAME [removed]`).
    pub fn add_source(&mut self, source: Arc<dyn SourceTick>) {
        self.sources.push(source);
    }

    /// C `obs_display_create` (the runner's `display_add`): rendered in
    /// list order when `data.valid` (R20).
    pub fn add_display(&mut self, display: Arc<dyn Display>) {
        self.displays.push(display);
    }

    /// C `video->tasks` (the runner's `task_add`; R21): the queue a task
    /// closure can hold a [`TaskQueue::clone`] of to queue from inside a
    /// running task.
    #[must_use]
    pub fn tasks(&self) -> &TaskQueue {
        &self.tasks
    }

    /// C `add_ready_encoder_group` (R25): take a weak encoder reference
    /// and append it under `encoder_group_mutex`; `video_sleep` resolves
    /// and clears the list (R23).
    pub fn add_ready_encoder_group(&mut self, encoder: Arc<dyn ReadyEncoder>) {
        self.ready_encoder_groups.push(encoder);
    }

    /// The no-view mixes the R10 erase path freed (the runner's `freed`
    /// command).
    #[must_use]
    pub fn freed_mixes(&self) -> usize {
        self.freed_mixes
    }

    // --- the loop (R01) ---

    /// C `obs_graphics_thread_loop(context)` (line 1094): one frame, in
    /// the R01 order; returns `!stop_requested()` (R24 — `false` ends the
    /// thread; **Q-1**: with no mixes that is vacuously `true` on the very
    /// first frame). All timing goes through `clock` (P2-10.1).
    pub fn frame(&mut self, clock: &dyn Clock) -> bool {
        // R01 step 0: the frame-start clock read (C `frame_start`).
        let frame_start = clock.now_ns();

        // (1) R02: update the active-state latches.
        self.update_active_states();

        // (2) R01: `gs_begin_frame` in the graphics context — the graphics
        // device (Phase 3); inert here (the source-profiler hooks of R01
        // are inert too: this crate has no profiler).

        // (3) R04: tick (the context remembers `last_time`).
        self.context.last_time = self.tick_sources(self.video_time, self.context.last_time);

        // (4) R10: render all mixes in array order (no-view mixes are
        // freed and erased).
        self.output_frames();

        // (5) R20: render the displays.
        self.render_displays();

        // (6) R21: execute the graphics tasks.
        self.tasks.drain();

        // (7) R22: the frame time, measured **before** sleeping.
        let frame_time_ns = clock.now_ns().wrapping_sub(frame_start);

        // (8) R23: sleep + the counters + the vframe tokens + the groups.
        self.video_sleep(clock);

        // (9) R22: the statistics accumulators (both **after** the sleep).
        self.context.frame_time_total_ns =
            self.context.frame_time_total_ns.wrapping_add(frame_time_ns);
        self.context.fps_total_ns = self
            .context
            .fps_total_ns
            .wrapping_add(self.video_time.wrapping_sub(self.context.last_time));
        self.context.fps_total_frames = self.context.fps_total_frames.wrapping_add(1);

        if self.context.fps_total_ns >= 1_000_000_000 {
            let frames = self.context.fps_total_frames;
            self.video_fps = frames as f64 / (self.context.fps_total_ns as f64 / 1e9);
            self.video_avg_frame_time_ns = self.context.frame_time_total_ns / u64::from(frames);
            self.context.frame_time_total_ns = 0;
            self.context.fps_total_ns = 0;
            self.context.fps_total_frames = 0;
        }

        // (10) R24: `!stop_requested()` (Q-1: no mixes -> `false`).
        !self.stop_requested()
    }

    /// C `obs_graphics_thread` (R26, line 1160): the thread entry minus
    /// the Windows message pump / macOS autorelease pool (not vectored) —
    /// snapshot the interval, seed `video_time` from the clock, build the
    /// context and run [`GraphicsLoop::frame`] until it reports stop.
    /// (The C thread-name set + profiler-root registration have no Rust
    /// counterpart yet; the root name is
    /// [`graphics_thread_profiler_name`].)
    pub fn graphics_thread(&mut self, clock: &dyn Clock) {
        let interval = self.video_frame_interval_ns; // read once (R26)
        self.video_time = clock.now_ns();
        self.context = GraphicsContext::new(interval);
        while self.frame(clock) {}
    }

    // --- the per-step ports ---

    /// C `update_active_states` + `update_active_state` (R02): under the
    /// mixes mutex (single-owner here), for every mix:
    /// `raw_active = raw_active_counter > 0`, `gpu_active =
    /// gpu_encoder_active_counter > 0`, `active = raw || gpu`; the three
    /// rising edges reset (base: `texture_rendered`/`texture_converted`
    /// false, the raw vframe buffer freed, `cur_texture = 0`; raw:
    /// `textures_copied[]` cleared + the raw buffer freed; gpu: the gpu
    /// buffer freed); then the three latches are stored. Falling edges
    /// clear nothing.
    fn update_active_states(&mut self) {
        for mix in &mut self.mixes {
            let raw_was_active = mix.raw_was_active;
            let gpu_was_active = mix.gpu_was_active;
            let was_active = mix.was_active;

            let raw_active = mix.raw_active.load(Ordering::SeqCst) > 0;
            let gpu_active = mix.gpu_encoder_active.load(Ordering::SeqCst) > 0;
            let active = raw_active || gpu_active;

            // C `clear_base_frame_data` (line 936).
            if !was_active && active {
                mix.texture_rendered = false;
                mix.texture_converted = false;
                mix.vframe_info_buffer.clear();
                mix.cur_texture = 0;
            }
            // C `clear_raw_frame_data` (line 944).
            if !raw_was_active && raw_active {
                mix.textures_copied = [false; NUM_TEXTURES];
                mix.vframe_info_buffer.clear();
            }
            // C `clear_gpu_frame_data` (line 950).
            if !gpu_was_active && gpu_active {
                mix.vframe_info_buffer_gpu.clear();
            }

            mix.gpu_was_active = gpu_active;
            mix.raw_was_active = raw_active;
            mix.was_active = active;
        }
    }

    /// C `tick_sources` (line 32, R04): the first-ever tick reports
    /// exactly one interval (`last_time == 0` → `cur_time - interval`,
    /// wrapping `u64`); `seconds` is the `f64` delta over 1e9 converted to
    /// `f32`; the tick callbacks run in **reverse** registration order;
    /// then the sources are snapshotted (every non-removed source — the
    /// C walk takes a reference under `sources_mutex`) and ticked while
    /// re-checking `removed` (a source removed between snapshot and tick
    /// is skipped). Returns the new `last_time` (= `cur_time`).
    fn tick_sources(&mut self, cur_time: u64, last_time: u64) -> u64 {
        let mut last_time = last_time;
        if last_time == 0 {
            // C: `cur_time - obs->video.video_frame_interval_ns` — the
            // **core** interval (wrapping u64 arithmetic).
            last_time = cur_time.wrapping_sub(self.video_frame_interval_ns);
        }
        let delta_time = cur_time.wrapping_sub(last_time);
        let seconds = (delta_time as f64 / 1e9) as f32;

        // The tick callbacks (C holds `draw_callbacks_mutex` across the
        // calls — callbacks must not add/remove callbacks; single-owner
        // port, no lock).
        for callback in self.tick_callbacks.iter().rev() {
            callback(seconds);
        }

        // The source snapshot (C `sources_to_tick`: the UUID-table walk
        // takes a reference on every non-removed source; this port ticks
        // in reverse registration order — the runner's fixed order, see
        // the `sources` field doc).
        let snapshot: Vec<Arc<dyn SourceTick>> = self
            .sources
            .iter()
            .rev()
            .filter(|source| !source.removed())
            .cloned()
            .collect();

        for source in snapshot {
            // The recheck: removal between snapshot and tick skips it.
            if !source.removed() {
                source.video_tick(seconds);
            }
            // (C releases the reference here — the `Arc` drops.)
        }

        cur_time
    }

    /// C `output_frames` (R10): for each mix in array order — a mix with
    /// a view runs `output_frame`; a mix without one is freed, erased from
    /// the array and the walk continues with the same index.
    fn output_frames(&mut self) {
        let mut index = 0;
        while index < self.mixes.len() {
            if self.mixes[index].view_present {
                self.output_frame(index);
                index += 1;
            } else {
                // C: `obs_free_video_mix(mix); da_erase(mixes, i); i--;`.
                self.mixes.remove(index);
                self.freed_mixes += 1;
            }
        }
    }

    /// C `output_frame` (R11) — the loop-state arithmetic only: the
    /// render steps (`render_video` R12–R15, `stage_output_texture`/
    /// `download_frame` R16, `output_video_data` R17, the GPU hand-off
    /// R18) are the graphics pipeline (Phase 3) and inert here, so
    /// `frame_ready` never becomes true and no vframe token is popped.
    /// The texture rotation happens for every rendered mix (C:
    /// `if (++cur_texture == NUM_TEXTURES) cur_texture = 0`).
    fn output_frame(&mut self, index: usize) {
        let mix = &mut self.mixes[index];
        // C: `cur = cur_texture; prev = (cur == 0) ? NUM_TEXTURES - 1 :
        // cur - 1` — `prev` feeds `download_frame` (Phase 3).
        let cur = mix.cur_texture;
        let _prev = if cur == 0 {
            NUM_TEXTURES as i32 - 1
        } else {
            cur - 1
        };
        // R12–R18: inert (graphics device, Phase 3).
        mix.cur_texture = if cur + 1 == NUM_TEXTURES as i32 {
            0
        } else {
            cur + 1
        };
    }

    /// C `render_displays` (R20): `!data.valid` → nothing (no context
    /// switch); otherwise enter the context (inert) and render every
    /// display in list order.
    fn render_displays(&mut self) {
        if !self.data_valid {
            return;
        }
        for display in &self.displays {
            display.render();
        }
    }

    /// C `video_sleep` (line 805, R23). The sleep branch is selected from
    /// the clock (the `os_sleepto_ns` contract — see the module docs):
    /// deadline ahead → `sleep_until` + `count = 1`; otherwise the clamped
    /// catch-up `count = clamped / interval` with `lagged_frames +=
    /// count - 1`. Then the `vframe_info { timestamp = cur (pre-update),
    /// count }` tokens go to the ready-encoder-group gate (R23: the
    /// **new** `video_time`) and to every active mix's buffer (one frame
    /// of latency — frame N's token is consumed by frame N+1, Phase 3).
    fn video_sleep(&mut self, clock: &dyn Clock) {
        let cur_time = self.video_time;
        let interval = self.context.interval;
        let target = cur_time.wrapping_add(interval);

        // C: `os_sleepto_ns(t)` — false exactly when `t < now` at entry
        // (the real `os_sleepto_ns` reads `current` first); the loop
        // reconstructs the same branch from the clock (module docs).
        let now = clock.now_ns();
        let count;
        if now < target {
            clock.sleep_until(target);
            self.video_time = target;
            count = 1_i64;
        } else {
            // C: `diff = (i64)(now - cur)` — a clock **behind** `cur` is
            // negative (the bit reinterpretation of the wrapping u64
            // difference); `clamped = max(diff, interval)`;
            // `count = clamped / interval`. `interval == 0` divides by
            // zero in C (SIGFPE) — Rust panics (the same crash class).
            let udiff = now.wrapping_sub(cur_time);
            let diff = udiff as i64;
            let clamped = if diff > interval as i64 {
                udiff
            } else {
                interval
            };
            count = (clamped / interval) as i64;
            self.video_time = cur_time.wrapping_add(interval.wrapping_mul(count as u64));
        }

        // C: `total_frames += count; lagged_frames += count - 1` (both
        // C `uint32_t` — wrapping; `count >= 1` so `count - 1 >= 0`).
        self.total_frames = self.total_frames.wrapping_add(count as u32);
        self.lagged_frames = self.lagged_frames.wrapping_add((count - 1) as u32);

        let vframe_info = VframeInfo {
            timestamp: cur_time,
            count: count as i32,
        };

        // C: the ready-encoder-group gate (R23/R25) — resolve every weak
        // ref (dead ones are skipped), apply the group gate with the
        // **new** `video_time`, then clear the list (even for dead
        // entries).
        let ready = std::mem::take(&mut self.ready_encoder_groups);
        for encoder in ready {
            if let ResolvedEncoder::Group(group) = encoder.resolve() {
                group.try_start(self.video_time);
            }
        }

        // C: push the token to every active mix's buffer (under the mixes
        // mutex; the latches R02 stored this frame select the buffers).
        for mix in &mut self.mixes {
            if mix.raw_was_active {
                mix.vframe_info_buffer.push_back(vframe_info);
            }
            if mix.gpu_was_active {
                mix.vframe_info_buffer_gpu.push_back(vframe_info);
            }
        }
    }

    /// C `stop_requested` (line 1081, R24): true iff **every** mix's
    /// video output is stopped. **Q-1**: with no mixes the quantifier is
    /// vacuously true — the loop returns `false` after one executed frame.
    /// (C evaluates `video_output_stopped` for **every** mix — no
    /// short-circuit; the runner's fake counts the calls, so the port
    /// matches that observable.)
    fn stop_requested(&self) -> bool {
        let mut success = true;
        for mix in &self.mixes {
            if !mix.video.stopped() {
                success = false;
            }
        }
        success
    }
}

/// C `obs_graphics_thread`'s profiler-root name (R26):
/// `"obs_graphics_thread(%g\u{a0}ms)"` with the interval in **milliseconds**
/// formatted C-`%g` (6 significant digits, `%e` style for exponents below
/// -4 or at/above 6, trailing zeros stripped) and the NBSP (U+00A0) before
/// `ms` exactly as the C format string. Vector `24_thread_entry`:
/// `obs_graphics_thread(33.3333\u{a0}ms)` for 33333333 ns.
#[must_use]
pub fn graphics_thread_profiler_name(interval_ns: u64) -> String {
    let milliseconds = interval_ns as f64 / 1e6;
    format!("obs_graphics_thread({}\u{a0}ms)", c_g_format(milliseconds))
}

/// C `printf("%g", value)` (C99 7.19.6.1: default precision 6 — `%e` style
/// when the decimal exponent is `< -4` or `>= 6`, `%f` style otherwise,
/// trailing zeros stripped **from the fractional part only**). Only the
/// non-negative domain the profiler name uses is handled (the interval is
/// a `u64`).
fn c_g_format(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    // The decimal exponent, exactly (Rust's `{:e}` gives the true one).
    let exp: i32 = format!("{:e}", value)
        .split('e')
        .nth(1)
        .and_then(|e| e.parse().ok())
        .unwrap_or(0);

    // C: the `%e` style when the exponent is `< -4` or `>= P` (P = 6).
    if !(-4..6).contains(&exp) {
        // `%e` style: 5 fractional digits (precision - 1), trailing zeros
        // stripped, the exponent with sign and at least two digits.
        let repr = format!("{:.5e}", value);
        let (mantissa, exponent) = repr.split_once('e').unwrap_or((&repr, "0"));
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        let exponent: i32 = exponent.parse().unwrap_or(0);
        format!("{mantissa}e{:+03}", exponent)
    } else {
        // `%f` style: `precision - 1 - exp` fractional digits; strip the
        // trailing zeros of the fractional part (an integer with no point
        // keeps its zeros — C strips the fractional part only).
        let decimals = usize::try_from(5 - exp).unwrap_or(0);
        let repr = format!("{:.*}", decimals, value);
        match repr.split_once('.') {
            Some((head, frac)) => {
                let frac = frac.trim_end_matches('0');
                if frac.is_empty() {
                    head.to_owned()
                } else {
                    format!("{head}.{frac}")
                }
            }
            None => repr,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU64};

    use super::*;
    use crate::clock::FakeClock;

    // ------------------------------------------------------------- fakes

    /// C fake `video_output_stopped` (line 417): `return ++stop_calls >
    /// stop_after;` — stopped once called **more than** `after` times (the
    /// runner's `stop_after NAME N`; `N = 0` stops on the first call).
    struct CountingStopped {
        calls: AtomicU64,
        after: AtomicU64,
    }

    impl CountingStopped {
        fn new(after: u64) -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicU64::new(0),
                after: AtomicU64::new(after),
            })
        }

        fn set_after(&self, after: u64) {
            self.after.store(after, Ordering::SeqCst);
        }
    }

    impl VideoOutputStopped for CountingStopped {
        fn stopped(&self) -> bool {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            call > self.after.load(Ordering::SeqCst)
        }
    }

    /// A callback that records `(name, seconds)` (the runner's `cb_add
    /// tick NAME` + `ev tick_callback NAME seconds=...` / `source_tick`).
    #[derive(Clone, Default)]
    struct TickLog(Arc<Mutex<Vec<(String, f32)>>>);

    impl TickLog {
        fn callback(&self, name: &str) -> TickCallback {
            let log = self.0.clone();
            let name = name.to_owned();
            Arc::new(move |seconds| {
                log.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((name.clone(), seconds));
            })
        }

        fn entries(&self) -> Vec<(String, f32)> {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }
    }

    /// A fake source (the runner's `source_add NAME [removed]`): records
    /// its ticks; `removed` can be flipped by another source's tick (the
    /// runner's `source_removes R TARGET` scripts the snapshot/recheck
    /// edge).
    struct TestSource {
        name: String,
        removed: AtomicBool,
        log: TickLog,
        peers: Mutex<Vec<Arc<TestSource>>>,
        /// When set, this source's tick removes every peer in `peers`
        /// (the `source_removes` shape).
        removes: AtomicBool,
        ticks: AtomicU64,
    }

    impl TestSource {
        fn new(name: &str, log: TickLog) -> Arc<Self> {
            Arc::new(Self {
                name: name.to_owned(),
                removed: AtomicBool::new(false),
                log,
                peers: Mutex::new(Vec::new()),
                removes: AtomicBool::new(false),
                ticks: AtomicU64::new(0),
            })
        }

        fn set_removed(&self) {
            self.removed.store(true, Ordering::SeqCst);
        }

        fn removes_peers(&self) {
            self.removes.store(true, Ordering::SeqCst);
        }

        fn tick_count(&self) -> u64 {
            self.ticks.load(Ordering::SeqCst)
        }
    }

    impl SourceTick for TestSource {
        fn video_tick(&self, seconds: f32) {
            self.ticks.fetch_add(1, Ordering::SeqCst);
            self.log
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((self.name.clone(), seconds));
            if self.removes.load(Ordering::SeqCst) {
                for peer in self.peers.lock().unwrap_or_else(|e| e.into_inner()).iter() {
                    peer.set_removed();
                }
            }
        }

        fn removed(&self) -> bool {
            self.removed.load(Ordering::SeqCst)
        }
    }

    /// A fake display (the runner's `display_add NAME`): records renders.
    #[derive(Clone, Default)]
    struct DisplayLog(Arc<Mutex<Vec<String>>>);

    struct TestDisplay {
        name: String,
        log: DisplayLog,
    }

    impl TestDisplay {
        fn new(name: &str, log: DisplayLog) -> Arc<Self> {
            Arc::new(Self {
                name: name.to_owned(),
                log,
            })
        }
    }

    impl Display for TestDisplay {
        fn render(&self) {
            self.log
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(self.name.clone());
        }
    }

    /// A fake weak-encoder ready entry (the runner's `enc_add` +
    /// `enc_set NAME dead 1` + `ready_group`).
    struct FakeWeakEncoder {
        dead: AtomicBool,
        group: Option<Arc<EncoderGroup>>,
    }

    impl FakeWeakEncoder {
        fn new(group: Option<Arc<EncoderGroup>>) -> Arc<Self> {
            Arc::new(Self {
                dead: AtomicBool::new(false),
                group,
            })
        }

        fn set_dead(&self, dead: bool) {
            self.dead.store(dead, Ordering::SeqCst);
        }
    }

    impl ReadyEncoder for FakeWeakEncoder {
        fn resolve(&self) -> ResolvedEncoder {
            if self.dead.load(Ordering::SeqCst) {
                return ResolvedEncoder::Dead;
            }
            match &self.group {
                Some(group) => ResolvedEncoder::Group(group.clone()),
                None => ResolvedEncoder::NoGroup,
            }
        }
    }

    // ------------------------------------------------- vector 12 (R23)

    /// Vector `12_timing_lag` in full: the `video_sleep` arithmetic —
    /// on time (`count = 1`), the clamp-to-one edges (late by 0, clock
    /// **behind** `video_time`), the catch-up counts (250 ns of a 100 ns
    /// interval → 2, 999 → 9, exactly 3 intervals → 3 + the earlier
    /// frames). Every `loop ->` / `counters` expectation is the committed
    /// C trace.
    #[test]
    fn vector_12_timing_lag() {
        let mut loop_state = GraphicsLoop::new(100);
        loop_state.new_context(100, 0);
        let video = CountingStopped::new(100);
        loop_state.add_mix(true, video);
        let clock = FakeClock::new(1000);
        loop_state.set_video_time(1000);

        // "--- on time: the clock jumps to the deadline"
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 1000, 0, 100, 1);
        assert_counters(&loop_state, 1, 0, 1100, 0.0, 0, 1);

        // "--- late by 0 (the clock is at the frame start): count clamps
        // to 1"
        clock.set_now(1100);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 1100, 0, 200, 2);
        assert_counters(&loop_state, 2, 0, 1200, 0.0, 0, 1);

        // "--- late by 250ns of a 100ns interval -> 2 intervals elapsed"
        clock.set_now(1450);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 1200, 0, 400, 3);
        assert_counters(&loop_state, 4, 1, 1400, 0.0, 0, 1);

        // "--- late by 999 -> 9 intervals"
        clock.set_now(2300);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 1400, 0, 1300, 4);
        assert_counters(&loop_state, 13, 9, 2300, 0.0, 0, 1);

        // "--- exactly 3 intervals late"
        clock.set_now(2900);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 2300, 0, 1900, 5);
        assert_counters(&loop_state, 19, 14, 2900, 0.0, 0, 1);

        // "--- clock behind video_time (negative difference) clamps to
        // one interval"
        clock.set_now(10);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 2900, 0, 2000, 6);
        assert_counters(&loop_state, 20, 14, 3000, 0.0, 0, 1);

        // "--- explicit sequence of sleep results: ok, fail, ok (the
        // scripted outcomes coincide with the clock comparison — the fail
        // frame's diff is 0, so the clamp yields the same count 1)"
        clock.set_now(3000);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 3000, 0, 2100, 7);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 3100, 0, 2200, 8);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 3200, 0, 2300, 9);
        assert_counters(&loop_state, 23, 14, 3300, 0.0, 0, 1);
    }

    // ------------------------------------------------- vector 13 (R22)

    /// Vector `13_fps_stats` in full: the R22 accumulators — nothing
    /// published below 1 s, the publication at the crossing frame (the
    /// accumulators zero **after** publishing), the reset, and the lagging
    /// second (the vector's exact `fps=2 avg_frame_time_ns=4`).
    #[test]
    fn vector_13_fps_stats() {
        let interval = 250_000_000_u64;
        let mut loop_state = GraphicsLoop::new(interval);
        loop_state.new_context(interval, 0);
        let video = CountingStopped::new(100);
        loop_state.add_mix(true, video);
        let clock = FakeClock::new(1_000_000_000);
        clock.set_step(7); // the runner's `clock_step 7`: 7 ns per read
        loop_state.set_video_time(1_000_000_000);

        // "--- three frames: below 1 s, nothing published"
        for _ in 0..3 {
            assert!(loop_state.frame(&clock));
        }
        assert_line(&loop_state, 1_500_000_000, 21, 750_000_000, 3);
        assert_counters(&loop_state, 3, 0, 1_750_000_000, 0.0, 0, 1);

        // "--- fourth frame crosses 1 s: publish + reset"
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 1_750_000_000, 0, 0, 0);
        assert_counters(&loop_state, 4, 0, 2_000_000_000, 4.0, 7, 1);

        // "--- accumulators reset; next frames start a new second"
        for _ in 0..2 {
            assert!(loop_state.frame(&clock));
        }
        assert_line(&loop_state, 2_250_000_000, 14, 500_000_000, 2);
        assert_counters(&loop_state, 6, 0, 2_500_000_000, 4.0, 7, 1);

        // "--- a lagging second: the clock jumps to 3 s, video_time back
        // to 2 s, step 0: diff = 1 s = 4 intervals"
        clock.set_step(0);
        clock.set_now(3_000_000_000);
        loop_state.set_video_time(2_000_000_000);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 2_000_000_000, 0, 0, 0);
        assert_counters(&loop_state, 10, 3, 3_000_000_000, 2.0, 4, 1);
    }

    // --------------------------------------- vector 11 (Q-1, R24, R10)

    /// Vector `11_stop_and_empty`: **Q-1** (no mixes → the loop returns
    /// `false` after one executed frame — the tick still runs), the R24
    /// stop transitions (the runner's call-count fake), the R10 no-view
    /// free-and-erase and the R20 `data.valid` gate.
    #[test]
    fn vector_11_stop_and_empty() {
        let mut loop_state = GraphicsLoop::new(1000);
        loop_state.new_context(1000, 0);
        let clock = FakeClock::new(5000);
        loop_state.set_video_time(5000);
        let ticks = TickLog::default();
        loop_state.add_tick_callback(ticks.callback("T"));

        // "--- no mixes: one frame is still executed, then the loop
        // reports stop (Q-1)"
        assert!(!loop_state.frame(&clock));
        assert_line(&loop_state, 5000, 0, 1000, 1);
        // The tick ran with exactly one interval of seconds (R04: the
        // first-ever tick; the f32 conversion — the vector prints
        // `seconds=9.99999997e-07`).
        assert_eq!(
            ticks.entries(),
            vec![("T".to_owned(), (1000.0_f64 / 1e9) as f32)]
        );

        // "--- two mixes: A keeps running (stop_after 5), B already
        // stopped (stop_after 0)"
        let a = CountingStopped::new(5);
        let b = CountingStopped::new(0);
        loop_state.add_mix(true, a.clone());
        loop_state.add_mix(true, b);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 6000, 0, 2000, 2);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 7000, 0, 3000, 3);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 8000, 0, 4000, 4);

        // "--- all stopped again (A's threshold drops to 0)"
        a.set_after(0);
        assert!(!loop_state.frame(&clock));
        assert_line(&loop_state, 9000, 0, 5000, 5);

        // "--- a mix that lost its view is freed by the render pass and
        // removed; the others still render"
        let c = CountingStopped::new(9);
        let d = CountingStopped::new(9);
        loop_state.add_mix(false, c); // no view
        loop_state.add_mix(true, d);
        a.set_after(9);
        assert_eq!(loop_state.mixes().len(), 4);
        assert!(loop_state.frame(&clock));
        assert_line(&loop_state, 10000, 0, 6000, 6);
        assert_eq!(loop_state.mixes().len(), 3); // the no-view mix erased
        assert_eq!(loop_state.freed_mixes(), 1);

        // "--- data.valid=0 skips display rendering"
        let displays = DisplayLog::default();
        loop_state.add_display(TestDisplay::new("disp1", displays.clone()));
        loop_state.set_data_valid(false);
        assert!(loop_state.frame(&clock));
        assert!(displays.0.lock().unwrap().is_empty());
        loop_state.set_data_valid(true);
        assert!(loop_state.frame(&clock));
        assert_eq!(
            displays.0.lock().unwrap().as_slice(),
            ["disp1".to_owned()].as_slice()
        );
    }

    // ------------------------------------------------- vector 23 (R25)

    /// Vector `23_encoder_groups`: the R23 group gate — incomplete group
    /// (1 of 2 started) stays 0; the first complete frame sets
    /// `start_timestamp` to the **new** `video_time`; an already-set
    /// timestamp is not overwritten; a dead weak ref is skipped and the
    /// list still cleared; a groupless encoder is ignored.
    #[test]
    fn vector_23_encoder_groups() {
        let mut loop_state = GraphicsLoop::new(1000);
        loop_state.new_context(1000, 0);
        let video = CountingStopped::new(1000);
        loop_state.add_mix(true, video);
        let clock = FakeClock::new(1000);
        loop_state.set_video_time(1000);

        let group = Arc::new(EncoderGroup::new(2));
        group.set_started(1);
        let g1 = FakeWeakEncoder::new(Some(group.clone()));
        let g2 = FakeWeakEncoder::new(Some(group.clone()));
        loop_state.add_ready_encoder_group(g1.clone());

        // "--- group not complete (1 of 2 started): timestamp stays 0"
        assert!(loop_state.frame(&clock));
        assert_eq!(group.start_timestamp(), 0);

        // "--- both started: the first frame after registration sets it
        // to video_time after the sleep (vt 2000 -> 3000)"
        group.set_started(2);
        loop_state.add_ready_encoder_group(g2.clone());
        assert!(loop_state.frame(&clock));
        assert_eq!(group.start_timestamp(), 3000);

        // "--- already set: not overwritten"
        loop_state.add_ready_encoder_group(g1.clone());
        assert!(loop_state.frame(&clock));
        assert_eq!(group.start_timestamp(), 3000);

        // "--- a dead weak reference is skipped and the list still
        // cleared"
        group.set_start_timestamp(0); // the vector's `enc_group ... 0` reset
        loop_state.add_ready_encoder_group(g1.clone());
        g1.set_dead(true);
        assert!(loop_state.frame(&clock));
        assert_eq!(group.start_timestamp(), 0);
        g1.set_dead(false);

        // "--- an encoder without a group is ignored"
        let s1 = FakeWeakEncoder::new(None);
        loop_state.add_ready_encoder_group(s1);
        assert!(loop_state.frame(&clock));
        assert_eq!(group.start_timestamp(), 0);
        // The ready list was cleared on every frame (R23 `da_clear`).
        assert!(loop_state.ready_encoder_groups.is_empty());
    }

    // ------------------------------------------------- vector 24 (R26)

    /// Vector `24_thread_entry`: `obs_graphics_thread` — the interval
    /// snapshot, `video_time = now`, the context, the loop until stop;
    /// every tick reports exactly one interval (`seconds=0.0333333313`);
    /// the second run uses a fresh core (the runner's `core` resets
    /// everything) and the wrapping first-tick delta (clock 5 < interval).
    #[test]
    fn vector_24_thread_entry() {
        let mut loop_state = GraphicsLoop::new(33_333_333);
        let clock = FakeClock::new(777_000_000);
        let video = CountingStopped::new(2);
        loop_state.add_mix(true, video);
        let ticks = TickLog::default();
        loop_state.add_tick_callback(ticks.callback("T"));

        loop_state.graphics_thread(&clock);

        // Three frames: the stop fires on the 3rd `video_output_stopped`
        // call (`> 2`); video_time 777000000 + 3*33333333.
        assert_eq!(loop_state.total_frames(), 3);
        assert_eq!(loop_state.video_frame_time(), 876_999_999);
        assert_eq!(loop_state.video_frame_time(), 876_999_999);
        // Every tick reported exactly one interval (the first-ever tick:
        // last_time 0 -> cur - interval; the f32 conversion).
        let expected = (33_333_333.0_f64 / 1e9) as f32;
        assert_eq!(ticks.entries(), vec![("T".to_owned(), expected); 3]);
        // The profiler-root name (R26, `%g` + NBSP).
        assert_eq!(
            graphics_thread_profiler_name(33_333_333),
            "obs_graphics_thread(33.3333\u{a0}ms)"
        );

        // "--- a second thread with a fresh core and a different
        // interval" (the runner's `core 16666667` reset: a fresh loop)
        let mut second = GraphicsLoop::new(16_666_667);
        let clock2 = FakeClock::new(5);
        let video2 = CountingStopped::new(1);
        second.add_mix(true, video2);
        second.graphics_thread(&clock2);
        assert_eq!(second.total_frames(), 2);
        assert_eq!(second.video_frame_time(), 33_333_339);
        assert_eq!(
            graphics_thread_profiler_name(16_666_667),
            "obs_graphics_thread(16.6667\u{a0}ms)"
        );
    }

    // ------------------------------------------------- vector 10 (R01)

    /// Vector `10_frame_basic` (the loop-observable part): the R01 order
    /// — reverse tick callbacks, source ticks (most recent first, removed
    /// sources skipped), the display pass, the task drain, the sleep; the
    /// default `stop_after 0` mix makes the frame report stop (the
    /// runner's mix fake starts with `stop_after = 0`).
    #[test]
    fn vector_10_frame_basic() {
        let interval = 16_666_667_u64;
        let mut loop_state = GraphicsLoop::new(interval);
        loop_state.new_context(interval, 0);
        loop_state.set_video_time(1_000_000_000);
        let clock = FakeClock::new(1_000_000_000);

        let ticks = TickLog::default();
        loop_state.add_tick_callback(ticks.callback("T1"));
        loop_state.add_tick_callback(ticks.callback("T2"));

        let s1 = TestSource::new("S1", ticks.clone());
        let s2 = TestSource::new("S2", ticks.clone());
        let s3 = TestSource::new("S3", ticks.clone());
        s3.set_removed(); // `source_add S3 removed`
        loop_state.add_source(s1.clone());
        loop_state.add_source(s2.clone());
        loop_state.add_source(s3.clone());

        let displays = DisplayLog::default();
        loop_state.add_display(TestDisplay::new("disp1", displays.clone()));
        loop_state.add_display(TestDisplay::new("disp2", displays.clone()));

        let tasks_run = Arc::new(AtomicU64::new(0));
        for _ in 0..2 {
            let counter = tasks_run.clone();
            loop_state.tasks().queue(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }));
        }

        // The runner's mix fake: `stop_after` defaults to 0 -> the mix is
        // stopped on the first `video_output_stopped` call -> the frame
        // reports stop (Q-1's mechanism, with one mix present).
        let video = CountingStopped::new(0);
        loop_state.add_mix(true, video);

        assert!(!loop_state.frame(&clock));
        assert_line(&loop_state, 1_000_000_000, 0, 16_666_667, 1);
        assert_counters(&loop_state, 1, 0, 1_016_666_667, 0.0, 0, 1);

        // The tick callbacks run in reverse registration order, the
        // sources most-recently-added first (S3 removed -> skipped).
        let expected = (interval as f64 / 1e9) as f32;
        assert_eq!(
            ticks.entries(),
            vec![
                ("T2".to_owned(), expected),
                ("T1".to_owned(), expected),
                ("S2".to_owned(), expected),
                ("S1".to_owned(), expected),
            ]
        );
        assert_eq!(s1.tick_count(), 1);
        assert_eq!(s2.tick_count(), 1);
        assert_eq!(s3.tick_count(), 0);
        assert_eq!(displays.0.lock().unwrap().as_slice(), ["disp1", "disp2"]);
        assert_eq!(tasks_run.load(Ordering::SeqCst), 2);
        // The mix rendered: the texture rotated (R11).
        assert_eq!(loop_state.mixes()[0].cur_texture(), 1);
    }

    // ------------------------------------------------------ R02 edges

    /// R02: the rising-edge resets (base / raw / gpu), the falling edges
    /// clearing nothing, `<= 0` (including negative) counters meaning
    /// inactive, and the latch storage.
    #[test]
    fn r02_active_state_edges() {
        let mut loop_state = GraphicsLoop::new(100);
        let video = CountingStopped::new(100);
        loop_state.add_mix(true, video);
        let clock = FakeClock::new(0);
        loop_state.set_video_time(0);

        // Seed state the resets clear.
        loop_state.mixes[0].texture_rendered = true;
        loop_state.mixes[0].texture_converted = true;
        loop_state.mixes[0].cur_texture = 1;
        loop_state.mixes[0]
            .vframe_info_buffer
            .push_back(VframeInfo {
                timestamp: 7,
                count: 1,
            });
        loop_state.mixes[0]
            .vframe_info_buffer_gpu
            .push_back(VframeInfo {
                timestamp: 8,
                count: 1,
            });
        loop_state.mixes[0].textures_copied = [true, true];

        // Frame 1 (everything inactive): no resets, latches false, the
        // seeded state survives (falling/inactive edges clear nothing).
        // The mix renders (it has a view), so the texture rotates 1 -> 0
        // (R11) — the reset would have kept it at 0 either way, but frame
        // 3 below discriminates.
        loop_state.frame(&clock);
        let mix = &loop_state.mixes[0];
        assert!(!mix.was_active() && !mix.raw_was_active() && !mix.gpu_was_active());
        assert!(mix.texture_rendered() && mix.texture_converted());
        assert_eq!(mix.cur_texture(), 0); // rotated 1 -> 0, not reset
        assert_eq!(mix.vframes(VframeBuffer::Raw).len(), 1);
        assert_eq!(mix.vframes(VframeBuffer::Gpu).len(), 1);

        // Frame 2 (negative counters): still inactive (R02: `> 0`).
        loop_state.mixes[0].set_raw_active(-5);
        loop_state.mixes[0].set_gpu_active(-1);
        loop_state.frame(&clock);
        assert!(!loop_state.mixes[0].was_active());

        // Frame 3 (raw rising edge): base + raw resets — cur_texture 0,
        // texture flags cleared, textures_copied cleared, the raw buffer
        // freed; video_sleep then pushes this frame's token (the latch is
        // already set). The gpu buffer is untouched (no gpu edge).
        loop_state.mixes[0].set_raw_active(1);
        loop_state.frame(&clock);
        let mix = &loop_state.mixes[0];
        assert!(mix.raw_was_active() && mix.was_active() && !mix.gpu_was_active());
        // The base reset set cur_texture 0, then the frame's render
        // rotated it to 1 (without the reset it would have rotated 1 -> 0).
        assert_eq!(mix.cur_texture(), 1);
        assert!(!mix.texture_rendered() && !mix.texture_converted());
        assert_eq!(mix.textures_copied(), [false, false]);
        assert_eq!(
            mix.vframes(VframeBuffer::Raw),
            vec![VframeInfo {
                timestamp: 200, // the pre-sleep video_time (2 frames of 100)
                count: 1
            }]
        );
        assert_eq!(mix.vframes(VframeBuffer::Gpu).len(), 1); // the seeded token

        // Frame 4 (raw falling edge): clears nothing; the token from
        // frame 3 survives.
        loop_state.mixes[0].set_raw_active(0);
        loop_state.frame(&clock);
        let mix = &loop_state.mixes[0];
        assert!(!mix.raw_was_active() && !mix.was_active());
        assert_eq!(mix.vframes(VframeBuffer::Raw).len(), 1);

        // Frame 5 (gpu rising edge): the base reset (was inactive ->
        // active) clears the raw buffer + resets cur_texture; the gpu
        // rising edge clears the gpu buffer; video_sleep pushes the new
        // gpu token.
        loop_state.mixes[0].set_gpu_active(1);
        loop_state.frame(&clock);
        let mix = &loop_state.mixes[0];
        assert!(mix.gpu_was_active() && mix.was_active());
        assert!(mix.vframes(VframeBuffer::Raw).is_empty());
        assert_eq!(
            mix.vframes(VframeBuffer::Gpu),
            vec![VframeInfo {
                timestamp: 400,
                count: 1
            }]
        );
    }

    /// R23: the vframe tokens carry the **pre-update** `video_time` and
    /// the interval count, and go only to the buffers the frame's latches
    /// selected (one frame of latency — R23/R11).
    #[test]
    fn r23_vframe_info_push() {
        let mut loop_state = GraphicsLoop::new(100);
        let raw_video = CountingStopped::new(100);
        let gpu_video = CountingStopped::new(100);
        loop_state.add_mix(true, raw_video);
        loop_state.add_mix(true, gpu_video);
        let clock = FakeClock::new(1000);
        loop_state.set_video_time(1000);

        // Frame 1: everything inactive -> no tokens.
        loop_state.frame(&clock);
        assert!(loop_state.mixes()[0].vframes(VframeBuffer::Raw).is_empty());
        assert_eq!(loop_state.video_frame_time(), 1100);

        // Frame 2: raw active on mix 0, gpu active on mix 1 (R02 latches
        // them first, so video_sleep pushes to both — same frame).
        loop_state.mixes()[0].set_raw_active(1);
        loop_state.mixes()[1].set_gpu_active(1);
        loop_state.frame(&clock);
        assert_eq!(
            loop_state.mixes()[0].vframes(VframeBuffer::Raw),
            vec![VframeInfo {
                timestamp: 1100,
                count: 1
            }]
        );
        assert_eq!(
            loop_state.mixes()[1].vframes(VframeBuffer::Gpu),
            vec![VframeInfo {
                timestamp: 1100,
                count: 1
            }]
        );
        // The raw mix got no gpu token and vice versa.
        assert!(loop_state.mixes()[0].vframes(VframeBuffer::Gpu).is_empty());
        assert!(loop_state.mixes()[1].vframes(VframeBuffer::Raw).is_empty());

        // Frame 3 (lagged: clock 1450 -> diff 250 -> count 2): the token
        // carries the pre-update time 1200 and count 2.
        clock.set_now(1450);
        loop_state.frame(&clock);
        assert_eq!(
            loop_state.mixes()[0].vframes(VframeBuffer::Raw),
            vec![
                VframeInfo {
                    timestamp: 1100,
                    count: 1
                },
                VframeInfo {
                    timestamp: 1200,
                    count: 2
                },
            ]
        );
        assert_eq!(loop_state.lagged_frames(), 1);
        assert_eq!(loop_state.total_frames(), 4); // 1 + 1 + 2
    }

    // ------------------------------------------------------ R04 edges

    /// R04: the first-ever tick reports exactly one interval even when
    /// `cur_time < interval` (the wrapping `u64` delta).
    #[test]
    fn r04_first_tick_wraps() {
        let mut loop_state = GraphicsLoop::new(16_666_667);
        let clock = FakeClock::new(5);
        loop_state.set_video_time(5);
        let ticks = TickLog::default();
        loop_state.add_tick_callback(ticks.callback("T"));
        // One frame (no mixes -> Q-1 stop after it).
        loop_state.frame(&clock);
        // delta = 5 - (5 - 16666667 wrapping) = 16666667.
        assert_eq!(
            ticks.entries(),
            vec![("T".to_owned(), (16_666_667.0_f64 / 1e9) as f32)]
        );
    }

    /// R04: a source removed **between** the snapshot and its tick is
    /// skipped (the runner's `source_removes` shape: an earlier-ticked
    /// source removes a later one).
    #[test]
    fn r04_snapshot_recheck_skips_removed() {
        let mut loop_state = GraphicsLoop::new(100);
        let clock = FakeClock::new(0);
        loop_state.set_video_time(0);
        let ticks = TickLog::default();
        // Registration order S1, S2 -> tick order S2, S1 (reverse). S2
        // removes S1 during its tick -> S1 is in the snapshot but skipped.
        let s1 = TestSource::new("S1", ticks.clone());
        let s2 = TestSource::new("S2", ticks.clone());
        s2.peers.lock().unwrap().push(s1.clone());
        s2.removes_peers();
        loop_state.add_source(s1.clone());
        loop_state.add_source(s2.clone());
        loop_state.frame(&clock);
        assert_eq!(s2.tick_count(), 1);
        assert_eq!(s1.tick_count(), 0); // removed between snapshot and tick
        // The delta is one interval (the wrapping first tick: 0 - 100).
        assert_eq!(
            ticks.entries(),
            vec![("S2".to_owned(), (100.0_f64 / 1e9) as f32)]
        );
    }

    // ------------------------------------------------------ R20/R21

    /// R21: tasks run FIFO and a task queued **during** the drain runs in
    /// the same drain (the C mutex is released while a task runs).
    #[test]
    fn r21_task_drain_same_drain() {
        let mut loop_state = GraphicsLoop::new(100);
        let clock = FakeClock::new(0);
        loop_state.set_video_time(0);
        let order: Arc<Mutex<Vec<u32>>> = Arc::new(Mutex::new(Vec::new()));

        let queue = loop_state.tasks().clone();
        let order2 = order.clone();
        loop_state.tasks().queue(Arc::new(move || {
            order2.lock().unwrap().push(1);
            // Queue a second task from inside the first (the C drain
            // releases the mutex — no deadlock, same drain).
            let inner = order2.clone();
            queue.queue(Arc::new(move || inner.lock().unwrap().push(2)));
        }));

        loop_state.frame(&clock);
        assert_eq!(*order.lock().unwrap(), vec![1, 2]);
    }

    // ------------------------------------------------------ R24 / Q-1

    /// R24 + Q-1: the loop returns `!stop_requested()` — `false` with no
    /// mixes (vacuously stopped) after one executed frame; `false` when
    /// every mix is stopped; `true` while any mix runs.
    #[test]
    fn r24_stop_requested() {
        let mut loop_state = GraphicsLoop::new(100);
        let clock = FakeClock::new(0);

        // Q-1: no mixes.
        assert!(!loop_state.frame(&clock));

        // One running mix.
        let running = CountingStopped::new(100);
        loop_state.add_mix(true, running.clone());
        assert!(loop_state.frame(&clock));

        // All stopped.
        running.set_after(0);
        let stopped = CountingStopped::new(0);
        loop_state.add_mix(true, stopped);
        assert!(!loop_state.frame(&clock));
    }

    // ------------------------------------------------------ R10 erase

    /// R10: a no-view mix is freed and erased **without** rendering (no
    /// `cur_texture` rotation), the walk continues at the same index, and
    /// the remaining mixes still render.
    #[test]
    fn r10_no_view_mix_erased() {
        let mut loop_state = GraphicsLoop::new(100);
        let clock = FakeClock::new(0);
        loop_state.set_video_time(0);
        let a = CountingStopped::new(100);
        let b = CountingStopped::new(100);
        let c = CountingStopped::new(100);
        loop_state.add_mix(true, a); // index 0: renders
        loop_state.add_mix(false, b); // index 1: freed + erased
        loop_state.add_mix(true, c); // index 2 (now 1): renders
        loop_state.frame(&clock);
        assert_eq!(loop_state.mixes().len(), 2);
        assert_eq!(loop_state.freed_mixes(), 1);
        // Both remaining mixes rotated (they rendered).
        assert_eq!(loop_state.mixes()[0].cur_texture(), 1);
        assert_eq!(loop_state.mixes()[1].cur_texture(), 1);
    }

    // ------------------------------------------------------ R26 name

    /// R26: the profiler-root name's `%g` formatting (the vector's
    /// `33.3333` / `16.6667`, the strip-zeros edges and the `%e`-style
    /// exponent paths).
    #[test]
    fn r26_profiler_name_g_format() {
        assert_eq!(c_g_format(33.333333), "33.3333");
        assert_eq!(c_g_format(16.666667), "16.6667");
        assert_eq!(c_g_format(1.0), "1");
        assert_eq!(c_g_format(0.0001), "0.0001");
        assert_eq!(c_g_format(0.0), "0");
        assert_eq!(c_g_format(1000000.0), "1e+06"); // exp 6 >= P
        assert_eq!(c_g_format(0.00001), "1e-05"); // exp -5 < -4
        assert_eq!(c_g_format(123456.0), "123456"); // 6 sig digits, exp 5
        assert_eq!(c_g_format(100.0), "100"); // no fractional part: kept
        assert_eq!(
            graphics_thread_profiler_name(16_666_667),
            "obs_graphics_thread(16.6667\u{a0}ms)"
        );
    }

    // ------------------------------------------------------ harness

    /// The runner's `loop ->` line (post-frame context state).
    fn assert_line(
        loop_state: &GraphicsLoop,
        last_time: u64,
        frame_time_total: u64,
        fps_total_ns: u64,
        fps_frames: u32,
    ) {
        let ctx = loop_state.context();
        assert_eq!(
            (
                ctx.last_time,
                ctx.frame_time_total_ns,
                ctx.fps_total_ns,
                ctx.fps_total_frames
            ),
            (last_time, frame_time_total, fps_total_ns, fps_frames)
        );
    }

    /// The runner's `counters` line (the P2-10-observable fields).
    fn assert_counters(
        loop_state: &GraphicsLoop,
        total_frames: u32,
        lagged_frames: u32,
        video_time: u64,
        fps: f64,
        avg_frame_time_ns: u64,
        mixes: usize,
    ) {
        assert_eq!(loop_state.total_frames(), total_frames);
        assert_eq!(loop_state.lagged_frames(), lagged_frames);
        assert_eq!(loop_state.video_frame_time(), video_time);
        assert_eq!(loop_state.active_fps(), fps);
        assert_eq!(loop_state.average_frame_time_ns(), avg_frame_time_ns);
        assert_eq!(loop_state.mixes().len(), mixes);
    }
}
