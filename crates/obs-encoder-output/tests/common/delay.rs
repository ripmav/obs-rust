//! The P2-23 encoutput delay replay harness (test tooling, not part of
//! the crate): a Rust port of the **in-scope** command loop of
//! `test/conformance/gen/encoutput_runner.c` for the `dl_*` scripts
//! (delay buffer + the output-side delay branches), driving the real
//! production code ([`obs_encoder_output::delay`]) and comparing against
//! the committed C-generated vectors
//! (`test/conformance/vectors/encoutput/dl_*.expected` — generated from
//! the pinned C toolchain driving the real `obs-output.c` +
//! `obs-output-delay.c`).
//!
//! # Scope
//!
//! The C runner drives the whole encoder/output object stack; the object
//! models (lifetimes, signals, the interleaver, the audio pipeline) are
//! P4-22/P4-23/P2-24. This harness models what the `dl_*` scripts
//! observe:
//!
//! - the delay buffer + the output-side delay branches (the production
//!   [`obs_encoder_output::delay::DelayOutput`] — the code under test),
//!   against the fake core of `gen/encoutput_runner.c` +
//!   `gen/encoutput_stubs.c` + `gen/encoutput_out.c` (the
//!   [`FakeOutputHost`] [`obs_encoder_output::delay::DelayHost`] impl:
//!   the fake encoder/output plugins, the blog/signal sinks, the fake
//!   clock, the held-back/gated threads — the port runs the end thread
//!   at the settle point and expires the reconnect attempt at `fire`,
//!   like `gen/encoutput_out.c`'s `eo_release`/`eo_gate`);
//! - `emit` (the runner's `emit_packet`: the packet defaults, the
//!   runner-static `serial` payload fill, `send_off_encoder_packet` —
//!   the real P2-22 ported packet path; the frame-timing record the
//!   runner queues for video is R09 — out of S-041 scope, §1.2, and no
//!   `dl_*` line observes it);
//! - the `set_delay`/`state`/`queue`/`info` inspection lines (the
//!   runner's formats).
//!
//! The **interleaver** (P2-24) is now modeled for real: the harness's
//! `FakeOutputHost` owns a real `Interleaver` that `delay_callback` feeds
//! the released packets into, and `InterleaveSink::send_packet` reproduces
//! the C runner's `plugin out … pkt` delivery line. So the
//! interleaver-dependent lines (`state`/`queue` with interleaver fields,
//! the `plugin out … pkt` lines, the delivery-dependent `log info` lines)
//! **are** reproducible — the `dl_start`/`dl_stop_drop` replays compare
//! the full committed vector byte-for-byte (the P2-23 exclusions are
//! gone); `dl_force_stop`/`dl_reconnect_*` never deliver, so they also
//! replay in full.
//!
//! Modeled C behaviour (each pinned by the vectors):
//!
//! - encoder/output creation timebases + the blog lines
//!   (obs-encoder.c/obs-output.c creation logs, the harness's
//!   `log <level> <msg>` sink — `gen/harness.h`);
//! - the output start path with delay (delay_start → initialize_encoders
//!   → plugin create lines → begin_data_capture → hook_data_capture's
//!   delay wiring + the batch-size log — R50's formula with Q-7's
//!   no-reset accumulation: the vectors pin 5, then 10 after the
//!   `dl_force_stop` restart);
//! - the plugin shape (the runner's `fout_start` autobegin / `fout_stop`
//!   autoend=1 default — Q-8's second stop signal needs it);
//! - the reconnect first-attempt scheduling (R60/R61: the
//!   `signal_stop` → `delay_restart_refs++` → `end_data_capture_internal`
//!   delay branch → `output_reconnect` → the `reconnect` signal; `fire`
//!   expires the attempt → `actual_start` → `begin_delayed_capture` →
//!   `reconnect_success` — R62/R75);
//! - `log_frame_info` (the `stopping`/total-frames/drawn-frames lines —
//!   the drawn/lagged counters are the fake core's, 0 in the `dl_*`
//!   scripts; `total_frames` is the interleaver's — the
//!   delivery-dependent line is excluded where it appears).

// The harness is shared by this crate's replay test files (the `common`
// module); each replay drives a subset of the commands, so the
// per-binary-unused methods/fields are structural, not dead weight (the
// C runner is one binary for the area).
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use obs_encoder_output::delay::{
    DelayHost, DelayOutput, EncoderPacketTime, LogLevel, OutputSignal, PluginStart, PluginStop,
};
use obs_encoder_output::interleave::{
    InterleaveCtx, InterleaveEncoder, InterleaveHost, Interleaver,
};
use obs_encoder_output::packet::EncoderPacket;
use obs_encoder_output::packet_path::{CallbackSink, EncoderType, PacketPathState};

use super::{expected_lines, script_lines};

// ── the runner's flag values (obs-output.h) ─────────────────────────────────

const OBS_OUTPUT_VIDEO: u32 = 1;
const OBS_OUTPUT_AUDIO: u32 = 2;
const OBS_OUTPUT_AV: u32 = 3;
const OBS_OUTPUT_ENCODED: u32 = 4;
/// C: `OBS_OUTPUT_MULTI_TRACK` / `OBS_OUTPUT_MULTI_TRACK_AUDIO` (obs-output.h:30,32).
const OBS_OUTPUT_MULTI_TRACK_AUDIO: u32 = 1 << 4;
/// C: `OBS_OUTPUT_MULTI_TRACK_VIDEO` (obs-output.h:33).
const OBS_OUTPUT_MULTI_TRACK_VIDEO: u32 = 1 << 6;

// ── the shared fake core (gen/encoutput_runner.c's tables + the stubs) ─────

/// One attached encoder (the runner's attach lists + the encoder fields
/// the lines observe).
#[derive(Debug, Clone)]
pub struct AttachedEnc {
    /// The encoder name (`ecfg.name`).
    pub name: String,
    /// `ecfg.video` (the encoder type).
    pub video: bool,
    /// The slot index (`set_venc o ENC IDX`).
    pub idx: usize,
    /// The audio `frame_size` (R50's audio interval; 0 for video).
    pub frame_size: usize,
}

/// The encoder table entry: the packet-path state (the real P2-22 port)
/// + the delivery outbox the registered callback feeds.
pub struct EncEntry {
    video: bool,
    /// `encoder->timebase_num/den` (set at creation — the media bind;
    /// obs-encoder.c:1225–1265).
    tb_num: i32,
    tb_den: i32,
    /// The audio plugin's `frame_size` (`ecfg.frame_size` — R50).
    frame_size: usize,
    /// The ported packet-path state (the production code under test).
    pp: PacketPathState,
    /// C: `encoder->active` (set by the first `obs_encoder_start` —
    /// `start_video/audio_encoders`; cleared by the stop/shutdown —
    /// `stop_encoders`). The `encstate` line's `active` field.
    active: bool,
    /// The outbox the encoder's callback pushes into (the C's callback
    /// chain: `send_off_encoder_packet` → the output's `process_delay`;
    /// the harness routes the outbox to the owning output's
    /// [`DelayOutput::process_delay`] — the C's callback fires inside
    /// `send_off`; the port drains it right after, observationally
    /// identical for the `dl_*`/`il_*` scripts — no line interleaves with
    /// the fan-out).
    outbox: Rc<RefCell<Vec<EncoderPacket>>>,
}

/// The fake core's media config (the `video`/`audio` commands —
/// `eo_config_video`/`eo_config_audio`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Media {
    fps_num: u32,
    fps_den: u32,
    sample_rate: u32,
}

/// One delivery recorded at `delay_callback` time.
///
/// The payload is **copied** into the record at call time: the
/// `EncoderPacket.data` block is owned by the queued packet's owner
/// (the `qp` in `process_delay_data`), which is dropped the moment the
/// callback returns — retaining the raw struct copy would leave every
/// record's `data` pointing at freed memory (a latent use-after-free
/// for any test reading the payload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredPacket {
    /// C: `packet->pts`.
    pub pts: i64,
    /// C: `packet->dts`.
    pub dts: i64,
    /// C: `packet->keyframe`.
    pub keyframe: bool,
    /// The payload bytes (`packet.data[..packet.size]`) — copied at
    /// callback time (see the struct docs).
    pub payload: Vec<u8>,
}

/// The shared fake core state (Rc-shared between the harness's command
/// loop and the [`FakeOutputHost`]s — the C's single-process tables).
#[derive(Default)]
pub struct DelayCore {
    /// The fake `os_gettime_ns` (the `clock` command).
    pub clock: u64,
    /// The trace channel (the runner's stdout — shared with the hosts).
    pub trace: Vec<String>,
    /// The media config.
    pub media: Media,
    /// The encoder table (by name).
    pub encs: BTreeMap<String, EncEntry>,
    /// The per-output attached encoders (slot order).
    pub attached: BTreeMap<String, Vec<AttachedEnc>>,
    /// The per-output delay-RELEASED packets (the `delay_callback` sink —
    /// the behaviour tests' delay-release record + the harness's
    /// interleaver-touched marker; the payload is copied at callback time
    /// — see [`DeliveredPacket`]). The interleaver's own sends are the
    /// `plugin out … pkt` trace lines (P2-24).
    pub delivered: BTreeMap<String, Vec<DeliveredPacket>>,
    /// The encoders the end thread destroyed (the harness drains after
    /// each settle — the C's `obs_encoder_shutdown` resets the
    /// packet-path state + the plugin data; the port resets the pp and
    /// re-registers the callback).
    pub destroyed: Vec<String>,
}

/// The fake output host (the [`DelayHost`] impl — the C's
/// `struct obs_output` surface the delay buffer drives + the fake
/// plugin/blog/signal sinks of `gen/encoutput_runner.c`).
pub struct FakeOutputHost {
    core: Rc<RefCell<DelayCore>>,
    /// `output->context.name`.
    name: String,
    /// `output->info.flags`.
    flags: u32,
    /// The runner's `ocfg.autobegin` (the plugin's start body requests
    /// `begin_data_capture` — what a real output plugin does in its
    /// start callback).
    autobegin: bool,
    /// The runner's `ocfg.autoend` (default 1 — Q-8's second stop
    /// signal comes from this).
    autoend: bool,
    /// The plugin-create state per encoder (`obs_encoder_initialize`
    /// → `info.create`; cleared by `obs_encoder_shutdown`).
    initialized: BTreeMap<String, bool>,
    /// The real interleaver (P2-24 — `crate::interleave::Interleaver`):
    /// the C's `struct obs_output` interleaver fields (the interleaved
    /// queue, the received flags, the offsets, the highest timestamps,
    /// the batch size, `total_frames`, the frame-timing queues). The
    /// harness reads its state for the `state`/`queue` lines + routes the
    /// arriving packets to it (the C's encoder callback).
    interleaver: Interleaver,
    /// C: `output->active` — mirrored from the `activate`/`deactivate`
    /// signals (the only transitions; the interleaver calls never
    /// interleave with them — the single-threaded model). The C's
    /// `interleave_packets` reads `active(output)` off the object; the
    /// host supplies it here (the emit path uses the real
    /// [`DelayOutput::state`]).
    active: bool,
}

impl FakeOutputHost {
    fn new(core: Rc<RefCell<DelayCore>>, name: &str, flags: u32, autobegin: bool) -> Self {
        Self {
            core,
            name: name.to_string(),
            flags,
            autobegin,
            autoend: true,
            initialized: BTreeMap::new(),
            interleaver: Interleaver::new(),
            active: false,
        }
    }

    /// Route an arriving packet to the interleaver (the C's encoder
    /// callback — `interleave_packets` for AV outputs; the emit path's
    /// non-delay branch). `active` is the C's `active(output)` (the
    /// caller reads it off the [`DelayOutput::state`]).
    pub fn encoded_packet_arrived(
        &mut self,
        packet: &mut EncoderPacket,
        packet_time: Option<&EncoderPacketTime>,
        active: bool,
    ) {
        let ctx = InterleaveCtx { active };
        let mut sink = InterleaveSink::new(&self.core, &self.name);
        self.interleaver
            .interleave_packets(packet, packet_time, &ctx, &mut sink);
    }

    /// The interleaver's state snapshot for the `state`/`queue` lines.
    pub fn interleaver(&self) -> &Interleaver {
        &self.interleaver
    }

    /// Attach the encoder configs the interleaver reads (the C's
    /// `obs_output_set_video_encoder2`/`obs_output_set_audio_encoder` —
    /// the slot attach). Called by the harness's `set_venc`/`set_aenc`.
    pub fn set_interleave_encoders(&mut self, video: &[AttachedEnc], audio: &[AttachedEnc]) {
        for slot in 0..obs_encoder_output::interleave::MAX_OUTPUT_VIDEO_ENCODERS {
            let cfg = video
                .iter()
                .find(|e| e.idx == slot)
                .map(|e| self.interleave_encoder_cfg(e, true));
            self.interleaver.set_video_encoder(slot, cfg);
        }
        for slot in 0..obs_encoder_output::interleave::MAX_OUTPUT_AUDIO_ENCODERS {
            let cfg = audio
                .iter()
                .find(|e| e.idx == slot)
                .map(|e| self.interleave_encoder_cfg(e, false));
            self.interleaver.set_audio_encoder(slot, cfg);
        }
    }

    /// The [`InterleaveEncoder`] config of one attached encoder (the C
    /// reads the fields off the `obs_encoder_t`).
    fn interleave_encoder_cfg(&self, e: &AttachedEnc, video: bool) -> InterleaveEncoder {
        let (tb_num, tb_den) = self
            .core
            .borrow()
            .encs
            .get(&e.name)
            .map_or((0, 0), |enc| (enc.tb_num, enc.tb_den));
        let media = self.core.borrow().media;
        InterleaveEncoder {
            timebase_num: tb_num,
            timebase_den: tb_den,
            framesize: if video { 0 } else { e.frame_size },
            sample_rate: if video { 0 } else { media.sample_rate },
            // The C's default `frame_rate_divisor = 1` (obs-encoder.c:148;
            // no il_*/dl_* script sets one).
            divisor: 1,
        }
    }

    /// This output's attached encoders of one type (slot order).
    fn attached(&self, video: bool) -> Vec<AttachedEnc> {
        self.core
            .borrow()
            .attached
            .get(&self.name)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e.video == video)
            .collect()
    }

    fn push(&self, line: String) {
        self.core.borrow_mut().trace.push(line);
    }

    /// `obs_encoder_initialize` per encoder of one type (the plugin
    /// `create` line — `gen/encoutput_runner.c` `fenc_create`; the fake
    /// encoders never fail).
    fn initialize(&mut self, video: bool) -> bool {
        let needs: Vec<String> = self
            .attached(video)
            .into_iter()
            .filter(|e| !self.initialized.get(&e.name).copied().unwrap_or(false))
            .map(|e| e.name)
            .collect();
        for name in needs {
            self.push(format!("plugin enc {name} create"));
            self.initialized.insert(name, true);
        }
        true
    }

    /// Whether an encoder is initialized (the C's `encoder->initialized`
    /// — the `encstate` line's `init` field).
    pub fn is_initialized(&self, enc: &str) -> bool {
        self.initialized.get(enc).copied().unwrap_or(false)
    }

    /// Mark one type's attached encoders active/inactive (the C's
    /// `obs_encoder_start` / `obs_encoder_shutdown` — the `encoder->active`
    /// field the `encstate` line prints).
    fn set_encoders_active(&mut self, video: bool, active: bool) {
        let names: Vec<String> = self.attached(video).into_iter().map(|e| e.name).collect();
        let mut core = self.core.borrow_mut();
        for name in names {
            if let Some(enc) = core.encs.get_mut(&name) {
                enc.active = active;
            }
        }
    }
}

/// The interleaver's host (the C's `struct obs_output` surface
/// `interleave_packets`/`send_interleaved` drive): the delivery sink (the
/// runner's `fout_packet`/`print_pkt` — the `plugin out … pkt` line) +
/// the blog sink. Held by the path that routes a packet to the
/// interleaver (it borrows the shared core + the output name — never the
/// interleaver itself, so no re-entrant borrow).
struct InterleaveSink {
    core: Rc<RefCell<DelayCore>>,
    name: String,
}

impl InterleaveSink {
    fn new(core: &Rc<RefCell<DelayCore>>, name: &str) -> Self {
        Self {
            core: Rc::clone(core),
            name: name.to_string(),
        }
    }
}

impl InterleaveHost for InterleaveSink {
    fn output_name(&self) -> &str {
        &self.name
    }

    fn send_packet(&mut self, packet: &mut EncoderPacket) {
        // C: output->info.encoded_packet(output->context.data, &out) →
        // the runner's fout_packet → print_pkt (the `plugin out … pkt`
        // line). The payload is alive for the call (the interleaved
        // queue entry's owner drops only after this returns).
        let t = if packet.encoder_type == EncoderType::Video {
            'V'
        } else {
            'A'
        };
        let b0 = if packet.size > 0 && !packet.data.is_null() {
            // SAFETY: the packet contract (S-041 §3.3): `data` points at
            // `size` readable bytes for the duration of the call (the
            // C's print_pkt reads `p->data[0]` the same way).
            unsafe { *packet.data }
        } else {
            0
        };
        self.core.borrow_mut().trace.push(format!(
            "plugin out {} pkt {t}{} pts={} dts={} usec={} kf={} size={} tb={}/{} b0={b0:02x}",
            self.name,
            packet.track_idx,
            packet.pts,
            packet.dts,
            packet.dts_usec,
            i64::from(packet.keyframe),
            packet.size,
            packet.timebase_num,
            packet.timebase_den,
        ));
    }

    fn log(&mut self, level: LogLevel, msg: String) {
        // C: blog → the harness's log handler (gen/harness.h): "log
        // <level> <message>".
        self.core
            .borrow_mut()
            .trace
            .push(format!("log {} {msg}", level.name()));
    }
}

impl DelayHost for FakeOutputHost {
    fn now_ns(&self) -> u64 {
        self.core.borrow().clock
    }

    fn output_name(&self) -> &str {
        &self.name
    }

    fn output_flags(&self) -> u32 {
        self.flags
    }

    fn flag_encoded(&self) -> bool {
        self.flags & OBS_OUTPUT_ENCODED != 0
    }

    fn flag_video(&self) -> bool {
        self.flags & OBS_OUTPUT_VIDEO != 0
    }

    fn flag_audio(&self) -> bool {
        self.flags & OBS_OUTPUT_AUDIO != 0
    }

    fn can_begin_media(&self) -> bool {
        // C: can_begin_data_capture (obs-output.c:1353) — video_valid /
        // audio_valid: for encoded outputs, at least one attached
        // encoder of the flagged type (obs-output.c:1325–1350). No
        // service flag in the dl scope.
        if self.flag_video() && self.attached(true).is_empty() {
            return false;
        }
        if self.flag_audio() && self.attached(false).is_empty() {
            return false;
        }
        true
    }

    fn video_counters(&self) -> (u32, u32) {
        // The fake core never feeds raw frames in the dl_* scripts
        // (obs->video.total_frames/lagged_frames = 0).
        (0, 0)
    }

    fn get_dropped_frames(&self) -> i32 {
        // The fake plugin has no get_dropped_frames → 0
        // (obs-output.c:1189).
        0
    }

    fn plugin_start(&mut self) -> PluginStart {
        // C: output->info.start (the runner's fout_start).
        self.push(format!("plugin out {} start", self.name));
        PluginStart::Run {
            autobegin: self.autobegin,
        }
    }

    fn plugin_begin_result(&mut self, ok: bool) {
        self.push(format!(
            "plugin out {} begin_data_capture -> {}",
            self.name,
            i64::from(ok)
        ));
    }

    fn plugin_cannot_begin(&mut self) {
        self.push(format!("plugin out {} cannot begin", self.name));
    }

    fn plugin_stop(&mut self, ts: u64) -> PluginStop {
        // C: output->info.stop (the runner's fout_stop — autoend default
        // 1: Q-8's second stop signal on a force-stopped delayed output).
        self.push(format!("plugin out {} stop ts={ts}", self.name));
        PluginStop::Ran {
            autoend: self.autoend,
        }
    }

    fn reconnect_cb(&self, _code: i32) -> Option<bool> {
        // No reconnect callback in the dl_* scripts (absent counts as
        // allowed — R60).
        None
    }

    fn last_error(&self) -> Option<&str> {
        // The dl_* scripts never set one (the runner prints `-`).
        None
    }

    fn initialize_video_encoders(&mut self) -> bool {
        self.initialize(true)
    }

    fn initialize_audio_encoders(&mut self) -> bool {
        self.initialize(false)
    }

    fn start_audio_encoders(&mut self, _via_delay: bool) {
        // C: obs_encoder_start per audio encoder — no observable line;
        // the packet routing gate is the output's delay_active (the
        // harness's cmd_emit). The C's obs_encoder_start sets
        // `encoder->active` (the encstate line's `active` field).
        self.set_encoders_active(false, true);
    }

    fn start_video_encoders(&mut self, _via_delay: bool) {
        // C: obs_encoder_start per video encoder — as above.
        self.set_encoders_active(true, true);
    }

    fn stop_encoders(&mut self) {
        // C: end_data_capture_thread → stop_video_encoders then
        // stop_audio_encoders (obs-output.c:2849–2850 — video first) →
        // obs_encoder_stop → last → obs_encoder_shutdown → the plugin
        // destroy line + the state resets (the harness drains
        // `destroyed` at the settle point — the pp reset + callback
        // re-registration).
        let attached = self
            .core
            .borrow()
            .attached
            .get(&self.name)
            .cloned()
            .unwrap_or_default();
        let mut core = self.core.borrow_mut();
        for e in attached
            .iter()
            .filter(|e| e.video)
            .chain(attached.iter().filter(|e| !e.video))
        {
            core.trace.push(format!("plugin enc {} destroy", e.name));
            core.destroyed.push(e.name.clone());
            if let Some(init) = self.initialized.get_mut(&e.name) {
                *init = false;
            }
            // C: obs_encoder_shutdown clears `encoder->active`.
            if let Some(enc) = core.encs.get_mut(&e.name) {
                enc.active = false;
            }
        }
    }

    fn pause(&mut self, _pause: bool) -> bool {
        // C: obs_output_pause — no CAN_PAUSE flag in the dl scope →
        // false, no effect.
        false
    }

    fn calculate_batch_size(&mut self) {
        // C: calculate_batch_size (obs-output.c:2711 — R50/Q-7): the
        // production formula lives in the interleaver (P2-24 —
        // crate::interleave::Interleaver::calculate_batch_size): the
        // intervals per attached encoder, L = largest, `batch +=
        // floor(2L/interval_i)` (never reset — Q-7) + the debug log.
        // The vectors pin 5 for 30 fps + 1024 @ 48 kHz, accumulated to
        // 10 across the dl_force_stop restart / 15 across three starts
        // (il_batch_accumulates).
        let media = self.core.borrow().media;
        let mut sink = InterleaveSink::new(&self.core, &self.name);
        self.interleaver
            .calculate_batch_size(&mut sink, media.fps_num, media.fps_den);
    }

    fn reset_packet_data(&mut self) {
        // C: reset_packet_data (obs-output.c:2462 — R40): the
        // interleaver's packet-state reset (P2-24).
        self.interleaver.reset();
    }

    fn total_frames(&self) -> u32 {
        // C: output->total_frames — the interleaver's counter (P2-24).
        self.interleaver.total_frames()
    }

    fn reset_total_frames(&mut self) {
        // C: output->total_frames = 0 (obs-output.c:2770).
        self.interleaver.reset_total_frames();
    }

    fn signal(&mut self, sig: OutputSignal) {
        // C: the signal-handler fan-out (the runner's sig_cb formats).
        // The `active` mirror (the C's interleave_packets reads
        // active(output) off the object — the delay path supplies it from
        // here; the emit path uses the real DelayOutput::state).
        match sig {
            OutputSignal::Activate => self.active = true,
            OutputSignal::Deactivate => self.active = false,
            _ => {}
        }
        let line = match sig {
            OutputSignal::Stop { code } => {
                let err = self.last_error().unwrap_or("-");
                format!("signal {} stop code={code} last_error={err}", self.name)
            }
            OutputSignal::Reconnect { timeout_sec } => {
                format!("signal {} reconnect timeout_sec={timeout_sec}", self.name)
            }
            OutputSignal::Activate => format!("signal {} activate", self.name),
            OutputSignal::Starting => format!("signal {} starting", self.name),
            OutputSignal::Stopping => format!("signal {} stopping", self.name),
            OutputSignal::Start => format!("signal {} start", self.name),
            OutputSignal::Deactivate => format!("signal {} deactivate", self.name),
            OutputSignal::ReconnectSuccess => format!("signal {} reconnect_success", self.name),
        };
        self.push(line);
    }

    fn log(&mut self, level: LogLevel, msg: String) {
        // C: blog → the harness's log handler (gen/harness.h):
        // "log <level> <message>". The "Total frames output" line
        // (log_frame_info) carries the interleaver's total_frames
        // (send_interleaved — P2-24): the counter is real now (the host
        // reads it off the interleaver), so the line is reproducible.
        self.push(format!("log {} {msg}", level.name()));
    }

    fn delay_callback(
        &mut self,
        packet: &mut EncoderPacket,
        packet_time: Option<&EncoderPacketTime>,
    ) {
        // C: output->delay_callback — the stored real callback
        // (interleave_packets for AV outputs, P2-24).
        //
        // The release record (the harness's `delivered` — the behaviour
        // tests' delay-release assertions + the interleaver-touched
        // marker): the payload is copied HERE — `packet.data` points
        // into the queued packet's refcount block, which
        // `process_delay_data` drops right after this call returns.
        let payload = if packet.size == 0 {
            Vec::new()
        } else {
            // SAFETY: the packet contract (S-041 §3.3): `data` points at
            // `size` readable bytes for the duration of the callback (the
            // owner block is alive until the drop after this call).
            unsafe { std::slice::from_raw_parts(packet.data, packet.size).to_vec() }
        };
        self.core
            .borrow_mut()
            .delivered
            .entry(self.name.clone())
            .or_default()
            .push(DeliveredPacket {
                pts: packet.pts,
                dts: packet.dts,
                keyframe: packet.keyframe,
                payload,
            });
        // Route the released packet to the real interleaver (the C's
        // interleave_packets — the delay path's delivery; the C reads
        // active(output) off the object — the host's mirror; the delay
        // release only happens while capturing, which implies active).
        let active = self.active;
        self.encoded_packet_arrived(packet, packet_time, active);
    }
}

// ── the harness ─────────────────────────────────────────────────────────────

/// The encoutput delay replay harness (see the module docs).
pub struct DelayHarness {
    core: Rc<RefCell<DelayCore>>,
    /// The outputs in creation order (name → the delay output — the
    /// code under test).
    outs: Vec<(String, DelayOutput<FakeOutputHost>)>,
    /// The runner-static `emit` payload + serial
    /// (`gen/encoutput_runner.c` `emit`'s `static uint8_t data[256]` /
    /// `static uint8_t serial`).
    emit_buf: [u8; 256],
    emit_serial: u8,
}

impl DelayHarness {
    #[must_use]
    pub fn new() -> Self {
        Self {
            core: Rc::new(RefCell::new(DelayCore::default())),
            outs: Vec::new(),
            emit_buf: [0; 256],
            emit_serial: 0,
        }
    }

    /// The collected trace lines.
    #[must_use]
    pub fn output(&self) -> String {
        let mut s = String::new();
        for line in self.core.borrow().trace.iter() {
            s.push_str(line);
            s.push('\n');
        }
        s
    }

    /// The committed vector's lines (`vectors/encoutput/<name>.expected`).
    #[must_use]
    pub fn expected(name: &str) -> Vec<String> {
        expected_lines("encoutput", name)
    }

    /// The script's tokenised non-empty lines (`scripts/encoutput/<name>.script`).
    #[must_use]
    pub fn script(name: &str) -> Vec<(usize, Vec<String>)> {
        script_lines("encoutput", name)
    }

    /// The delivered packets of one output (the `delay_callback` record —
    /// the behaviour tests; the payload is the callback-time copy — see
    /// [`DeliveredPacket`]).
    #[must_use]
    pub fn deliveries(&self, out: &str) -> Vec<DeliveredPacket> {
        self.core
            .borrow()
            .delivered
            .get(out)
            .cloned()
            .unwrap_or_default()
    }

    /// Direct access to one output (the behaviour tests drive the
    /// production code without a script).
    #[must_use]
    pub fn output_mut(&mut self, name: &str) -> Option<&mut DelayOutput<FakeOutputHost>> {
        self.outs
            .iter_mut()
            .find(|(n, _)| n == name)
            .map(|(_, o)| o)
    }

    /// The dl scripts' standard setup for one output: 30 fps video +
    /// 48 kHz audio media, one video + one audio encoder (frame_size
    /// 1024), an encoded AV output (autobegin) with both attached +
    /// `set_delay(sec, flags)`. The behaviour tests' starting point.
    pub fn setup_delayed(&mut self, name: &str, sec: u32, flags: u32) {
        let s = |t: &str| t.to_string();
        self.cmd_video(&[s("video"), s("30"), s("1"), s("1280"), s("720")]);
        self.cmd_audio(&[s("audio"), s("48000")]);
        self.cmd_venc(&[s("venc"), s("v")], true);
        self.cmd_venc(&[s("aenc"), s("a"), s("frame_size=1024")], false);
        self.cmd_out(&[s("out"), s(name), s("av,encoded"), s("autobegin=1")]);
        self.cmd_set_enc(&[s("set_venc"), s(name), s("v"), s("0")], true);
        self.cmd_set_enc(&[s("set_aenc"), s(name), s("a"), s("0")], false);
        self.cmd_set_delay(&[s("set_delay"), s(name), sec.to_string(), flags.to_string()]);
    }

    /// `emit ENC PTS DTS KF` for the behaviour tests (the dl scripts'
    /// encoders are named `v`/`a`).
    pub fn emit(&mut self, enc: &str, pts: i64, dts: i64, kf: bool) {
        let s = |t: &str| t.to_string();
        self.cmd_emit(&[
            s("emit"),
            s(enc),
            pts.to_string(),
            dts.to_string(),
            i64::from(kf).to_string(),
            s("4"),
        ]);
        self.settle();
    }

    /// The trace lines so far (the behaviour tests' signal/log pins).
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.core.borrow().trace.clone()
    }

    // ── key=value parsing (the runner's kv/kvl) ──────────────────────────

    fn kv(a: &[String], from: usize, key: &str) -> Option<String> {
        let prefix = format!("{key}=");
        a[from..]
            .iter()
            .find(|t| t.starts_with(&prefix))
            .map(|t| t[prefix.len()..].to_string())
    }

    fn kvl(a: &[String], from: usize, key: &str, def: i64) -> i64 {
        Self::kv(a, from, key)
            .map(|v| {
                v.parse::<i64>()
                    .unwrap_or_else(|e| panic!("parsing {key}={v}: {e}"))
            })
            .unwrap_or(def)
    }

    fn parse_flags(s: &str) -> u32 {
        let mut f = 0;
        for t in s.split(',') {
            match t {
                "video" => f |= OBS_OUTPUT_VIDEO,
                "audio" => f |= OBS_OUTPUT_AUDIO,
                "av" => f |= OBS_OUTPUT_AV,
                "encoded" => f |= OBS_OUTPUT_ENCODED,
                "multi_a" => f |= OBS_OUTPUT_MULTI_TRACK_AUDIO,
                "multi_v" => f |= OBS_OUTPUT_MULTI_TRACK_VIDEO,
                other => panic!("unknown flag {other}"),
            }
        }
        f
    }

    fn find_out(&self, name: &str) -> usize {
        self.outs
            .iter()
            .position(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("unknown output {name}"))
    }

    /// The output an encoder is attached to (the dl scripts: one output
    /// per encoder).
    fn out_of_enc(&self, enc: &str) -> String {
        let core = self.core.borrow();
        for (out, list) in &core.attached {
            if list.iter().any(|e| e.name == enc) {
                return out.clone();
            }
        }
        panic!("encoder {enc} is not attached to any output")
    }

    /// The settle point (the C runner's `settle()` — `gen/
    /// encoutput_runner.c:322`): the held-back end-of-capture thread
    /// runs here (`gen/encoutput_out.c`'s `tramp_main`/`eo_release`);
    /// the destroyed encoders' packet-path state resets (the C's
    /// `obs_encoder_shutdown` — `first_received`/`offset_usec`/
    /// `start_ts` cleared, `initialized` cleared) + the callback
    /// re-registration for the next start.
    pub fn settle(&mut self) {
        // Run the pending end threads (the production code's pending
        // work — the hosts record the destroyed encoders).
        for (_, out) in self.outs.iter_mut() {
            out.settle();
        }
        // Drain the destroyed encoders: a fresh PacketPathState (the
        // shutdown resets the packet state; the first-packet gate with
        // it) + the outbox callback back (the port registers it at
        // creation; the C re-registers at the next start).
        let destroyed = std::mem::take(&mut self.core.borrow_mut().destroyed);
        for name in destroyed {
            let (video, outbox) = {
                let core = self.core.borrow();
                let entry = core.encs.get(&name).expect("encoder exists");
                (entry.video, Rc::clone(&entry.outbox))
            };
            let mut core = self.core.borrow_mut();
            let entry = core.encs.get_mut(&name).expect("encoder exists");
            let encoder_type = if video {
                EncoderType::Video
            } else {
                EncoderType::Audio
            };
            let mut pp = PacketPathState::new(encoder_type, None);
            let sink: CallbackSink = Box::new(move |pkt: &mut EncoderPacket| {
                outbox.borrow_mut().push(*pkt);
            });
            pp.add_callback(sink);
            entry.pp = pp;
        }
    }

    // ── commands (the runner's main loop — the dl_* subset) ──────────────

    /// `echo TEXT...` — the runner prints the joined args (no prefix).
    pub fn cmd_echo(&mut self, a: &[String]) {
        self.core.borrow_mut().trace.push(a[1..].join(" "));
    }

    /// `video FPSNUM FPSDEN W H` — the fake media config (no line).
    pub fn cmd_video(&mut self, a: &[String]) {
        let media = &mut self.core.borrow_mut().media;
        media.fps_num = a[1].parse().expect("fps_num");
        media.fps_den = a[2].parse().expect("fps_den");
    }

    /// `audio RATE` — the fake media config (no line).
    pub fn cmd_audio(&mut self, a: &[String]) {
        self.core.borrow_mut().media.sample_rate = a[1].parse().expect("rate");
    }

    /// `clock NS` — the fake `os_gettime_ns` (no line).
    pub fn cmd_clock(&mut self, a: &[String]) {
        self.core.borrow_mut().clock = a[1].parse().expect("clock");
    }

    /// `venc|aenc NAME [kf=] [dts_delay=] [hold=] [fail_at=] [size=]
    /// [sei=] [frame_size=] [mixer=] [caps=] [create_fail=] [nomedia=]
    /// [divisor=]` — the runner's venc/aenc branch: register + create
    /// the encoder (the blog line + the timebase line; the plugin
    /// `create` happens at `obs_encoder_initialize` — the start path).
    /// The dl scripts use plain encoders (the emit command supplies the
    /// packet fields directly; no kf/dts_delay/hold/fail/sei/nomedia/
    /// divisor options).
    pub fn cmd_venc(&mut self, a: &[String], video: bool) {
        let name = a[1].clone();
        let frame_size =
            usize::try_from(Self::kvl(a, 2, "frame_size", 1024)).expect("frame_size >= 0");
        let (tb_num, tb_den) = {
            let media = self.core.borrow().media;
            if video {
                (media.fps_den as i32, media.fps_num as i32)
            } else {
                (1, media.sample_rate as i32)
            }
        };
        // C: obs_video_encoder_create / obs_audio_encoder_create — the
        // creation blog (obs-encoder.c) + the media bind (timebase).
        self.core
            .borrow_mut()
            .trace
            .push(format!("log debug encoder '{name}' ({name}) created"));
        let outbox = Rc::new(RefCell::new(Vec::new()));
        let encoder_type = if video {
            EncoderType::Video
        } else {
            EncoderType::Audio
        };
        let mut pp = PacketPathState::new(encoder_type, None);
        let sink: CallbackSink = {
            let ob = Rc::clone(&outbox);
            Box::new(move |pkt: &mut EncoderPacket| {
                ob.borrow_mut().push(*pkt);
            })
        };
        pp.add_callback(sink);
        let mut core = self.core.borrow_mut();
        core.encs.insert(
            name.clone(),
            EncEntry {
                video,
                tb_num,
                tb_den,
                frame_size,
                pp,
                active: false,
                outbox,
            },
        );
        core.trace
            .push(format!("encoder {name} created tb={tb_num}/{tb_den}"));
    }

    /// `out NAME FLAGS [start_ok=] [autobegin=] [autoend=] [fail_code=]`
    /// — create the output (the blog line + the runner's created line;
    /// the reconnect defaults 20/2 — obs-output.c:242–243).
    pub fn cmd_out(&mut self, a: &[String]) {
        let name = a[1].clone();
        let flags = Self::parse_flags(&a[2]);
        let autobegin = Self::kvl(a, 3, "autobegin", 0) != 0;
        self.core
            .borrow_mut()
            .trace
            .push(format!("log debug output '{name}' ({name}) created"));
        self.core.borrow_mut().trace.push(format!(
            "output {name} created flags={flags} reconnect=20/2"
        ));
        let host = FakeOutputHost::new(Rc::clone(&self.core), &name, flags, autobegin);
        self.outs.push((name.clone(), DelayOutput::new(host)));
        self.core.borrow_mut().attached.insert(name, Vec::new());
    }

    /// `set_venc|set_aenc OUT ENC|- [IDX]` — attach (the runner's branch
    /// — the slot-mask line; `obs_encoder_add_output` at set time).
    pub fn cmd_set_enc(&mut self, a: &[String], video: bool) {
        let out_name = a[1].clone();
        let enc_name = a[2].clone();
        let idx: usize = if a.len() > 3 {
            a[3].parse().expect("idx")
        } else {
            0
        };
        if enc_name != "-" {
            let frame_size = self
                .core
                .borrow()
                .encs
                .get(&enc_name)
                .map_or(0, |e| if video { 0 } else { e.frame_size });
            self.core
                .borrow_mut()
                .attached
                .entry(out_name.clone())
                .or_default()
                .push(AttachedEnc {
                    name: enc_name.clone(),
                    video,
                    idx,
                    frame_size,
                });
        }
        // The slot masks (video_slots/audio_slots — %02x of the mask).
        let (mut vm, mut am) = (0usize, 0usize);
        for e in self
            .core
            .borrow()
            .attached
            .get(&out_name)
            .cloned()
            .unwrap_or_default()
        {
            if e.video {
                vm |= 1 << e.idx;
            } else {
                am |= 1 << e.idx;
            }
        }
        self.core.borrow_mut().trace.push(format!(
            "{} {out_name} idx={idx} -> video_slots={vm:02x} audio_slots={am:02x}",
            if video { "set_venc" } else { "set_aenc" }
        ));
        // The interleaver's encoder table (the C's
        // obs_output_set_video_encoder2/obs_output_set_audio_encoder
        // store the encoder pointer in the slot — P2-24 reads the config
        // off it).
        let attached = self
            .core
            .borrow()
            .attached
            .get(&out_name)
            .cloned()
            .unwrap_or_default();
        let video_list: Vec<AttachedEnc> = attached.iter().filter(|e| e.video).cloned().collect();
        let audio_list: Vec<AttachedEnc> = attached.iter().filter(|e| !e.video).cloned().collect();
        let oi = self.find_out(&out_name);
        self.outs[oi]
            .1
            .host_mut()
            .set_interleave_encoders(&video_list, &audio_list);
    }

    /// `set_delay OUT SEC [FLAGS]` — the runner's branch (the delay
    /// line: get_delay + the raw `delay_flags` + get_active_delay —
    /// obs-output-delay.c:195–209).
    pub fn cmd_set_delay(&mut self, a: &[String]) {
        let name = a[1].clone();
        let sec: u32 = a[2].parse().expect("sec");
        let flags: u32 = if a.len() > 3 {
            a[3].parse().expect("flags")
        } else {
            0
        };
        let oi = self.find_out(&name);
        let (sec_out, flags_out, active_out) = {
            let out = &mut self.outs[oi].1;
            out.set_delay(sec, flags);
            (out.get_delay(), out.delay_flags(), out.get_active_delay())
        };
        self.core.borrow_mut().trace.push(format!(
            "delay {name} sec={sec_out} flags={flags_out} active={active_out}"
        ));
    }

    /// `reconnect_cfg OUT MAX SEC` — `obs_output_set_reconnect_settings`
    /// (obs-output.c:1167 — no line).
    pub fn cmd_reconnect_cfg(&mut self, a: &[String]) {
        let oi = self.find_out(&a[1]);
        let max: u32 = a[2].parse().expect("retry_max");
        let sec: u32 = a[3].parse().expect("retry_sec");
        self.outs[oi].1.set_reconnect_settings(max, sec);
    }

    /// `poke_exp OUT EXP` — the runner's test hook (the reconnect
    /// exponent; no line).
    pub fn cmd_poke_exp(&mut self, a: &[String]) {
        let oi = self.find_out(&a[1]);
        let exp: f32 = a[2].parse().expect("exp");
        self.outs[oi].1.poke_reconnect_exp(exp);
    }

    /// `start OUT` — the output start (the runner's `-> %d` line).
    pub fn cmd_start(&mut self, a: &[String]) {
        let oi = self.find_out(&a[1]);
        let r = self.outs[oi].1.output_start();
        self.core
            .borrow_mut()
            .trace
            .push(format!("start {} -> {}", a[1], i64::from(r)));
    }

    /// `stop OUT` — the output stop (the runner's `done` line).
    pub fn cmd_stop(&mut self, a: &[String]) {
        let oi = self.find_out(&a[1]);
        self.outs[oi].1.output_stop();
        self.core
            .borrow_mut()
            .trace
            .push(format!("stop {} done", a[1]));
    }

    /// `force_stop OUT` — the runner's branch (the `done` line).
    pub fn cmd_force_stop(&mut self, a: &[String]) {
        let oi = self.find_out(&a[1]);
        self.outs[oi].1.force_stop();
        self.core
            .borrow_mut()
            .trace
            .push(format!("force_stop {} done", a[1]));
    }

    /// `signal_stop OUT CODE` — `obs_output_signal_stop` (the runner's
    /// `done` line).
    pub fn cmd_signal_stop(&mut self, a: &[String]) {
        let oi = self.find_out(&a[1]);
        let code: i32 = a[2].parse().expect("code");
        self.outs[oi].1.signal_stop(code);
        self.core
            .borrow_mut()
            .trace
            .push(format!("signal_stop {} {code} done", a[1]));
    }

    /// `fire` — let the pending reconnect attempt's timer expire and
    /// run it to completion (the C's gate — `gen/encoutput_out.c`'s
    /// `eo_gate`; the runner's `fire` line).
    pub fn cmd_fire(&mut self) {
        for (_, out) in self.outs.iter_mut() {
            if out.reconnect_pending() {
                out.reconnect_fire();
            }
        }
        self.core.borrow_mut().trace.push("fire done".to_string());
    }

    /// `emit ENC PTS DTS KF [SIZE [TBNUM TBDEN]]` — inject one packet
    /// through the real `send_off_encoder_packet` (the runner's
    /// `emit_packet`), then route the fan-out to the owning output's
    /// `process_delay` (the C's callback chain).
    // The zero-init-then-assign packet shape mirrors the C runner's
    // `emit_packet` (struct encoder_packet p = {0} + assignments).
    #[allow(clippy::field_reassign_with_default)]
    pub fn cmd_emit(&mut self, a: &[String]) {
        let enc_name = a[1].clone();
        let out_name = self.out_of_enc(&enc_name);

        // The packet (the runner's emit_packet defaults).
        let (video, tb_num, tb_den) = {
            let core = self.core.borrow();
            let e = core.encs.get(&enc_name).expect("encoder exists");
            (e.video, e.tb_num, e.tb_den)
        };
        // The C builds `struct encoder_packet p = {0}` and then assigns
        // the fields (gen/encoutput_runner.c `emit`) — the port mirrors
        // the zero-init-then-assign shape; every field of the ABI struct
        // is explicitly accounted for (the rest stays zero, as in C).
        let mut p = EncoderPacket::default();
        p.encoder_type = if video {
            EncoderType::Video
        } else {
            EncoderType::Audio
        };
        p.pts = a[2].parse().expect("pts");
        p.dts = a[3].parse().expect("dts");
        p.keyframe = a[4].parse::<i64>().expect("kf") != 0;
        p.size = if a.len() > 5 {
            a[5].parse().expect("size")
        } else {
            4
        };
        p.timebase_num = if a.len() > 7 {
            a[6].parse().expect("tbn")
        } else if video {
            tb_num
        } else {
            1
        };
        p.timebase_den = if a.len() > 7 {
            a[7].parse().expect("tbd")
        } else {
            tb_den
        };
        assert!(
            p.size <= self.emit_buf.len(),
            "emit size over the 256-byte payload"
        );
        // The runner-static payload (serial++ fill — the create_instance
        // copy in push_packet captures it at queue time).
        self.emit_serial = self.emit_serial.wrapping_add(1);
        self.emit_buf = [self.emit_serial; 256];
        // SAFETY: the packet contract (S-041 §3.3): `data` points at
        // `size` readable bytes for the duration of the send (the
        // buffer is the harness's persistent static, as in the C
        // runner's `emit`).
        p.data = self.emit_buf.as_mut_ptr();

        // The fan-out (the real packet path) → the outbox.
        let (ob, pp_ok) = {
            let mut core = self.core.borrow_mut();
            let entry = core.encs.get_mut(&enc_name).expect("encoder exists");
            let ob = Rc::clone(&entry.outbox);
            ob.borrow_mut().clear();
            let ok = entry.pp.send_off_encoder_packet(true, true, &mut p);
            (ob, ok)
        };
        assert!(pp_ok, "send_off_encoder_packet failed");

        // Route to the owning output (the C's callback chain: the
        // encoder's registered callback is the output's — process_delay
        // with a delay armed, interleave_packets otherwise; the C's
        // callback fires inside send_off, the port drains it right after
        // — observationally identical for these scripts).
        let packets: Vec<EncoderPacket> = ob.borrow_mut().drain(..).collect();
        // The runner's emit_packet queues one frame-timing record per
        // video packet (R09 content — out of S-041 scope, §1.2; the C's
        // send_off_encoder_packet finds + erases it from the encoder's
        // array and hands it to the callback — the port feeds it to the
        // interleaver directly, which pushes it to the output's per-track
        // queue; the keyframe gate's swallow loses it, as in C).
        let ept = if video {
            Some(EncoderPacketTime {
                pts: p.pts,
                cts: 1,
                ..EncoderPacketTime::default()
            })
        } else {
            None
        };
        // The C's get_encoder_index (obs-output.c:1409 — the encoder's
        // position in the output's arrays): the harness knows the
        // attachment; interleave_packets stamps it on the packet.
        let track_idx = self.track_of(&out_name, &enc_name);
        for mut pkt in packets {
            pkt.track_idx = track_idx;
            let oi = self.find_out(&out_name);
            let st = self.outs[oi].1.state();
            let flags = self.outs[oi].1.flags();
            let av = flags & (OBS_OUTPUT_VIDEO | OBS_OUTPUT_AUDIO)
                == OBS_OUTPUT_VIDEO | OBS_OUTPUT_AUDIO;
            if st.delay_active {
                // The encoders' callback is process_delay
                // (hook_data_capture armed it); the delay buffer routes
                // the released packet to the interleaver (delay_callback).
                self.outs[oi].1.process_delay(&mut pkt, ept.as_ref());
            } else if st.active {
                assert!(
                    av,
                    "{out_name}: a packet arrived at a non-AV encoded output — \
                     the default_encoded_callback path is P4-23's surface"
                );
                // The encoders' callback is interleave_packets (the C's
                // AV encoded callback — P2-24).
                self.outs[oi].1.host_mut().encoded_packet_arrived(
                    &mut pkt,
                    ept.as_ref(),
                    st.active,
                );
            }
            // Else: the C's encoder has no callback yet (pre-start) —
            // the packet goes nowhere.
        }
    }

    /// The encoder's track index on the output (the C's
    /// `get_encoder_index` — the slot of `enc` in `out`'s attach list).
    fn track_of(&self, out: &str, enc: &str) -> usize {
        self.core
            .borrow()
            .attached
            .get(out)
            .and_then(|list| list.iter().find(|e| e.name == enc))
            .map_or(0, |e| e.idx)
    }

    /// `enc_start_ts ENC NS` — the runner's test hook poking the encoder's
    /// start timestamp (the C's `get_enc(name)->start_ts = ...`; the
    /// `il_gating_keyframe`/`il_prune_*` scripts use it to shift an
    /// encoder's packets in time).
    pub fn cmd_enc_start_ts(&mut self, a: &[String]) {
        let enc_name = a[1].clone();
        let start_ts: u64 = a[2].parse().expect("start_ts");
        let mut core = self.core.borrow_mut();
        core.encs
            .get_mut(&enc_name)
            .expect("encoder exists")
            .pp
            .start_ts = start_ts;
    }

    /// `encstate ENC` — the runner's inspection line (the encoder's
    /// object-ish fields: `init`/`active` (the fake core's tracks),
    /// `first_received`/`start_ts`/`offset_usec`/`frames` (the real
    /// [`PacketPathState`]), `cur_pts` (the frame path's counter — never
    /// advanced by the emit-driven scripts), `callbacks` (the registered
    /// packet-path callbacks), `paired` (the AV pairing model — below),
    /// `outputs` (the attached-output count)).
    pub fn cmd_encstate(&mut self, a: &[String]) {
        let enc_name = a[1].clone();
        let out_name = self.out_of_enc(&enc_name);
        let oi = self.find_out(&out_name);
        let (init, active, first_received, start_ts, offset_usec, frames, callbacks) = {
            let core = self.core.borrow();
            let e = core.encs.get(&enc_name).expect("encoder exists");
            let init = self.outs[oi].1.host().is_initialized(&enc_name);
            (
                init,
                e.active,
                e.pp.first_received,
                e.pp.start_ts,
                e.pp.offset_usec,
                e.pp.encoded_frames,
                e.pp.callbacks.len(),
            )
        };
        // `cur_pts` — the frame path's counter (R06(d)/R07); the emit
        // path never advances it (the C's emit_packet bypasses
        // do_encode) → 0 in every replayed script.
        let cur_pts: i64 = 0;
        // `paired` — the C's pair_encoders (obs-output.c:2608 — the
        // FIRST video encoder pairs with every unpaired audio encoder at
        // begin_data_capture): the first video encoder's paired count =
        // the attached audio count; an audio encoder's = 1 (the first
        // video); a non-first video encoder's = 0. (The fake core never
        // re-pairs; the il_*/dl_* scripts attach one output per encoder.)
        let paired = self.paired_count(&enc_name);
        // `outputs` — the attached-output count (obs_encoder_add_output
        // at set time).
        let outputs = self
            .core
            .borrow()
            .attached
            .values()
            .filter(|list| list.iter().any(|e| e.name == enc_name))
            .count();
        self.core.borrow_mut().trace.push(format!(
            "encstate {enc_name} init={} active={} first_received={} start_ts={} offset_usec={} \
             cur_pts={} frames={} callbacks={} paired={} outputs={}",
            i64::from(init),
            i64::from(active),
            i64::from(first_received),
            start_ts,
            offset_usec,
            cur_pts,
            frames,
            callbacks,
            paired,
            outputs,
        ));
    }

    /// The `paired_encoders.num` model (the C's pair_encoders — see
    /// [`DelayHarness::cmd_encstate`]).
    fn paired_count(&self, enc: &str) -> usize {
        let (video, out) = {
            let core = self.core.borrow();
            let e = core.encs.get(enc);
            let video = e.is_some_and(|e| e.video);
            let out = self.out_of_enc(enc);
            (video, out)
        };
        let attached = self
            .core
            .borrow()
            .attached
            .get(&out)
            .cloned()
            .unwrap_or_default();
        let audio_count = attached.iter().filter(|e| !e.video).count();
        let video_count = attached.iter().filter(|e| e.video).count();
        if video {
            // The FIRST video encoder pairs with every audio encoder;
            // the others pair with nothing.
            let first_video = attached
                .iter()
                .find(|e| e.video)
                .map(|e| e.name.clone())
                .unwrap_or_default();
            if first_video == enc { audio_count } else { 0 }
        } else if video_count > 0 {
            // An audio encoder pairs with the first video encoder.
            1
        } else {
            0
        }
    }

    /// `state OUT` — the runner's inspection line (the delay + output
    /// fields + the interleaver's fields — all real: the interleaver is
    /// the production [`Interleaver`] behind the host seam, P2-24).
    pub fn cmd_state(&mut self, a: &[String]) {
        let name = a[1].clone();
        let oi = self.find_out(&name);
        let st = self.outs[oi].1.state();
        let (queued, recv_v0, recv_v1, recv_a, hi_a, hi_v0, voff, aoff, batch) = {
            let il = self.outs[oi].1.host().interleaver();
            (
                il.queued(),
                il.received_video(0),
                il.received_video(1),
                il.received_audio(),
                il.highest_audio_ts(),
                il.highest_video_ts(0),
                il.video_offset(0),
                il.audio_offset(0),
                il.interleaver_max_batch_size(),
            )
        };
        self.core.borrow_mut().trace.push(format!(
            "state {name} active={} data_active={} delay_active={} delay_capturing={} \
             reconnecting={} stopping={} stop_code={} total_frames={} delay_ns={} refs={} \
             queued={queued} recv_v={}{} recv_a={} hi_a={hi_a} hi_v0={hi_v0} voff={voff} aoff={aoff} batch={batch} \
             retries={} cur_ms={}",
            i64::from(st.active),
            i64::from(st.data_active),
            i64::from(st.delay_active),
            i64::from(st.delay_capturing),
            i64::from(st.reconnecting),
            i64::from(st.stopping),
            st.stop_code,
            st.total_frames,
            st.delay_ns,
            st.refs,
            i64::from(recv_v0),
            i64::from(recv_v1),
            i64::from(recv_a),
            st.retries,
            st.cur_msec,
        ));
    }

    /// `queue OUT` — the runner's inspection line (the interleaved list
    /// and `delayq`; the interleaved list is the real interleaver's, from
    /// [`Interleaver`], P2-24).
    pub fn cmd_queue(&mut self, a: &[String]) {
        let name = a[1].clone();
        let oi = self.find_out(&name);
        let delayq = self.outs[oi].1.queue_len();
        let entries = self.outs[oi].1.host().interleaver().queue_entries();
        let mut line = format!("queue {name} n={} delayq={delayq}:", entries.len());
        for (encoder_type, track, dts_usec) in entries {
            let c = if encoder_type == EncoderType::Video {
                'V'
            } else {
                'A'
            };
            line.push_str(&format!(" {c}{track}@{dts_usec}"));
        }
        self.core.borrow_mut().trace.push(line);
    }

    /// `info OUT` — the runner's inspection line (no interleaver
    /// fields — always reproducible).
    pub fn cmd_info(&mut self, a: &[String]) {
        let name = a[1].clone();
        let oi = self.find_out(&name);
        let (flags, st, delay, active_delay) = {
            let out = &self.outs[oi].1;
            (
                out.flags(),
                out.state(),
                out.get_delay(),
                out.get_active_delay(),
            )
        };
        self.core.borrow_mut().trace.push(format!(
            "info {name} flags={flags} active={} reconnecting={} delay={delay} active_delay={active_delay}",
            // C: the runner's info line prints obs_output_active(o) =
            // `active || reconnecting` (obs-output.c — the public
            // getter), not the raw `active` field.
            i64::from(st.active || st.reconnecting),
            i64::from(st.reconnecting),
        ));
    }
}

impl Default for DelayHarness {
    fn default() -> Self {
        Self::new()
    }
}
