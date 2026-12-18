//! P2-23 — the output delay buffer (S-041 §5.6 R70–R75, §12 R77), ported
//! from `libobs/obs-output-delay.c` (209 lines, OBS 33.0.1) plus the
//! delay-relevant branches of `libobs/obs-output.c` (the paths the
//! Q-8/Q-9 pitfalls and R73/R74/R75 live in).
//!
//! # What is ported
//!
//! - [`DelayOutput::process_delay`] / [`DelayOutput::push_packet`] /
//!   [`DelayOutput::pop_packet`] / [`DelayOutput::process_delay_data`]
//!   (obs-output-delay.c:49–146, R72): every arriving packet is copied
//!   (`create_instance`, with its timing record) and appended with
//!   `ts = clock`; then, repeatedly, the front entry is released while
//!   `now - ts > active_delay_ns` — **strictly greater**, unsigned
//!   (wrapping) subtraction. The queue is drained **only when a packet
//!   arrives** (no timer): a delayed stop with no further packets never
//!   completes (Q-9). With `OBS_OUTPUT_DELAY_PRESERVE` in
//!   `delay_cur_flags` and `reconnecting`, the front entry is not released
//!   and `active_delay_ns = now - front.ts` (the delay grows with the
//!   outage, R72/R75).
//! - [`DelayOutput::delay_start`] / [`DelayOutput::delay_stop`]
//!   (obs-output-delay.c:148–193, R71/R73): START/STOP messages stamped
//!   with the clock; `delay_start` requires `can_begin_data_capture` +
//!   `initialize_encoders` when the delay is not yet active, increments
//!   `delay_restart_refs`, and on the first activation runs
//!   `begin_data_capture` (cleaning up the queue on failure).
//! - [`DelayOutput::set_delay`] / [`DelayOutput::get_delay`] /
//!   [`DelayOutput::get_active_delay`] (obs-output-delay.c:195–209, R70):
//!   the configured seconds + flags; the active delay in truncated
//!   seconds.
//! - [`DelayOutput::cleanup_delay`] (obs-output-delay.c:83–98, R73): free
//!   every queued entry, `active_delay_ns = 0`, `delay_restart_refs = 0`.
//! - The output-side delay branches of `obs-output.c` (the C's
//!   `obs_output_*` functions, which hang off `obs_output_t`):
//!   `obs_output_start`'s delay branch ([`DelayOutput::output_start`]),
//!   `hook_data_capture`'s delay wiring ([`DelayOutput::hook_data_capture`]),
//!   `begin_delayed_capture` ([`DelayOutput::begin_delayed_capture`], R72),
//!   `obs_output_begin_data_capture`
//!   ([`DelayOutput::begin_data_capture`]),
//!   `obs_output_actual_start` ([`DelayOutput::actual_start`]),
//!   `obs_output_actual_stop`'s force branch — the Q-8 duplicate `stop`
//!   signal lives here ([`DelayOutput::actual_stop`], R74),
//!   `obs_output_stop` ([`DelayOutput::output_stop`]),
//!   `obs_output_force_stop` ([`DelayOutput::force_stop`], R74),
//!   `obs_output_end_data_capture_internal`'s delay branch — the queue is
//!   kept while `delay_restart_refs != 0`
//!   ([`DelayOutput::end_data_capture_internal`], R75),
//!   `end_data_capture_thread`
//!   ([`DelayOutput::run_end_thread`]),
//!   `obs_output_signal_stop`'s reconnect branch — `delay_restart_refs++`
//!   ([`DelayOutput::signal_stop`], R75),
//!   `can_reconnect` / `output_reconnect`
//!   ([`DelayOutput::can_reconnect`] / [`DelayOutput::output_reconnect`],
//!   R60/R61 — the first-attempt scheduling the delay reconnect vectors
//!   observe),
//!   `log_frame_info` ([`DelayOutput::log_frame_info`]).
//!
//! # The [`DelayHost`] seam
//!
//! In the C everything hangs off `struct obs_output` (lifetimes, media
//! connections, the encoders, the plugin, the interleaver, the threads,
//! the core's video counters, `os_gettime_ns`, `blog`). The real output
//! object is P4-23 (`obs-output.c` itself); this module lands the delay
//! buffer + the output-side delay state machine against the [`DelayHost`]
//! trait — the surface P4-23 replaces with the real object (each host
//! method names the C function it stands in for). The conformance harness
//! (`tests/common/delay.rs`) implements the host for the `dl_*` vector
//! replays (the fake core of `gen/encoutput_runner.c` +
//! `gen/encoutput_stubs.c` + `gen/encoutput_out.c`).
//!
//! The C's two threads (`end_data_capture_thread`, `reconnect_thread`)
//! become explicit pending work ([`DelayOutput::run_pending_end_thread`] /
//! [`DelayOutput::reconnect_fire`]) — deterministic, no threads, matching
//! the conformance fake core's held-back/gated threads
//! (`gen/encoutput_out.c`'s `eo_release` / `eo_gate`).
//!
//! # Deliberately not ported here (with the owning surface)
//!
//! - the interleaver (`interleave_packets`, `send_interleaved`, pruning,
//!   offsets, `calculate_batch_size`'s production home) — landed as
//!   [`crate::interleave`] (P2-24); the stored real callback
//!   ([`DelayHost::delay_callback`] — the C's `output->delay_callback`,
//!   `interleave_packets` for AV outputs / `default_encoded_callback`
//!   otherwise) is a host method, so the delay buffer hands released
//!   packets to the host's delivery sink (the conformance harness routes
//!   them to the real [`crate::interleave::Interleaver`]); the
//!   interleaver's output-side hooks are host methods too
//!   ([`DelayHost::reset_packet_data`] — R40, and
//!   [`DelayHost::total_frames`] / [`DelayHost::reset_total_frames`] —
//!   the counter lives with the interleaver);
//! - the encoder/output object lifetimes, media connections and the
//!   signal-handler wiring — P4-23;
//! - the reconnect **thread** semantics beyond the first attempt
//!   (R61/R62: the timedwait/backoff/detach machinery, D-3's double
//!   thread) — the `rc_*` vectors' surface (P4-23); this module models
//!   the first-attempt scheduling + the explicit [`DelayOutput::reconnect_fire`];
//! - `encoder_packet_time` content (R09 — out of S-041 scope, §1.2): the
//!   queue carries the copy faithfully ([`EncoderPacketTime`] + the
//!   valid flag) and hands it to the real callback, but nothing inspects
//!   it;
//! - the `obs_output_valid` guard (the harness's outputs are always
//!   valid) and the service/reconnect-callback plumbing beyond what
//!   R60/R75 pin.
//!
//! # Refcount note (the C's implicit ownership transfer)
//!
//! A queued packet holds one `create_instance` reference ([`PacketData`],
//! S-041 §3.3). On release-during-outage (not capturing) the reference is
//! dropped (C: `obs_encoder_packet_release`, R75 "consumed and dropped").
//! On delivery the C does **not** release: with `active_delay_ns != 0`
//! `interleave_packets` takes the block over (`out = *packet` — the
//! shallow copy, obs-output.c:2257–2260), so ownership transfers to the
//! interleaver. The port mirrors that: the queued owner is dropped when
//! the entry is processed; the host's [`DelayHost::delay_callback`] sees
//! the packet (payload alive for the call). No pinned trace observes the
//! block's refcount after delivery (the interleaver stub holds no
//! blocks), so the transfer is behaviourally exact for every vector.

use std::collections::VecDeque;

use crate::packet::{EncoderPacket, PacketData};

/// `OBS_OUTPUT_DELAY_PRESERVE` (obs.h:1961) — keep the delay buffer
/// across a reconnect: while reconnecting with this flag the active delay
/// follows the age of the oldest queued entry (R72/R75).
pub const OBS_OUTPUT_DELAY_PRESERVE: u32 = 1 << 0;

/// `OBS_OUTPUT_SUCCESS` (obs-defs.h:37).
pub const OBS_OUTPUT_SUCCESS: i32 = 0;

/// `OBS_OUTPUT_DISCONNECTED` (obs-defs.h:42) — the code that triggers a
/// reconnect (R60).
pub const OBS_OUTPUT_DISCONNECTED: i32 = -5;

/// `RECONNECT_RETRY_MAX_MSEC` (obs-output.c:32) — the backoff cap.
pub const RECONNECT_RETRY_MAX_MSEC: u32 = 15 * 60 * 1000;

/// `RECONNECT_RETRY_BASE_EXP` (obs-output.c:33) — the reconnect backoff
/// exponent base (the C randomises the startup value in `[1.5, 1.55)`;
/// the conformance fake core fixes it — `poke_exp`).
pub const RECONNECT_RETRY_BASE_EXP: f32 = 1.5;

/// The default reconnect settings of a fresh output
/// (`obs_output_create`, obs-output.c:242–243).
pub const RECONNECT_RETRY_MAX_DEFAULT: u32 = 20;
pub const RECONNECT_RETRY_SEC_DEFAULT: u32 = 2;

/// `DELAY_MSG_*` (obs-internal.h:1156–1160) — the delay-queue entry kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DelayMsg {
    /// `DELAY_MSG_PACKET` — an encoder packet (copied, `ts`-stamped).
    Packet,
    /// `DELAY_MSG_START` — the delayed start message (R71).
    Start,
    /// `DELAY_MSG_STOP` — the delayed stop message (R73).
    Stop,
}

/// C: `struct encoder_packet_time` (obs-encoder.h:65–90) — the frame
/// timing record the delay queue copies along with each packet (R72:
/// `dd.packet_time = *packet_time`). Its content is R09 — out of S-041
/// scope (§1.2); the queue carries it faithfully and hands it to the
/// stored real callback.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EncoderPacketTime {
    /// C: `int64_t pts` — associates the record with a packet.
    pub pts: i64,
    /// C: `uint64_t cts` — composition timestamp (rendered).
    pub cts: u64,
    /// C: `uint64_t fer` — frame encode request.
    pub fer: u64,
    /// C: `uint64_t ferc` — frame encode request complete.
    pub ferc: u64,
    /// C: `uint64_t pir` — packet interleave request.
    pub pir: u64,
}

/// A queued packet: the `create_instance`'d copy (C: `dd.packet` —
/// `obs_encoder_packet_create_instance(&dd.packet, packet)`,
/// obs-output-delay.c:63) plus the reference owner keeping the block
/// alive (S-041 §3.3; see the module's refcount note).
pub struct QueuedPacket {
    /// The packet struct copy (C: `dd.packet` — `data` points at the
    /// copied block's payload while `owner` is alive).
    pub pkt: EncoderPacket,
    /// The reference owner (the C's new instance block's one reference).
    pub owner: PacketData,
}

impl core::fmt::Debug for QueuedPacket {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // PacketData has no Debug derive (raw-pointer block); show the
        // packet + the refcount/length instead (inspection aid).
        f.debug_struct("QueuedPacket")
            .field("pkt", &self.pkt)
            .field("owner_refs", &self.owner.refs())
            .field("owner_len", &self.owner.len())
            .finish()
    }
}

/// C: `struct delay_data` (obs-internal.h:1162–1168) — one delay-queue
/// entry: a packet, a START or a STOP, stamped with `ts` (the clock at
/// queue time).
#[derive(Debug)]
pub struct DelayData {
    /// C: `dd.msg`.
    pub msg: DelayMsg,
    /// C: `dd.ts` — `os_gettime_ns()` at queue time.
    pub ts: u64,
    /// C: `dd.packet_time_valid` — a timing record came with the packet.
    pub packet_time_valid: bool,
    /// C: `dd.packet_time` — the copied timing record (valid only when
    /// `packet_time_valid`).
    pub packet_time: EncoderPacketTime,
    /// C: `dd.packet` — the refcounted packet copy (`Packet` entries
    /// only; `None` for the message entries).
    pub packet: Option<QueuedPacket>,
}

impl DelayData {
    /// A message entry (START/STOP — no packet).
    fn message(msg: DelayMsg, ts: u64) -> Self {
        Self {
            msg,
            ts,
            packet_time_valid: false,
            packet_time: EncoderPacketTime::default(),
            packet: None,
        }
    }
}

/// `blog` levels (util/base.h: LOG_ERROR 100 / LOG_WARNING 200 /
/// LOG_INFO 300 / LOG_DEBUG 400) — the host prints `log <level> <msg>`
/// (the conformance harness's `harness_log_handler`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

impl LogLevel {
    /// The conformance harness's level name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }
}

/// The output signals the delay paths emit (the C's `do_output_signal` /
/// `signal_start` / `signal_stop` / `signal_reconnect` /
/// `signal_reconnect_success` + the `activate`/`stopping`/`deactivate`
/// signals of the begin/end paths). The host prints them (the runner's
/// `sig_cb` formats: `signal <out> stop code=<code> last_error=<err>`,
/// `signal <out> reconnect timeout_sec=<t>`, `signal <out> <name>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputSignal {
    /// `activate` (begin_data_capture, obs-output.c:2792).
    Activate,
    /// `starting` (delay_start re-entry / begin_data_capture with delay /
    /// the non-delay obs_output_start, obs-output.c:394/2797/411).
    Starting,
    /// `stopping` (delay_stop / obs_output_stop / force_stop,
    /// obs-output.c:186/540/552).
    Stopping,
    /// `start` (begin_delayed_capture / begin_data_capture,
    /// obs-output.c:2670/2803).
    Start,
    /// `deactivate` (end_data_capture_thread, obs-output.c:2872).
    Deactivate,
    /// `reconnect_success` (begin_delayed_capture / begin_data_capture
    /// while reconnecting, obs-output.c:2666/2794).
    ReconnectSuccess,
    /// `stop` — `code` = `output->stop_code` at signal time,
    /// `last_error` via the host (obs-output.c:2551–2560).
    Stop { code: i32 },
    /// `reconnect` — `timeout_sec` = `cur_msec / 1000` (integer
    /// division, R61; obs-output.c:2544–2549).
    Reconnect { timeout_sec: i64 },
}

/// The plugin's `info.start` outcome (the host models the fake plugin —
/// `gen/encoutput_runner.c` `fout_start`; a real plugin's body is plugin
/// code, P4-23).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginStart {
    /// `info.start` returned true. `autobegin`: the plugin's start body
    /// requests the output's `begin_data_capture` (what a real output
    /// plugin does in its start callback — the runner's `fout_start`
    /// autobegin: `can_begin_data_capture` + `initialize_encoders` +
    /// `obs_output_begin_data_capture`); the output completes it and
    /// reports the result via [`DelayHost::plugin_begin_result`].
    Run { autobegin: bool },
    /// `info.start` returned false. `signal_stop_code`: the code the
    /// plugin passed to `obs_output_signal_stop` before returning (the
    /// runner's `fail_code` path — `out_start_failures`' surface, P4-23;
    /// never exercised by the `dl_*` vectors).
    Fail { signal_stop_code: Option<i32> },
}

/// The plugin's `info.stop` outcome (the host models the fake plugin —
/// `fout_stop`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginStop {
    /// The plugin's stop body ran. `autoend`: it calls
    /// `obs_output_end_data_capture` (the C's real outputs do — the
    /// runner's default `autoend=1`; **Q-8's second `stop` signal comes
    /// from this call on a force-stopped delayed output**). The output
    /// completes it.
    Ran { autoend: bool },
}

/// The output surface the delay buffer + the delay branches drive — the
/// seam P4-23 replaces with the real `obs_output_t` internals. Each
/// method names the C function it stands in for.
pub trait DelayHost {
    // ── the core ──────────────────────────────────────────────────────────

    /// C: `os_gettime_ns()` (obs-output-delay.c:118/152/185) — the fake
    /// clock of the conformance harness (`clock` command).
    fn now_ns(&self) -> u64;

    /// C: `output->context.name` (the blog/signal lines).
    fn output_name(&self) -> &str;

    /// C: `flag_encoded` (obs-output.c:66) — `OBS_OUTPUT_ENCODED`.
    fn flag_encoded(&self) -> bool;

    /// C: `output->info.flags` (`obs_output_get_flags`).
    fn output_flags(&self) -> u32;

    /// C: `flag_video` (obs-output.c:80).
    fn flag_video(&self) -> bool;

    /// C: `flag_audio` (obs-output.c:94).
    fn flag_audio(&self) -> bool;

    /// C: `can_begin_data_capture` (obs-output.c:1353 — the internal
    /// media check: per flagged media, at least one attached encoder /
    /// the service).
    fn can_begin_media(&self) -> bool;

    /// The fake core's video counters for `log_frame_info` (C:
    /// `obs->video.total_frames` / `obs->video.lagged_frames`,
    /// obs-output.c:427–428). The conformance core never feeds raw
    /// frames in the `dl_*` scripts: `(0, 0)`.
    fn video_counters(&self) -> (u32, u32);

    /// C: `obs_output_get_frames_dropped` (obs-output.c:1189 — the
    /// plugin's `get_dropped_frames`; the fake plugin has none → 0).
    fn get_dropped_frames(&self) -> i32;

    // ── the plugin (obs_output_info) ──────────────────────────────────────

    /// C: `output->info.start(output->context.data)`
    /// (obs-output.c:371 via [`PluginStart`]).
    fn plugin_start(&mut self) -> PluginStart;

    /// C: the plugin's start body printing its `begin_data_capture`
    /// result (the runner's `fout_start`:
    /// `plugin out %s begin_data_capture -> %d`).
    fn plugin_begin_result(&mut self, ok: bool);

    /// C: the plugin's start body's failure branch (the runner:
    /// `plugin out %s cannot begin`).
    fn plugin_cannot_begin(&mut self);

    /// C: `output->info.stop(output->context.data, ts)`
    /// (obs-output.c:514 via [`PluginStop`]).
    fn plugin_stop(&mut self, ts: u64) -> PluginStop;

    /// C: `obs_output_set_reconnect_callback` (obs-output.c — the
    /// reconnect veto, R60): `None` = no callback (absent counts as
    /// allowed); `Some(b)` = the callback's answer. Only consulted when
    /// `retry_max != 0` (R60). Never set by the `dl_*` vectors.
    fn reconnect_cb(&self, code: i32) -> Option<bool>;

    /// C: `obs_output_get_last_error` (the `stop` signal's
    /// `last_error`; the runner prints `-` for NULL). The `dl_*` vectors
    /// never set one.
    fn last_error(&self) -> Option<&str>;

    // ── the encoders ──────────────────────────────────────────────────────

    /// C: `initialize_video_encoders` (obs-output.c:2604 —
    /// `obs_encoder_initialize` per video encoder; the plugin `create`
    /// line lands here). The fake encoders never fail to initialise.
    fn initialize_video_encoders(&mut self) -> bool;

    /// C: `initialize_audio_encoders` (obs-output.c:2617).
    fn initialize_audio_encoders(&mut self) -> bool;

    /// C: `start_audio_encoders(output, encoded_callback)`
    /// (obs-output.c:2430) — registers the output's encoded callback
    /// (C: `process_delay` when the delay is armed, else the real
    /// callback) with every attached audio encoder. `via_delay` = the
    /// registered callback is `process_delay`.
    fn start_audio_encoders(&mut self, via_delay: bool);

    /// C: `start_video_encoders` (obs-output.c:2439).
    fn start_video_encoders(&mut self, via_delay: bool);

    /// C: `stop_video_encoders` + `stop_audio_encoders` in
    /// `end_data_capture_thread` (obs-output.c:2849–2850 — video first,
    /// then audio; `obs_encoder_stop` → last callback →
    /// `obs_encoder_shutdown` → the plugin `destroy` line).
    fn stop_encoders(&mut self);

    /// C: `obs_output_pause(output, false)` (obs-output.c:480 — the
    /// `actual_stop` unpause; a no-op without `OBS_OUTPUT_CAN_PAUSE`,
    /// which no `dl_*` output sets).
    fn pause(&mut self, pause: bool) -> bool;

    // ── the output internals the begin path needs ─────────────────────────

    /// C: `calculate_batch_size` (obs-output.c:2711 — R50/Q-7: the
    /// intervals per attached encoder, `L` = largest, `batch +=
    /// floor(2L/interval_i)` per encoder, **no reset** (Q-7 — the size
    /// accumulates across `begin_data_capture`s) + the
    /// `log debug Maximum interleaver batch size for '<n>' calculated to
    /// be <batch> packets` line). The production formula lives in
    /// [`crate::interleave::Interleaver::calculate_batch_size`] (P2-24);
    /// the host delegates to it at the C's point (the vectors pin 5, then
    /// 10 after the restart — `dl_force_stop`; 5, 10, 15 across three
    /// starts — `il_batch_accumulates`).
    fn calculate_batch_size(&mut self);

    /// C: `reset_packet_data` (obs-output.c:2462 — R40): the
    /// interleaver's packet-state reset (the received flags, the offsets,
    /// the highest timestamps, the frame-timing queues, the interleaved
    /// queue freed). The production code lives in
    /// [`crate::interleave::Interleaver::reset`] (P2-24); the host
    /// delegates to it at the C's points (`hook_data_capture` +
    /// `begin_delayed_capture`, under the `interleaved_mutex` — the port:
    /// the single-threaded model).
    fn reset_packet_data(&mut self);

    /// C: `output->total_frames` (the `state` line + `log_frame_info`
    /// readers). The counter lives with the interleaver (P2-24 —
    /// `send_interleaved` increments it for video; the C's field hangs
    /// off the output object, which P4-23 absorbs the two into).
    fn total_frames(&self) -> u32;

    /// C: `output->total_frames = 0` (obs-output.c:2770 — the top of
    /// `obs_output_begin_data_capture`; NOT part of `reset_packet_data`).
    fn reset_total_frames(&mut self);

    // ── the sinks ─────────────────────────────────────────────────────────

    /// C: `do_output_signal` / `signal_stop` / `signal_reconnect` /
    /// `signal_reconnect_success` (the signal-handler fan-out).
    fn signal(&mut self, sig: OutputSignal);

    /// C: `blog(level, ...)` — the host prints `log <level> <msg>` (the
    /// conformance harness's `harness_log_handler`).
    fn log(&mut self, level: LogLevel, msg: String);

    /// C: the stored real callback — `output->delay_callback`
    /// (obs-output-delay.c:77; the C's `interleave_packets` for AV
    /// outputs / `default_encoded_callback` otherwise, stored by
    /// `hook_data_capture`, obs-output.c:2504). Called with the released
    /// packet while the delay is active **and** capturing (R72);
    /// `packet_time` = the copied timing record when valid. The
    /// interleaver (P2-24) lives behind this seam.
    fn delay_callback(
        &mut self,
        packet: &mut EncoderPacket,
        packet_time: Option<&EncoderPacketTime>,
    );
}

/// A snapshot of the output state the conformance `state` line prints
/// (the delay + output-object fields; the interleaver fields are the
/// harness's — P2-24/P4-23).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelayOutputState {
    /// C: `active`.
    pub active: bool,
    /// C: `data_active`.
    pub data_active: bool,
    /// C: `delay_active`.
    pub delay_active: bool,
    /// C: `delay_capturing`.
    pub delay_capturing: bool,
    /// C: `reconnecting`.
    pub reconnecting: bool,
    /// C: `stopping` (obs-output.c:45 — `os_event_try(stopping_event) ==
    /// EAGAIN`, i.e. the stopping event is reset).
    pub stopping: bool,
    /// C: `stop_code`.
    pub stop_code: i32,
    /// C: `total_frames`.
    pub total_frames: u32,
    /// C: `active_delay_ns`.
    pub delay_ns: u64,
    /// C: `delay_restart_refs`.
    pub refs: i64,
    /// The delay-queue length (the `state`/`queue` lines' `delayq`).
    pub queue_len: usize,
    /// C: `reconnect_retries`.
    pub retries: u32,
    /// C: `reconnect_retry_cur_msec`.
    pub cur_msec: u32,
}

/// The delay-capable output surface (S-041 R-D): the delay buffer + the
/// output-side delay state machine — the delay-relevant projection of
/// C's `struct obs_output` (the delay fields, obs-internal.h:1298–1307,
/// and the state the delay branches read/write). P4-23 absorbs this into
/// the real output object.
///
/// # Thread model
///
/// The C's `end_data_capture_thread` and `reconnect_thread` are pending
/// work in the port: [`DelayOutput::run_pending_end_thread`] runs the
/// held-back end-of-capture thread (the conformance fake core holds it
/// until the script's settle point — `gen/encoutput_out.c`'s
/// `tramp_main`/`eo_release`), and [`DelayOutput::reconnect_fire`]
/// expires the pending reconnect attempt's timer (the fake core's
/// `eo_gate`). Both are single-threaded and deterministic.
pub struct DelayOutput<H: DelayHost> {
    host: H,

    // ── the delay state (obs-internal.h:1298–1307) ────────────────────────
    /// C: `delay_sec` (`obs_output_set_delay`).
    delay_sec: u32,
    /// C: `delay_flags`.
    delay_flags: u32,
    /// C: `delay_cur_flags` — the flags in effect since the last
    /// `hook_data_capture` (`delay_cur_flags = delay_flags`,
    /// obs-output.c:2503).
    delay_cur_flags: u32,
    /// C: `active_delay_ns`.
    active_delay_ns: u64,
    /// C: `delay_restart_refs` (`volatile long`).
    delay_restart_refs: i64,
    /// C: `delay_active`.
    delay_active: bool,
    /// C: `delay_capturing`.
    delay_capturing: bool,
    /// C: `delay_data` (the `struct delay_data` deque, obs-internal.h:1300).
    queue: VecDeque<DelayData>,

    // ── the output state the delay branches touch (obs-output.c) ──────────
    /// C: `active`.
    active: bool,
    /// C: `data_active`.
    data_active: bool,
    /// The C's `stopping_event` (manual — obs-output.c:216): `true` =
    /// signalled. `obs_output_create` signals it once (obs-output.c:221);
    /// `stopping()` = !signalled (obs-output.c:45).
    stopping_event_signalled: bool,
    /// C: `stop_code`.
    stop_code: i32,
    /// C: `starting_drawn_count` (obs-internal.h:1252).
    starting_drawn_count: u32,
    /// C: `starting_lagged_count` (obs-internal.h:1253).
    starting_lagged_count: u32,

    // ── reconnect (obs-output.c:2930–3000) ────────────────────────────────
    /// C: `reconnecting`.
    reconnecting: bool,
    /// C: `reconnect_retry_max`.
    reconnect_retry_max: u32,
    /// C: `reconnect_retry_sec`.
    reconnect_retry_sec: u32,
    /// C: `reconnect_retry_cur_msec`.
    reconnect_retry_cur_msec: u32,
    /// C: `reconnect_retries`.
    reconnect_retries: u32,
    /// C: `reconnect_retry_exp`.
    reconnect_retry_exp: f32,
    /// The C's `reconnect_stop_event` (created reset, obs-output.c:238;
    /// `os_event_reset` by `output_reconnect`, signalled by
    /// `actual_stop` to cancel).
    reconnect_stop_signalled: bool,
    /// The reconnect thread waiting on its timer (the C's
    /// `reconnect_thread` — modelled as pending work).
    reconnect_attempt_pending: bool,

    // ── the end thread (model) ────────────────────────────────────────────
    /// C: `end_data_capture_thread_active` — the end-of-capture thread
    /// is pending (created by `end_data_capture_internal`, held back
    /// like the fake core's `tramp_main`).
    end_thread_pending: bool,
}

impl<H: DelayHost> DelayOutput<H> {
    /// A fresh output (C: `obs_output_create`'s delay-relevant state:
    /// the stopping event signalled once — obs-output.c:221 — the
    /// default reconnect settings — obs-output.c:242–244).
    #[must_use]
    pub fn new(host: H) -> Self {
        Self {
            host,
            delay_sec: 0,
            delay_flags: 0,
            delay_cur_flags: 0,
            active_delay_ns: 0,
            delay_restart_refs: 0,
            delay_active: false,
            delay_capturing: false,
            queue: VecDeque::new(),
            active: false,
            data_active: false,
            // C: os_event_init → signalled = false (threading-posix.c:61),
            // but obs_output_create signals it right after (obs-output.c:221).
            stopping_event_signalled: true,
            stop_code: 0,
            starting_drawn_count: 0,
            starting_lagged_count: 0,
            reconnecting: false,
            reconnect_retry_max: RECONNECT_RETRY_MAX_DEFAULT,
            reconnect_retry_sec: RECONNECT_RETRY_SEC_DEFAULT,
            reconnect_retry_cur_msec: 0,
            reconnect_retries: 0,
            reconnect_retry_exp: RECONNECT_RETRY_BASE_EXP,
            reconnect_stop_signalled: false,
            reconnect_attempt_pending: false,
            end_thread_pending: false,
        }
    }

    /// C: `obs_output_set_reconnect_settings` (obs-output.c:1167).
    pub fn set_reconnect_settings(&mut self, retry_max: u32, retry_sec: u32) {
        self.reconnect_retry_max = retry_max;
        self.reconnect_retry_sec = retry_sec;
    }

    /// C: `obs_output_get_flags` (obs-output.c — the host's
    /// `info.flags`).
    #[must_use]
    pub fn flags(&self) -> u32 {
        self.host.output_flags()
    }

    /// C: `delay_flags` (the raw configured flags — the `set_delay`
    /// inspection line prints the field; R70).
    #[must_use]
    pub fn delay_flags(&self) -> u32 {
        self.delay_flags
    }

    /// Whether a reconnect attempt is pending (the C's reconnect thread
    /// waiting on its timer — `reconnect_fire` expires it).
    #[must_use]
    pub fn reconnect_pending(&self) -> bool {
        self.reconnect_attempt_pending
    }

    /// The conformance runner's `poke_exp` test hook (obs-output.c —
    /// `reconnect_retry_exp`; the C randomises the startup value in
    /// `[1.5, 1.55)`, the fake core fixes it).
    pub fn poke_reconnect_exp(&mut self, exp: f32) {
        self.reconnect_retry_exp = exp;
    }

    // ── R70: the configured delay ─────────────────────────────────────────

    /// C: `obs_output_set_delay` (obs-output-delay.c:195): the encoded
    /// guard (a warning + no change on a non-encoded output —
    /// `log_flag_encoded`) + store both.
    pub fn set_delay(&mut self, sec: u32, flags: u32) {
        // C: obs_output_valid — the harness's outputs are always valid.
        if !self.host.flag_encoded() {
            // C: log_flag_encoded(output, "obs_output_set_delay", false)
            // — "Output '%s': Tried to use %s on a%s output" with the
            // "n encoded"/" raw" prefix (obs-output-delay.c:41–46).
            self.host.log(
                LogLevel::Warning,
                format!(
                    "Output '{}': Tried to use obs_output_set_delay on a raw output",
                    self.host.output_name()
                ),
            );
            return;
        }
        self.delay_sec = sec;
        self.delay_flags = flags;
    }

    /// C: `obs_output_get_delay` (obs-output-delay.c:202) — the
    /// configured seconds (Q-10: the invalid-output log names
    /// `obs_output_set_delay` — text only, not modelled; the harness's
    /// outputs are always valid).
    #[must_use]
    pub fn get_delay(&self) -> u32 {
        self.delay_sec
    }

    /// C: `obs_output_get_active_delay` (obs-output-delay.c:206) —
    /// `active_delay_ns / 1e9`, truncated to `uint32_t` (the C's cast
    /// wraps; 0 when no delay is active).
    #[must_use]
    pub fn get_active_delay(&self) -> u32 {
        (self.active_delay_ns / 1_000_000_000) as u32
    }

    // ── R71/R72: the queue ────────────────────────────────────────────────

    /// C: `push_packet` (obs-output-delay.c:49–65): copy the packet
    /// (`create_instance` — a fresh refcount block with the payload,
    /// R08/§3.3) + its timing record, stamp `ts`, append under the
    /// delay mutex (the port: the single-threaded model — no lock).
    fn push_packet(
        &mut self,
        packet: &mut EncoderPacket,
        packet_time: Option<&EncoderPacketTime>,
        t: u64,
    ) {
        // C: obs_encoder_packet_create_instance(&dd.packet, packet) —
        // the payload copy (the C memcpy's `packet->size` bytes from
        // `packet->data`).
        let owner = if packet.size == 0 {
            PacketData::new(&[])
        } else {
            // SAFETY: the packet contract (S-041 §3.3, the same one
            // `packet_path`'s sinks rely on): a packet with `size > 0`
            // carries a `data` pointer to `size` readable bytes for the
            // duration of the call (the C's create_instance memcpy's
            // exactly this).
            let payload =
                unsafe { core::slice::from_raw_parts(packet.data.cast_const(), packet.size) };
            PacketData::new(payload)
        };
        let mut pkt = *packet; // C: create_instance copies the struct fields too.
        pkt.data = owner.data_ptr();
        let (packet_time_valid, packet_time_rec) = match packet_time {
            Some(pt) => (true, *pt),
            None => (false, EncoderPacketTime::default()),
        };
        let dd = DelayData {
            msg: DelayMsg::Packet,
            ts: t,
            packet_time_valid,
            packet_time: packet_time_rec,
            packet: Some(QueuedPacket { pkt, owner }),
        };
        self.queue.push_back(dd);
    }

    /// C: `pop_packet` (obs-output-delay.c:100–133, R72): the release
    /// rule. Peek the front; `elapsed = t - front.ts` (**unsigned
    /// wrapping** — the C's `uint64_t` subtraction). With PRESERVE
    /// (`delay_cur_flags & OBS_OUTPUT_DELAY_PRESERVE`) while
    /// `reconnecting`: the front is **not** released and
    /// `active_delay_ns = elapsed` (the delay grows with the outage,
    /// R75). Otherwise the front is popped when
    /// `elapsed > active_delay_ns` — **strictly greater**. Returns the
    /// popped entry for [`DelayOutput::process_delay_data`]; `None` =
    /// nothing released.
    fn pop_packet(&mut self, t: u64) -> Option<DelayData> {
        let preserve = (self.delay_cur_flags & OBS_OUTPUT_DELAY_PRESERVE) != 0;

        if let Some(front) = self.queue.front() {
            let elapsed = t.wrapping_sub(front.ts);
            if preserve && self.reconnecting {
                self.active_delay_ns = elapsed;
            } else if elapsed > self.active_delay_ns {
                return self.queue.pop_front();
            }
        }
        None
    }

    /// C: `process_delay_data` (obs-output-delay.c:67–81): a released
    /// PACKET goes to the stored real callback if the delay is active
    /// **and** capturing, else it is released unused (R75's outage
    /// drop); a released START runs `actual_start`; a released STOP runs
    /// `actual_stop(false, ts_of_the_stop_request)` (R73).
    fn process_delay_data(&mut self, dd: DelayData) {
        match dd.msg {
            DelayMsg::Packet => {
                if !self.delay_active || !self.delay_capturing {
                    // C: obs_encoder_packet_release(&dd->packet) — the
                    // queued owner is the reference; dropping it is the
                    // release (free-at-zero, S-041 §3.3).
                    drop(dd.packet);
                } else if let Some(mut qp) = dd.packet {
                    // C: output->delay_callback(output, &dd->packet,
                    // packet_time_valid ? &dd->packet_time : NULL). The
                    // payload stays alive for the call (qp.owner); the
                    // C transfers the block to the interleaver here (no
                    // release — the module's refcount note).
                    let packet_time = if dd.packet_time_valid {
                        Some(&dd.packet_time)
                    } else {
                        None
                    };
                    self.host.delay_callback(&mut qp.pkt, packet_time);
                    drop(qp);
                }
            }
            DelayMsg::Start => {
                // C: obs_output_actual_start(output) — the result is
                // not inspected on this path.
                self.actual_start();
            }
            DelayMsg::Stop => {
                // C: obs_output_actual_stop(output, false, dd->ts).
                self.actual_stop(false, dd.ts);
            }
        }
    }

    /// C: `process_delay` (obs-output-delay.c:135–141, R72): the delay
    /// callback the encoders call — stamp + append the packet, then drain
    /// the queue **only here** (no timer: Q-9 — a delayed stop with no
    /// further packets never completes). `packet_time` = the frame
    /// timing record when one came with the packet (R09 content — out of
    /// scope, carried faithfully).
    pub fn process_delay(
        &mut self,
        packet: &mut EncoderPacket,
        packet_time: Option<&EncoderPacketTime>,
    ) {
        let t = self.host.now_ns();
        self.push_packet(packet, packet_time, t);
        while let Some(dd) = self.pop_packet(t) {
            self.process_delay_data(dd);
        }
    }

    /// C: `obs_output_delay_start` (obs-output-delay.c:148–181, R71):
    /// push a START message stamped with the clock; when the delay is
    /// not yet active require `can_begin_data_capture` +
    /// `initialize_encoders`; increment `delay_restart_refs`; if the
    /// delay was already active emit `starting` and return true;
    /// otherwise run `begin_data_capture` (cleaning up the queue on
    /// failure). The plugin `start` is NOT called yet — it runs when the
    /// START message is released (R72).
    pub fn delay_start(&mut self) -> bool {
        let now = self.host.now_ns();
        let dd = DelayData::message(DelayMsg::Start, now);

        if !self.delay_active {
            // C: obs_output_can_begin_data_capture — the delay_active
            // short-circuit comes first (obs-output.c:2570), but here
            // delay_active is false, so the internal media check is the
            // whole guard.
            if !self.host.can_begin_media() {
                return false;
            }
            if !self.initialize_encoders() {
                return false;
            }
        }

        self.queue.push_back(dd);
        // C: os_atomic_inc_long(&output->delay_restart_refs).
        self.delay_restart_refs += 1;

        if self.delay_active {
            // C: do_output_signal(output, "starting") — a restart.
            self.host.signal(OutputSignal::Starting);
            return true;
        }

        if !self.begin_data_capture() {
            // C: obs_output_cleanup_delay(output); return false.
            self.cleanup_delay();
            return false;
        }

        true
    }

    /// C: `obs_output_delay_stop` (obs-output-delay.c:183–193, R73):
    /// push a STOP message stamped with the clock + emit `stopping`. The
    /// plugin `stop` runs when the message is released by a later packet
    /// — and receives that stamp (Q-9: nothing drains the queue without
    /// a packet arriving).
    pub fn delay_stop(&mut self) {
        let now = self.host.now_ns();
        let dd = DelayData::message(DelayMsg::Stop, now);
        self.queue.push_back(dd);
        self.host.signal(OutputSignal::Stopping);
    }

    /// C: `obs_output_cleanup_delay` (obs-output-delay.c:83–98, R73):
    /// free every queued entry (the packet owners drop — the C's
    /// `obs_encoder_packet_release` per PACKET entry), `active_delay_ns
    /// = 0`, `delay_restart_refs = 0`.
    pub fn cleanup_delay(&mut self) {
        // C: while (delay_data.size) { pop; if PACKET → release } —
        // VecDeque::clear drops every entry (the owners release at
        // zero).
        self.queue.clear();
        self.active_delay_ns = 0;
        self.delay_restart_refs = 0;
    }

    // ── the begin path (obs-output.c) ─────────────────────────────────────

    /// C: `obs_output_initialize_encoders` (obs-output.c:2625): the
    /// active short-circuit (`if (active) return delay_active`), then
    /// the per-type initialisation.
    fn initialize_encoders(&mut self) -> bool {
        if self.active {
            return self.delay_active;
        }
        if self.host.flag_video() && !self.host.initialize_video_encoders() {
            return false;
        }
        if self.host.flag_audio() && !self.host.initialize_audio_encoders() {
            return false;
        }
        true
    }

    /// C: `hook_data_capture` (obs-output.c:2488) — the encoded branch's
    /// delay wiring: `reset_packet_data` under the interleaved mutex
    /// (R40 — the interleaver's packet-state reset, P2-24), then
    /// `active_delay_ns = delay_sec * 1e9`, `delay_cur_flags =
    /// delay_flags`, store the real callback, arm `process_delay` as the
    /// encoders' callback, `delay_active = true`, the `log info` line;
    /// then start the audio + video encoders (the C's order: audio first
    /// — no observable lines).
    fn hook_data_capture(&mut self) {
        let has_video = self.host.flag_video();
        let has_audio = self.host.flag_audio();

        if self.host.flag_encoded() {
            // C: pthread_mutex_lock(&output->interleaved_mutex);
            //    reset_packet_data(output);
            //    pthread_mutex_unlock(&output->interleaved_mutex);
            // (the port: the single-threaded model — no lock.)
            self.host.reset_packet_data();
            if self.delay_sec != 0 {
                self.active_delay_ns = u64::from(self.delay_sec) * 1_000_000_000;
                self.delay_cur_flags = self.delay_flags;
                // C: delay_callback = encoded_callback; encoded_callback
                // = process_delay — the port: the real callback stays
                // behind the host seam ([`DelayHost::delay_callback`]),
                // the encoders' callback becomes process_delay.
                self.delay_active = true;
                let preserve = (self.delay_flags & OBS_OUTPUT_DELAY_PRESERVE) != 0;
                self.host.log(
                    LogLevel::Info,
                    format!(
                        "Output '{}': {} second delay active, preserve on disconnect is {}",
                        self.host.output_name(),
                        self.delay_sec,
                        if preserve { "on" } else { "off" },
                    ),
                );
            }
            let via_delay = self.delay_active;
            if has_audio {
                self.host.start_audio_encoders(via_delay);
            }
            if has_video {
                self.host.start_video_encoders(via_delay);
            }
        }
        // C: the raw branch (raw video/audio connections) — not encoded
        // scope (R70: the delay is encoded-only).
    }

    /// C: `begin_delayed_capture` (obs-output.c:2652–2674, R72): the
    /// delayed capture begins — already capturing → false; else reset
    /// the packet state (P2-24), set `delay_capturing`, emit
    /// `reconnect_success` (when reconnecting — clearing it) or `start`.
    fn begin_delayed_capture(&mut self) -> bool {
        if self.delay_capturing {
            return false;
        }
        // C: pthread_mutex_lock(&output->interleaved_mutex);
        //    reset_packet_data(output);
        //    os_atomic_set_bool(&output->delay_capturing, true);
        //    pthread_mutex_unlock(&output->interleaved_mutex);
        // (the port: the single-threaded model — no lock.)
        self.host.reset_packet_data();
        self.delay_capturing = true;

        if self.reconnecting {
            self.host.signal(OutputSignal::ReconnectSuccess);
            self.reconnecting = false;
        } else {
            self.host.signal(OutputSignal::Start);
        }
        true
    }

    /// C: `obs_output_begin_data_capture` (obs-output.c:2758): the delay
    /// short-circuit (`begin_delayed_capture`), the active guard,
    /// `total_frames = 0`, the raw reset (n/a), the media check,
    /// `data_active`, `hook_data_capture`, `calculate_batch_size`, the
    /// service activate (n/a — no service flag in the delay scope),
    /// `activate`, `active = true`, then the signal choice
    /// (reconnect → `reconnect_success`; delay → `starting`; else
    /// `start`). The AV encoder pairing (`pair_encoders`, R06(a)) is
    /// P4-22 — no observable effect here.
    pub fn begin_data_capture(&mut self) -> bool {
        if self.delay_active {
            return self.begin_delayed_capture();
        }
        if self.active {
            return false;
        }

        self.host.reset_total_frames();
        // C: reset_raw_output — raw branch, n/a.
        if !self.host.can_begin_media() {
            return false;
        }

        self.data_active = true;
        self.hook_data_capture();
        self.host.calculate_batch_size();
        // C: obs_service_activate — n/a (no service).
        self.host.signal(OutputSignal::Activate);
        self.active = true;

        if self.reconnecting {
            self.host.signal(OutputSignal::ReconnectSuccess);
            self.reconnecting = false;
        } else if self.delay_active {
            self.host.signal(OutputSignal::Starting);
        } else {
            self.host.signal(OutputSignal::Start);
        }

        true
    }

    // ── the start path (obs-output.c) ─────────────────────────────────────

    /// C: `obs_output_start` (obs-output.c:397): the service gate (n/a
    /// — no service flag in the delay scope) + the delay branch
    /// (`delay_sec != 0` → `delay_start`, R71) vs the non-delay branch
    /// (`actual_start` + `starting`).
    pub fn output_start(&mut self) -> bool {
        if self.delay_sec != 0 {
            return self.delay_start();
        }
        if self.actual_start() {
            self.host.signal(OutputSignal::Starting);
            return true;
        }
        false
    }

    /// C: `obs_output_can_begin_data_capture` (obs-output.c:2562 — the
    /// PUBLIC guard the runner's plugin start calls):
    /// `delay_active → true`, `active → false`, else the internal media
    /// check ([`DelayHost::can_begin_media`], obs-output.c:1353). The
    /// C's `data_capture_ending` join (obs-output.c:2574–2575) is not
    /// reachable here (no end-of-capture thread is pending while a
    /// start runs).
    fn can_begin_data_capture(&self) -> bool {
        if self.delay_active {
            return true;
        }
        if self.active {
            return false;
        }
        self.host.can_begin_media()
    }

    /// C: `obs_output_actual_start` (obs-output.c:359): wait the
    /// stopping event (the C blocks; every delay flow has it signalled
    /// here — the initial state, a completed stop, or
    /// `end_data_capture_internal`'s early-return path — the port
    /// asserts the invariant instead of blocking), `stop_code = 0`,
    /// free the last error (none in the model), the plugin `start`
    /// (with the autobegin completion — the plugin's `begin_data_capture`
    /// call routed through [`DelayOutput::begin_data_capture`]), the
    /// drawn/lagged counters on success, the `delay_restart_refs`
    /// decrement, the caption-track reset (n/a — no captions).
    pub fn actual_start(&mut self) -> bool {
        // C: os_event_wait(output->stopping_event) — manual event,
        // signalled in every flow that reaches here (see the docs).
        assert!(
            self.stopping_event_signalled,
            "actual_start: the stopping event is not signalled — the C \
             would block here (a delay-flow invariant the dl_* vectors \
             never violate)"
        );
        self.stop_code = 0;
        // C: bfree(last_error_message) — the model carries none.

        let success = match self.host.plugin_start() {
            PluginStart::Run { autobegin } => {
                if autobegin {
                    // C: the plugin's start body (the runner's
                    // fout_start, encoutput_runner.c:157–166): the
                    // PUBLIC obs_output_can_begin_data_capture guard +
                    // initialize + begin.
                    if !self.can_begin_data_capture() || !self.initialize_encoders() {
                        self.host.plugin_cannot_begin();
                        false
                    } else {
                        let r = self.begin_data_capture();
                        self.host.plugin_begin_result(r);
                        // C: fout_start returns true regardless of
                        // begin's result — the result is only printed
                        // (encoutput_runner.c:163–166).
                        true
                    }
                } else {
                    true
                }
            }
            PluginStart::Fail { signal_stop_code } => {
                // C: the plugin's signal_stop inside its start callback
                // (the runner's fail_code path — out_start_failures'
                // surface, P4-23; the dl_* vectors never fail a start).
                if let Some(code) = signal_stop_code {
                    self.signal_stop(code);
                }
                false
            }
        };

        if success {
            let (total, lagged) = self.host.video_counters();
            self.starting_drawn_count = total;
            self.starting_lagged_count = lagged;
        }

        // C: if (os_atomic_load_long(&output->delay_restart_refs))
        // os_atomic_dec_long(...).
        if self.delay_restart_refs != 0 {
            self.delay_restart_refs -= 1;
        }

        // C: the caption-track reset loop — n/a (no captions).
        success
    }

    // ── the stop paths (obs-output.c; Q-8/R73/R74) ────────────────────────

    /// C: `stopping` (obs-output.c:45) — the stopping event is reset.
    fn stopping(&self) -> bool {
        !self.stopping_event_signalled
    }

    /// C: `obs_output_actual_stop` (obs-output.c:472): the pause
    /// unpause (no-op without CAN_PAUSE), the stopping-event reset, the
    /// reconnect cancel (signal the reconnect stop event + join — the
    /// model: cancel the pending attempt), then:
    ///
    /// - **force branch (R74, Q-8)**: with the delay active —
    ///   `call_stop = delay_capturing` (the plugin `stop` is skipped if
    ///   the delayed START has not been released yet), clear
    ///   `delay_active`/`delay_capturing`, `stop_code = 0`,
    ///   `end_data_capture` (which emits the **first** `stop` signal),
    ///   signal the stopping event; then the plugin `stop` runs (when
    ///   `call_stop`) — its autoend `end_data_capture` on the now-inactive
    ///   output emits the **second** `stop` signal (Q-8);
    /// - the non-force branch: `call_stop = true` → the plugin `stop`
    ///   with the given `ts` (R73: the STOP message's stamp).
    pub fn actual_stop(&mut self, force: bool, ts: u64) {
        // C: bool call_stop = true; — the port keeps the C's shape via
        // the `force && delay_active` branch below (every other path
        // leaves call_stop = true, as the C's else-branches do).
        let mut call_stop = true;

        // C: if (stopping(output) && !force) return;
        if self.stopping() && !force {
            return;
        }

        // C: obs_output_pause(output, false).
        let _ = self.host.pause(false);

        // C: os_event_reset(output->stopping_event).
        self.stopping_event_signalled = false;

        // C: was_reconnecting = reconnecting(output) &&
        // !delay_active(output) — read BEFORE the reconnect cancel.
        let was_reconnecting = self.reconnecting && !self.delay_active;

        // C: if (reconnecting) { os_event_signal(reconnect_stop_event);
        // if (thread_active) pthread_join(reconnect_thread); } — the
        // join waits the thread out; the thread sees the stop event and
        // clears `reconnecting` (the port: cancel the pending attempt).
        if self.reconnecting {
            self.reconnect_stop_signalled = true;
            self.reconnect_attempt_pending = false;
            self.reconnecting = false;
        }

        // C: if (force) { if (delay_active) { … } else { call_stop =
        // true; } } else { call_stop = true; } — flattened (the else
        // paths leave call_stop = true).
        if force && self.delay_active {
            // R74: call_stop = delay_capturing (Q-8's first stop
            // signal comes from the end_data_capture below).
            call_stop = self.delay_capturing;
            self.delay_active = false;
            self.delay_capturing = false;
            self.stop_code = OBS_OUTPUT_SUCCESS;
            self.end_data_capture();
            // C: os_event_signal(output->stopping_event).
            self.stopping_event_signalled = true;
        }

        if call_stop {
            // C: output->context.data && call_stop → info.stop(data, ts)
            // (the harness's outputs always carry plugin data).
            let PluginStop::Ran { autoend } = self.host.plugin_stop(ts);
            // C: the plugin's autoend end_data_capture — Q-8's
            // second stop signal on a force-stopped delayed output.
            if autoend {
                self.end_data_capture();
            }
        } else if was_reconnecting {
            // C: the was_reconnecting branch (no plugin data or
            // call_stop == false).
            self.stop_code = OBS_OUTPUT_SUCCESS;
            self.emit_stop_signal();
            self.stopping_event_signalled = true;
        }

        // C: the caption-queue free + da_clear(keyframe_group_tracking)
        // — n/a (no captions, no keyframe groups in the delay scope).
    }

    /// C: `obs_output_stop` (obs-output.c:527): the active/reconnecting
    /// guards; reconnecting → `force_stop` (R63); the delay branch
    /// (R73: `flag_encoded && active_delay_ns` → `delay_stop` — the STOP
    /// message + `stopping`, nothing else until a packet arrives, Q-9);
    /// else the immediate stop (`stopping` + `actual_stop(false, now)`).
    pub fn output_stop(&mut self) {
        // C: obs_output_valid + context.data — always.
        if !self.active && !self.reconnecting {
            return;
        }
        if self.reconnecting {
            // R63: stop/force_stop while reconnecting cancels it via
            // the force path.
            self.force_stop();
            return;
        }

        if self.host.flag_encoded() && self.active_delay_ns != 0 {
            self.delay_stop();
        } else if !self.stopping() {
            self.host.signal(OutputSignal::Stopping);
            let now = self.host.now_ns();
            self.actual_stop(false, now);
        }
    }

    /// C: `obs_output_force_stop` (obs-output.c:549, R74): the
    /// `stopping` guard (`stop_code = 0` + `stopping` signal when not
    /// already stopping), then `actual_stop(true, 0)` — the delayed
    /// output's queue is dropped by the end thread's `cleanup_delay`
    /// (`dl_force_stop`: queue 2 → 0) and the plugin `stop` is called
    /// immediately with timestamp 0 (when `delay_capturing`).
    pub fn force_stop(&mut self) {
        if !self.stopping() {
            self.stop_code = 0;
            self.host.signal(OutputSignal::Stopping);
        }
        self.actual_stop(true, 0);
    }

    // ── the end path (obs-output.c; R73/R75) ──────────────────────────────

    /// The `stop` signal emission (C: `signal_stop`, obs-output.c:2551 —
    /// `code` = `stop_code`, `last_error` via the host).
    fn emit_stop_signal(&mut self) {
        let code = self.stop_code;
        self.host.signal(OutputSignal::Stop { code });
    }

    /// C: `obs_output_end_data_capture_internal` (obs-output.c:2875):
    /// the inactive short-circuit (signal path: `stop`, `stop_code = 0`
    /// and the stopping event); the **delay branch (R75)**:
    /// `delay_capturing = false`; while `delay_restart_refs != 0` the
    /// queue and `delay_active` are **kept** (signal the stopping event,
    /// return — the reconnect keeps the buffer); else `delay_active =
    /// false` and the normal teardown proceeds (`data_active = false`,
    /// `log_frame_info`, join any pending end thread, create the new
    /// one — the model: pending work), then the signal path.
    fn end_data_capture_internal(&mut self, signal: bool) {
        if !self.active || !self.data_active {
            if signal {
                self.emit_stop_signal();
                self.stop_code = OBS_OUTPUT_SUCCESS;
                self.stopping_event_signalled = true;
            }
            return;
        }

        if self.delay_active {
            self.delay_capturing = false;

            if self.delay_restart_refs == 0 {
                self.delay_active = false;
            } else {
                // R75: the reconnect keeps the queue + delay_active.
                self.stopping_event_signalled = true;
                return;
            }
        }

        self.data_active = false;

        if self.host.flag_video() {
            self.log_frame_info();
        }

        // C: if (data_capture_ending) pthread_join(end_data_capture_thread).
        if self.end_thread_pending {
            self.run_pending_end_thread();
        }

        // C: pthread_create(end_data_capture_thread) — the fake core
        // holds it back until the script's settle point; the port:
        // pending work.
        self.end_thread_pending = true;

        if signal {
            self.emit_stop_signal();
            self.stop_code = OBS_OUTPUT_SUCCESS;
        }
    }

    /// C: `obs_output_end_data_capture` (obs-output.c:2933 —
    /// `end_data_capture_internal(output, true)`).
    pub fn end_data_capture(&mut self) {
        self.end_data_capture_internal(true);
    }

    /// C: `end_data_capture_thread` (obs-output.c:2837): stop the
    /// encoders (video first, then audio — the plugin `destroy` lines),
    /// `cleanup_delay` when `active_delay_ns != 0` (R73: every queued
    /// entry is freed — `dl_stop_drop`'s behind-STOP drop,
    /// `dl_force_stop`'s queue 2 → 0), `deactivate`, `active = false`,
    /// signal the stopping event.
    pub fn run_pending_end_thread(&mut self) {
        assert!(
            self.end_thread_pending,
            "run_pending_end_thread: no end-of-capture thread is pending"
        );
        self.host.stop_encoders();
        if self.active_delay_ns != 0 {
            self.cleanup_delay();
        }
        self.host.signal(OutputSignal::Deactivate);
        self.active = false;
        self.stopping_event_signalled = true;
        self.end_thread_pending = false;
    }

    /// Run the pending end-of-capture thread if one is pending (the
    /// conformance runner's `settle()` — `gen/encoutput_runner.c:322`:
    /// the held-back `tramp_main` threads run at the script's settle
    /// points; the replays call this after every command).
    pub fn settle(&mut self) {
        if self.end_thread_pending {
            self.run_pending_end_thread();
        }
    }

    // ── the reconnect paths (obs-output.c; R60/R61/R75) ───────────────────

    /// C: `can_reconnect` (obs-output.c:3008, R60): the callback is only
    /// consulted when `retry_max != 0` (absent counts as allowed);
    /// reconnecting needs a non-SUCCESS code, a configured reconnect
    /// needs DISCONNECTED.
    fn can_reconnect(&self, code: i32) -> bool {
        let reconnect_active = self.reconnect_retry_max != 0;
        if reconnect_active && !self.host.reconnect_cb(code).unwrap_or(true) {
            return false;
        }
        (self.reconnecting && code != OBS_OUTPUT_SUCCESS)
            || (reconnect_active && code == OBS_OUTPUT_DISCONNECTED)
    }

    /// C: `obs_output_signal_stop` (obs-output.c:3019, R75): `stop_code
    /// = code`; the reconnect branch — `delay_restart_refs++` while the
    /// delay is active, `end_data_capture_internal(false)` (the queue +
    /// `delay_active` survive — R75), `output_reconnect`; else clear
    /// `delay_active`/`reconnecting` + `end_data_capture`.
    pub fn signal_stop(&mut self, code: i32) {
        self.stop_code = code;

        if self.can_reconnect(code) {
            if self.delay_active {
                // R75: the restart's START message path or actual_start
                // decrements the counter.
                self.delay_restart_refs += 1;
            }
            self.end_data_capture_internal(false);
            self.output_reconnect();
        } else {
            if self.delay_active {
                self.delay_active = false;
            }
            if self.reconnecting {
                self.reconnecting = false;
            }
            self.end_data_capture();
        }
    }

    /// C: `output_reconnect` (obs-output.c:2957, R61 — the
    /// first-attempt scheduling the `dl_reconnect_*` vectors observe):
    /// the already-reconnecting-with-stop-event short-circuit, the
    /// retry reset, the retry-exhaustion path (`stop_code =
    /// DISCONNECTED`, clear `reconnecting` **and** `delay_active`,
    /// `end_data_capture` — R75's tail), the reconnect start (reset the
    /// stop event), the backoff scaling (`retries != 0`: `cur_msec *
    /// exp`, capped — the port: f32 multiply + truncate as the C), the
    /// attempt count, `stop_code = DISCONNECTED`, the reconnect thread
    /// (the model: pending work), the `log info` line + the `reconnect`
    /// signal (`timeout_sec = cur_msec / 1000`).
    fn output_reconnect(&mut self) {
        // C: if (reconnecting && os_event_try(reconnect_stop_event) !=
        // EAGAIN) { reconnecting = false; return; } — the stop event
        // signalled means the thread is being cancelled.
        if self.reconnecting && self.reconnect_stop_signalled {
            self.reconnecting = false;
            return;
        }

        if !self.reconnecting {
            self.reconnect_retry_cur_msec = self.reconnect_retry_sec * 1000;
            self.reconnect_retries = 0;
        }

        if self.reconnect_retries >= self.reconnect_retry_max {
            // R75: retries exhausted — delay_active cleared BEFORE the
            // end_data_capture.
            self.stop_code = OBS_OUTPUT_DISCONNECTED;
            self.reconnecting = false;
            if self.delay_active {
                self.delay_active = false;
            }
            self.end_data_capture();
            return;
        }

        if !self.reconnecting {
            self.reconnecting = true;
            // C: os_event_reset(reconnect_stop_event).
            self.reconnect_stop_signalled = false;
        }

        if self.reconnect_retries != 0 {
            // C: (uint32_t)(cur_msec * exp) — uint32 * float → f32
            // multiply, truncating cast; capped at 900000.
            self.reconnect_retry_cur_msec =
                (self.reconnect_retry_cur_msec as f32 * self.reconnect_retry_exp) as u32;
            if self.reconnect_retry_cur_msec > RECONNECT_RETRY_MAX_MSEC {
                self.reconnect_retry_cur_msec = RECONNECT_RETRY_MAX_MSEC;
            }
        }

        self.reconnect_retries += 1;
        self.stop_code = OBS_OUTPUT_DISCONNECTED;

        // C: pthread_create(reconnect_thread) — the model: the attempt
        // is pending; reconnect_fire expires its timer.
        self.reconnect_attempt_pending = true;

        self.host.log(
            LogLevel::Info,
            format!(
                "Output '{}': Reconnecting in {:.2} seconds..",
                self.host.output_name(),
                (self.reconnect_retry_cur_msec as f64 / 1000.0) as f32,
            ),
        );
        self.host.signal(OutputSignal::Reconnect {
            timeout_sec: i64::from(self.reconnect_retry_cur_msec / 1000),
        });
    }

    /// The reconnect attempt's timer expiry (the C's `fire` — the
    /// conformance fake core's `eo_gate`, `gen/encoutput_out.c`'s
    /// `eo_event_timedwait`): the pending reconnect thread's
    /// `os_event_timedwait` returns ETIMEDOUT → `obs_output_actual_start`
    /// (R62); then the thread detaches itself (the stop event still
    /// reset) or clears `reconnecting` (signalled first).
    pub fn reconnect_fire(&mut self) {
        assert!(
            self.reconnect_attempt_pending,
            "reconnect_fire: no pending reconnect attempt"
        );
        self.reconnect_attempt_pending = false;

        if self.reconnect_stop_signalled {
            // The timedwait would have returned 0 (the stop event was
            // signalled first): no actual_start; the thread clears
            // reconnecting.
            self.reconnecting = false;
            return;
        }

        // C: os_event_timedwait(...) == ETIMEDOUT → actual_start.
        let _ = self.actual_start();

        // C: if (os_event_try(reconnect_stop_event) == EAGAIN)
        // pthread_detach (the thread is gone; `reconnecting` stays as
        // actual_start left it); else reconnecting = false.
        if self.reconnect_stop_signalled {
            self.reconnecting = false;
        }
    }

    // ── log_frame_info (obs-output.c:424) ─────────────────────────────────

    /// C: `log_frame_info` (obs-output.c:424–466): the `stopping` line,
    /// the total-frames/drawn-frames lines — the `(N attempted)` forms
    /// carry `(total - dropped, total)` / `(drawn - lagged, drawn)` (the
    /// C's argument order, obs-output.c:445–455) — and the two percentage
    /// lines (obs-output.c:457–466; never exercised in the `dl_*` scope:
    /// drawn = 0, dropped = 0 — ported faithfully anyway). The u32
    /// counters wrap as the C's.
    fn log_frame_info(&mut self) {
        let (video_total, video_lagged) = self.host.video_counters();
        let drawn = video_total.wrapping_sub(self.starting_drawn_count);
        let lagged = video_lagged.wrapping_sub(self.starting_lagged_count);
        let dropped = self.host.get_dropped_frames();
        let total = self.host.total_frames();

        // C: double percentage_lagged / percentage_dropped
        // (obs-output.c:435–440) — computed up front, guarded by drawn /
        // dropped (the denominators stay non-zero where they are used).
        let percentage_lagged = if drawn != 0 {
            f64::from(lagged) / f64::from(drawn) * 100.0
        } else {
            0.0
        };
        let percentage_dropped = if dropped != 0 {
            f64::from(dropped) / f64::from(total) * 100.0
        } else {
            0.0
        };

        self.host.log(
            LogLevel::Info,
            format!("Output '{}': stopping", self.host.output_name()),
        );
        if dropped == 0 || total == 0 {
            self.host.log(
                LogLevel::Info,
                format!(
                    "Output '{}': Total frames output: {total}",
                    self.host.output_name()
                ),
            );
        } else {
            // C: int total = output->total_frames; … total - dropped
            // (int arithmetic, obs-output.c:431–450) — the C prints
            // `(total - dropped, total)` (obs-output.c:445–449).
            self.host.log(
                LogLevel::Info,
                format!(
                    "Output '{}': Total frames output: {} ({} attempted)",
                    self.host.output_name(),
                    total as i32 - dropped,
                    total as i32
                ),
            );
        }
        if lagged == 0 || drawn == 0 {
            self.host.log(
                LogLevel::Info,
                format!(
                    "Output '{}': Total drawn frames: {drawn}",
                    self.host.output_name()
                ),
            );
        } else {
            // C: "Total drawn frames: drawn - lagged (drawn attempted)"
            // (obs-output.c:453–455).
            self.host.log(
                LogLevel::Info,
                format!(
                    "Output '{}': Total drawn frames: {} ({} attempted)",
                    self.host.output_name(),
                    drawn - lagged,
                    drawn
                ),
            );
        }
        // C: the two percentage lines (obs-output.c:457–466).
        if drawn != 0 && lagged != 0 {
            self.host.log(
                LogLevel::Info,
                format!(
                    "Output '{}': Number of lagged frames due to rendering lag/stalls: {lagged} ({percentage_lagged:.1}%)",
                    self.host.output_name()
                ),
            );
        }
        if total != 0 && dropped != 0 {
            self.host.log(
                LogLevel::Info,
                format!(
                    "Output '{}': Number of dropped frames due to insufficient bandwidth/connection stalls: {dropped} ({percentage_dropped:.1}%)",
                    self.host.output_name()
                ),
            );
        }
    }

    // ── the state snapshot (the conformance state line) ───────────────────

    /// The delay + output state snapshot (the harness's `state` line —
    /// the interleaver fields come from the host's interleaver: `queued`/
    /// `recv_*`/`hi_*`/`voff`/`aoff`/`batch` are the harness's own reads
    /// of [`crate::interleave::Interleaver`], P2-24).
    #[must_use]
    pub fn state(&self) -> DelayOutputState {
        DelayOutputState {
            active: self.active,
            data_active: self.data_active,
            delay_active: self.delay_active,
            delay_capturing: self.delay_capturing,
            reconnecting: self.reconnecting,
            stopping: self.stopping(),
            stop_code: self.stop_code,
            total_frames: self.host.total_frames(),
            delay_ns: self.active_delay_ns,
            refs: self.delay_restart_refs,
            queue_len: self.queue.len(),
            retries: self.reconnect_retries,
            cur_msec: self.reconnect_retry_cur_msec,
        }
    }

    /// The delay-queue length (the `queue` line's `delayq`).
    #[must_use]
    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    /// The host seam (inspection access for the conformance harness —
    /// the interleaver lives behind it; P4-23 absorbs the output object
    /// and the seam goes away with it).
    #[must_use]
    pub const fn host(&self) -> &H {
        &self.host
    }

    /// As [`DelayOutput::host`], mutable (the harness routes the arriving
    /// packets to the interleaver through it).
    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── a minimal in-crate host for the queue-mechanics unit tests ────────
    // (the conformance fake core — the full DelayHost — lives in
    // tests/common/delay.rs; the vector replays + the done-when
    // behaviour tests drive that.)

    #[derive(Default)]
    struct MiniHost {
        clock: u64,
        encoded: bool,
        video_connected: bool,
        audio_connected: bool,
        signals: Vec<OutputSignal>,
        logs: Vec<(LogLevel, String)>,
        delivered: Vec<(i64, i64)>, // (pts, dts_usec) of the delivered packets
        plugin_autobegin: bool,
        stop_calls: Vec<u64>,
        initialized: usize,
        encoders_started: usize,
        encoders_stopped: usize,
        batch: usize,
        /// C: `output->total_frames` — the interleaver's counter (P2-24;
        /// the mini host stands in for the interleaver behind the seam).
        total_frames: u32,
        // ── the log_frame_info / autobegin pins (bug-review fixes) ───────
        /// The fake core's `obs->video.total_frames` (0 in the dl scope).
        video_total: u32,
        /// The fake core's `obs->video.lagged_frames` (0 in the dl scope).
        video_lagged: u32,
        /// The plugin's dropped-frames counter (0 in the dl scope).
        dropped: i32,
        /// The `plugin out … begin_data_capture -> %d` results as emitted.
        begin_results: Vec<bool>,
        /// How often the plugin's "cannot begin" branch ran.
        cannot_begins: usize,
    }

    impl MiniHost {
        /// An encoded AV output with both media connected and the
        /// autobegin plugin shape (the `dl_*` scripts' configuration).
        // The zero-then-assign shape mirrors the C runner's bzalloc'd
        // config (gen/encoutput_runner.c); the fields are set per test.
        #[allow(clippy::field_reassign_with_default)]
        fn av() -> Self {
            let mut h = Self::default();
            h.encoded = true;
            h.video_connected = true;
            h.audio_connected = true;
            h.plugin_autobegin = true;
            h
        }
    }

    impl DelayHost for MiniHost {
        fn now_ns(&self) -> u64 {
            self.clock
        }
        fn output_name(&self) -> &str {
            "o"
        }
        fn flag_encoded(&self) -> bool {
            self.encoded
        }
        fn output_flags(&self) -> u32 {
            if self.encoded {
                7 // av|encoded — the dl scope's configuration
            } else {
                0
            }
        }
        fn flag_video(&self) -> bool {
            true
        }
        fn flag_audio(&self) -> bool {
            true
        }
        fn can_begin_media(&self) -> bool {
            self.video_connected && self.audio_connected
        }
        fn video_counters(&self) -> (u32, u32) {
            (self.video_total, self.video_lagged)
        }
        fn get_dropped_frames(&self) -> i32 {
            self.dropped
        }
        fn plugin_start(&mut self) -> PluginStart {
            PluginStart::Run {
                autobegin: self.plugin_autobegin,
            }
        }
        fn plugin_begin_result(&mut self, ok: bool) {
            self.begin_results.push(ok);
        }
        fn plugin_cannot_begin(&mut self) {
            self.cannot_begins += 1;
        }
        fn plugin_stop(&mut self, ts: u64) -> PluginStop {
            self.stop_calls.push(ts);
            // The runner's fake plugin defaults to autoend=1
            // (gen/encoutput_runner.c `ocfg.autoend` default) — Q-8's
            // second stop signal needs it.
            PluginStop::Ran { autoend: true }
        }
        fn reconnect_cb(&self, _code: i32) -> Option<bool> {
            None
        }
        fn last_error(&self) -> Option<&str> {
            None
        }
        fn initialize_video_encoders(&mut self) -> bool {
            self.initialized += 1;
            true
        }
        fn initialize_audio_encoders(&mut self) -> bool {
            self.initialized += 1;
            true
        }
        fn start_audio_encoders(&mut self, _via_delay: bool) {
            self.encoders_started += 1;
        }
        fn start_video_encoders(&mut self, _via_delay: bool) {
            self.encoders_started += 1;
        }
        fn stop_encoders(&mut self) {
            self.encoders_stopped += 1;
        }
        fn pause(&mut self, _pause: bool) -> bool {
            false
        }
        fn calculate_batch_size(&mut self) {
            self.batch += 5;
        }
        fn reset_packet_data(&mut self) {
            // The mini host has no interleaver — the reset is a no-op
            // (the production reset is pinned by interleave.rs's unit
            // tests + the il_* vector replays).
        }
        fn total_frames(&self) -> u32 {
            self.total_frames
        }
        fn reset_total_frames(&mut self) {
            self.total_frames = 0;
        }
        fn signal(&mut self, sig: OutputSignal) {
            self.signals.push(sig);
        }
        fn log(&mut self, level: LogLevel, msg: String) {
            self.logs.push((level, msg));
        }
        fn delay_callback(&mut self, packet: &mut EncoderPacket, _pt: Option<&EncoderPacketTime>) {
            self.delivered.push((packet.pts, packet.dts_usec));
        }
    }

    fn mini_out() -> DelayOutput<MiniHost> {
        let mut out = DelayOutput::new(MiniHost::av());
        out.set_delay(2, 0);
        out
    }

    fn pkt(pts: i64) -> EncoderPacket {
        EncoderPacket {
            pts,
            dts: pts,
            dts_usec: pts * 33, // a stand-in the delivery sink records
            ..Default::default()
        }
    }

    /// R72: a packet is released only when `now - ts > delay` —
    /// strictly greater (the done-when "delay of N seconds measured"
    /// core rule, at N = 2 here; the measured-delay test proper is in
    /// `tests/delay_behavior.rs`).
    #[test]
    fn release_is_strictly_greater_than_the_delay() {
        let mut out = mini_out();
        out.host.clock = 0;
        // Activate: START released by the first packet at t = 2s + 1ns.
        out.output_start();
        assert!(out.state().delay_active);
        assert_eq!(out.state().queue_len, 1); // the START message
        assert!(!out.state().delay_capturing);

        // t = exactly 2s: elapsed == delay → NOT released (strictly
        // greater required).
        out.host.clock = 2_000_000_000;
        out.process_delay(&mut pkt(0), None);
        assert!(!out.state().delay_capturing);
        assert_eq!(out.state().queue_len, 2); // START + the packet

        // t = 2s + 1ns: elapsed > delay → the START releases (the
        // plugin start runs), then the packet itself (ts 2s): elapsed
        // 1ns → held.
        out.host.clock = 2_000_000_001;
        out.process_delay(&mut pkt(1), None);
        assert!(out.state().delay_capturing);
        assert_eq!(out.state().refs, 0); // actual_start decremented
        assert_eq!(out.state().queue_len, 2); // both packets held

        // t = 4s + 1ns: the first packet (ts 2s) elapsed 2.000000001s
        // > 2s → delivers; the second (ts 2.000000001s) elapsed exactly
        // 2s → held; the new packet (ts 4s) held.
        out.host.clock = 4_000_000_001;
        out.process_delay(&mut pkt(2), None);
        assert_eq!(out.host.delivered.len(), 1);
        assert_eq!(out.host.delivered[0].0, 0); // the ts-2s packet (pts 0)
        assert_eq!(out.state().queue_len, 2);
    }

    /// R72: the drain happens **only when a packet arrives** — no
    /// timer. Advancing the clock without a packet changes nothing
    /// (Q-9's mechanism).
    #[test]
    fn drain_only_on_packet_arrival() {
        let mut out = mini_out();
        out.host.clock = 0;
        out.output_start();
        out.host.clock = 100_000_000_000; // 100 s pass — nothing runs.
        assert_eq!(out.state().queue_len, 1);
        assert!(!out.state().delay_capturing);
        assert!(out.host.stop_calls.is_empty());
    }

    /// Q-9/R73: a delayed stop never completes without further
    /// packets; when one arrives, the STOP releases with the stop
    /// request's timestamp, and the entries behind it are dropped by
    /// the end thread's cleanup (R73).
    #[test]
    fn delayed_stop_needs_a_later_packet() {
        let mut out = mini_out();
        out.host.clock = 0;
        out.output_start();
        // Release the START at 2s + 1ns.
        out.host.clock = 2_000_000_001;
        out.process_delay(&mut pkt(0), None);
        assert!(out.state().delay_capturing);
        assert_eq!(out.state().queue_len, 1); // the ts-2s packet held

        // Stop requested at 3s: only the STOP message + "stopping".
        out.host.clock = 3_000_000_000;
        out.output_stop();
        assert!(out.host.signals.contains(&OutputSignal::Stopping));
        assert_eq!(out.state().queue_len, 2); // the packet + the STOP
        assert!(out.host.stop_calls.is_empty()); // Q-9: nothing yet

        // 3.6s: packets queue BEHIND the STOP (the STOP's elapsed is
        // 0.6s — held).
        out.host.clock = 3_600_000_000;
        out.process_delay(&mut pkt(1), None);
        assert_eq!(out.state().queue_len, 3);
        assert!(out.host.stop_calls.is_empty());

        // 5.5s + 1ns: the earlier packet drains (elapsed 2.5s) and the
        // STOP releases (elapsed 2.000000001s > 2s) → actual_stop with
        // the STOP's stamp; the plugin's autoend end_data_capture keeps
        // the queue until the end thread runs (the C's settle point),
        // whose cleanup_delay drops the behind-STOP packets (R73).
        out.host.clock = 5_500_000_001;
        out.process_delay(&mut pkt(2), None);
        assert_eq!(out.host.stop_calls, vec![3_000_000_000]);
        assert_eq!(out.state().queue_len, 2); // the behind-STOP packets, pre-cleanup
        out.settle(); // the end thread (the C runs it at the settle point)
        assert_eq!(out.state().queue_len, 0); // the behind-STOP packets dropped
        assert_eq!(out.state().delay_ns, 0); // cleanup_delay
        assert_eq!(out.state().refs, 0);
    }

    /// R72/R75 (PRESERVE): while reconnecting with the PRESERVE flag
    /// the front entry is not released and `active_delay_ns = now -
    /// front.ts` — the delay grows with the outage.
    #[test]
    fn preserve_grows_the_delay_with_the_outage() {
        let mut out = DelayOutput::new(MiniHost::av());
        out.set_delay(2, OBS_OUTPUT_DELAY_PRESERVE);
        out.host.clock = 0;
        out.output_start();
        // Release the START at 2s + 1ns.
        out.host.clock = 2_000_000_001;
        out.process_delay(&mut pkt(0), None);
        assert!(out.state().delay_capturing);

        // The connection drops (R75: signal_stop with the reconnect
        // configured schedules the attempt).
        out.set_reconnect_settings(3, 1);
        out.signal_stop(OBS_OUTPUT_DISCONNECTED);
        assert!(out.state().reconnecting);
        assert_eq!(out.state().refs, 1);
        assert!(!out.state().delay_capturing); // the outage clears capturing

        // A packet arrives during the outage at 6s: the front (ts =
        // 2_000_000_001) is NOT released; active_delay_ns = 6s -
        // 2.000000001s = 3_999_999_999.
        out.host.clock = 6_000_000_000;
        out.process_delay(&mut pkt(1), None);
        assert_eq!(out.state().delay_ns, 3_999_999_999);
        assert_eq!(out.get_active_delay(), 3); // truncated seconds
        assert_eq!(out.state().queue_len, 2); // the front + the new packet
        assert!(out.host.delivered.is_empty());

        // The attempt succeeds (fire): reconnect_success, capturing
        // restored, refs decremented; the buffer is intact.
        out.reconnect_fire();
        assert!(!out.state().reconnecting);
        assert!(out.state().delay_capturing);
        assert_eq!(out.state().refs, 0);
        assert_eq!(out.state().queue_len, 2);
        assert!(out.host.signals.contains(&OutputSignal::ReconnectSuccess));
    }

    /// R75 (no PRESERVE): while reconnecting the delay stays at the
    /// configured value; packets arriving during the outage are
    /// consumed from the queue and dropped (not delivered —
    /// `delay_capturing` is false).
    #[test]
    fn no_preserve_drops_outage_packets() {
        let mut out = DelayOutput::new(MiniHost::av());
        out.set_delay(2, 0); // no PRESERVE
        out.host.clock = 0;
        out.output_start();
        out.host.clock = 2_000_000_001;
        out.process_delay(&mut pkt(0), None);
        assert!(out.state().delay_capturing);
        assert_eq!(out.state().queue_len, 1);

        out.set_reconnect_settings(3, 1);
        out.signal_stop(OBS_OUTPUT_DISCONNECTED);
        assert!(out.state().reconnecting);

        // 6s: elapsed(6s - 2.000000001s) = 3.999...s > 2s → the front
        // releases — but capturing is false → dropped, not delivered.
        out.host.clock = 6_000_000_000;
        out.process_delay(&mut pkt(1), None);
        assert!(out.host.delivered.is_empty()); // dropped (R75)
        assert_eq!(out.state().delay_ns, 2_000_000_000); // unchanged
        assert_eq!(out.state().queue_len, 1); // only the new packet

        out.reconnect_fire();
        assert!(out.state().delay_capturing);
    }

    /// R74/Q-8: force_stop of a delayed output — `call_stop =
    /// delay_capturing`, the queue is dropped, and the `stop` signal
    /// fires twice when the plugin's stop body autoends (the mini host
    /// models autoend = 1 — the runner's default; the double-signal
    /// shape is pinned here + by the dl_force_stop vector).
    #[test]
    fn force_stop_drops_the_queue_and_calls_stop() {
        let mut out = mini_out();
        out.host.clock = 0;
        out.output_start();
        out.host.clock = 2_000_000_001;
        out.process_delay(&mut pkt(0), None);
        assert!(out.state().delay_capturing);
        assert_eq!(out.state().queue_len, 1); // a held packet

        out.force_stop();
        assert!(!out.state().delay_active);
        assert!(!out.state().delay_capturing);
        assert_eq!(out.host.stop_calls, vec![0]); // ts = 0 (delay_capturing was true)
        // Q-8: the plugin's autoend end_data_capture on the now-
        // inactive output emits the SECOND stop signal (the first comes
        // from the force branch's end_data_capture).
        let stop_signals = out
            .host
            .signals
            .iter()
            .filter(|s| matches!(s, OutputSignal::Stop { .. }))
            .count();
        assert_eq!(stop_signals, 2);
        out.settle();
        assert_eq!(out.state().queue_len, 0); // the queue dropped
        assert_eq!(out.state().delay_ns, 0);
    }

    /// R74: force_stop BEFORE the delayed START released —
    /// `delay_capturing` is false → the plugin `stop` is skipped
    /// (`call_stop = delay_capturing`).
    #[test]
    fn force_stop_before_start_release_skips_plugin_stop() {
        let mut out = mini_out();
        out.host.clock = 0;
        out.output_start();
        // No packet arrives: the START is still queued, capturing false.
        assert!(!out.state().delay_capturing);

        out.force_stop();
        assert!(out.host.stop_calls.is_empty()); // skipped
        out.settle();
        assert_eq!(out.state().queue_len, 0);
        assert!(!out.state().delay_active);
    }

    /// R71: delay_start requires can_begin + initialize_encoders when
    /// the delay is not active yet; begin_data_capture failure cleans
    /// up the queue.
    #[test]
    fn delay_start_guards() {
        let mut host = MiniHost::av();
        host.video_connected = false; // media missing
        let mut out = DelayOutput::new(host);
        out.set_delay(2, 0);
        assert!(!out.output_start());
        assert_eq!(out.state().queue_len, 0); // nothing queued
        assert!(!out.state().delay_active);
    }

    /// R70: the encoded guard — set_delay on a non-encoded output
    /// warns and changes nothing.
    #[test]
    fn set_delay_warns_on_non_encoded() {
        let host = MiniHost {
            encoded: false,
            ..Default::default()
        };
        let mut out = DelayOutput::new(host);
        out.set_delay(5, 0);
        assert_eq!(out.get_delay(), 0);
        assert!(
            out.host
                .logs
                .iter()
                .any(|(l, m)| *l == LogLevel::Warning && m.contains("raw output"))
        );
    }

    /// R70: get_active_delay truncates to whole seconds.
    #[test]
    fn active_delay_truncates() {
        let mut out = mini_out();
        out.host.clock = 0;
        out.output_start();
        assert_eq!(out.get_active_delay(), 2);
        out.host.clock = 2_000_000_001;
        out.process_delay(&mut pkt(0), None);
        // PRESERVE would grow it; without PRESERVE it stays 2s.
        assert_eq!(out.get_active_delay(), 2);
        assert_eq!(out.state().delay_ns, 2_000_000_000);
    }

    /// Bug-review pin (log_frame_info): the `(N attempted)` lines carry
    /// the C's argument order — `(total - dropped, total)` /
    /// `(drawn - lagged, drawn)` (obs-output.c:445–455) — and the two
    /// percentage lines follow (obs-output.c:457–466). The `dl_*` scope
    /// never exercises these (drawn = 0, dropped = 0); the counters are
    /// set here directly.
    #[test]
    fn log_frame_info_pins_argument_order_and_percentage_lines() {
        let mut host = MiniHost::av();
        host.dropped = 3;
        let mut out = DelayOutput::new(host);
        out.set_delay(2, 0);
        out.output_start();
        // Release the queued START (actual_start captures the starting
        // counters — still (0, 0) here).
        out.host.clock = 2_000_000_001;
        out.process_delay(&mut pkt(0), None);
        assert!(out.state().delay_capturing);

        // Advance the fake core's counters + the interleaver's
        // total_frames (P2-24's surface — set directly), then tear the
        // capture down: log_frame_info runs from
        // end_data_capture_internal.
        out.host.video_total = 5;
        out.host.video_lagged = 2;
        out.host.total_frames = 8;
        out.end_data_capture();

        let msgs: Vec<&str> = out.host.logs.iter().map(|(_, m)| m.as_str()).collect();
        // drawn = 5 - 0 = 5, lagged = 2 - 0 = 2, dropped = 3, total = 8.
        assert!(msgs.contains(&"Output 'o': Total frames output: 5 (8 attempted)"));
        assert!(msgs.contains(&"Output 'o': Total drawn frames: 3 (5 attempted)"));
        assert!(msgs.contains(
            &"Output 'o': Number of lagged frames due to rendering lag/stalls: 2 (40.0%)"
        ));
        assert!(msgs.contains(&"Output 'o': Number of dropped frames due to insufficient bandwidth/connection stalls: 3 (37.5%)"));
    }

    /// Bug-review pin (actual_start's autobegin): the plugin's start
    /// body uses the PUBLIC `obs_output_can_begin_data_capture` guard —
    /// `delay_active` short-circuits to true even when the internal
    /// media check would refuse (obs-output.c:2569–2570;
    /// encoutput_runner.c:157–166).
    #[test]
    fn actual_start_autobegin_uses_the_public_guard() {
        let host = MiniHost::av();
        let mut out = DelayOutput::new(host);
        out.set_delay(2, 0);
        out.output_start(); // START queued; delay_active armed
        // Drop the media after the delay is armed: the public guard
        // short-circuits (delay_active) where the internal media check
        // would refuse.
        out.host.video_connected = false;
        out.host.clock = 2_000_000_001;
        out.process_delay(&mut pkt(0), None); // releases START
        assert_eq!(out.host.cannot_begins, 0);
        assert!(out.state().delay_capturing);
    }

    /// Bug-review pin (actual_start's autobegin): the plugin's start
    /// returns true regardless of `begin_data_capture`'s result — the
    /// result is only printed (encoutput_runner.c:163–166).
    #[test]
    fn actual_start_autobegin_ignores_the_begin_result() {
        let host = MiniHost::av();
        let mut out = DelayOutput::new(host);
        out.set_delay(2, 0);
        out.output_start();
        out.host.clock = 2_000_000_001;
        out.process_delay(&mut pkt(0), None); // START released: begin ok
        assert_eq!(out.host.begin_results, vec![true]);
        // A second actual_start: the delayed capture is already
        // capturing → begin_data_capture returns false; the plugin's
        // start still returns true.
        assert!(out.actual_start());
        assert_eq!(out.host.begin_results, vec![true, false]);
    }
}
