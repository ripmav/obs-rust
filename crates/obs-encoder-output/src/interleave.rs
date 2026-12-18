//! P2-24 — the interleaver (S-041 §5.4 R40–R50), ported from the
//! interleave part of `libobs/obs-output.c` (OBS 33.0.1):
//! `interleave_packets` (obs-output.c:2222), `send_interleaved` (1681),
//! `set_higher_ts` (1762), `get_interleaved_start_idx` (1768),
//! `get_encoder_duration` (1822), `prune_premature_packets` (1824),
//! `discard_to_idx` (1885), `prune_interleaved_packets` (1902),
//! `find_first/last_packet_type_idx` (1931/1945),
//! `find_first/last_packet_type` (1958/1963),
//! `get_audio_and_video_packets` (1970),
//! `initialize_interleaved_packets` (1999), `insert_interleaved_packet`
//! (2072), `resort_interleaved_packets` (2092),
//! `discard_unused_audio_packets` (2113), `apply_ept_offsets` (2195),
//! `count_streamable_frames` (2205), `check_received` (1431),
//! `apply_interleaved_packet_offset` (1442), `has_higher_opposing_ts`
//! (1468), `calculate_batch_size` (2711) and `reset_packet_data` (2462).
//!
//! # What is ported
//!
//! - [`Interleaver::interleave_packets`] (R41–R44, R48): the keyframe gate
//!   (a non-keyframe video packet while the track's received flag is clear
//!   is dropped — discarding queued audio older than it first), the
//!   start-up detection (`was_started`), the packet copy, the insert order
//!   (R43 — ascending `dts_usec`; a **video** packet goes before ANY queued
//!   packet with equal `dts_usec` unless both are video and the new track
//!   index is greater, then it goes after; audio with equal `dts_usec`
//!   keeps arrival order), the start-up chain (prune → initialize →
//!   re-sort → timing offsets → send one) and the steady state (offset,
//!   `set_higher_ts`, the streamable count — at most **two** packets sent
//!   per arrival, the second only when `count - 1 >
//!   interleaver_max_batch_size`).
//! - [`Interleaver::send_interleaved`] (R49): pop the front; video:
//!   `total_frames++`, the frame-timing record with equal `pts` of that
//!   track is matched and removed (debug logs when missing/empty); the
//!   caption insertion + the registered packet callbacks are **not covered**
//!   (R49 — the caption tracks are P2-21's output surface, the runner
//!   registers no packet callbacks); then the delivery
//!   ([`InterleaveHost::send_packet`] — C:
//!   `output->info.encoded_packet`) + the release.
//! - [`Interleaver::find_first_packet_type_idx`] (R46) + the last-variant
//!   helpers, [`Interleaver::get_interleaved_start_idx`] (R46 — the closest
//!   `|dts_usec|` audio index, `min` with the first video index, the AAC/Opus
//!   priming adjustment), [`Interleaver::prune_premature_packets`] /
//!   [`Interleaver::prune_interleaved_packets`] (R45 — **Q-5: the decision
//!   uses the LAST examined audio track's gap, not the largest**; the
//!   start-up prune discards `[0, max_idx]` **inclusive of the offending
//!   audio packet** — Q-4b), [`Interleaver::discard_to_idx`] (R41/R46 — the
//!   video packets' frame-timing records pop from the front),
//!   [`Interleaver::discard_unused_audio_packets`] (R47's gate drop),
//!   [`Interleaver::initialize_interleaved_packets`] (R47 — fails clearing
//!   the missing stream's flags; the audio-past-video check; the offsets:
//!   **video offset = first queued video packet PTS** (not DTS — B-frame
//!   DTS become negative), **audio offset = first audio packet DTS only if
//!   that dts > 0**; `highest_audio_ts -= first audio dts_usec`; every
//!   queued packet shifted + `dts_usec` recomputed),
//!   [`Interleaver::apply_ept_offsets`] (R47 — the timing records shift by
//!   the video offset), [`Interleaver::resort_interleaved_packets`] (R44).
//! - [`Interleaver::calculate_batch_size`] (R50 — **Q-7: the size is
//!   `+=`-accumulated over the encoders and never reset**; the intervals
//!   per video encoder `1e9 * fps_den * divisor / fps_num` ns, per audio
//!   encoder `1e9 * frame_size / sample_rate` ns; `L` = largest; the batch
//!   size is the sum of `floor(2L / interval_i)` + the debug log line).
//! - [`Interleaver::reset`] (R40 — `reset_packet_data`: the received flags,
//!   the offsets, `highest_audio_ts = 0`, `highest_video_ts[*] =
//!   INT64_MIN`, the frame-timing queues emptied, **the interleaved queue
//!   freed** — queued packets remain visible after `stop` until the next
//!   begin or destroy). It does NOT touch `interleaver_max_batch_size`
//!   (Q-7) or `total_frames` (the C resets that separately at the top of
//!   `obs_output_begin_data_capture` —
//!   [`Interleaver::reset_total_frames`]).
//!
//! # The [`InterleaveHost`] seam
//!
//! In the C everything hangs off `struct obs_output` (the encoders, the
//! plugin, `blog`, `os_gettime_ns`, the global video info). This module
//! lands the interleaver against the [`InterleaveHost`] trait (the delivery
//! sink + the log sink + the output name) and an explicit
//! [`InterleaveCtx`] (the `active(output)` guard the C reads off the
//! object) — the surface P4-23 replaces with the real output object. The
//! conformance harness (`tests/common/delay.rs`) implements the host for
//! the `il_*` vector replays + the `dl_*` deliveries behind the
//! [`crate::delay::DelayHost::delay_callback`] seam.
//!
//! The attached-encoder table (`output->video_encoders[]` /
//! `audio_encoders[]` — the C's pointers) is mirrored as
//! [`InterleaveEncoder`] configs ([`Interleaver::set_video_encoder`] /
//! [`Interleaver::set_audio_encoder`]); the track index the C derives with
//! `get_encoder_index` (obs-output.c:1409 — the encoder pointer's position
//! in the output's arrays) is supplied by the caller on the packet
//! (`packet.track_idx` — the harness knows the attachment; P4-23 wires the
//! real pointers).
//!
//! # Refcount note (the C's implicit ownership transfer)
//!
//! A queued packet holds one reference to its data block
//! ([`PacketData`], S-041 §3.3). The C's `interleave_packets` takes the
//! block over when a delay is active (`out = *packet` — the shallow copy,
//! obs-output.c:2257–2260; the delay queue does not release on delivery)
//! and `create_instance`s it otherwise. The port **copies** (`PacketData::
//! new`) on both paths: the delay module drops the queued owner right after
//! the callback returns, so a shallow-copy transfer would need a new
//! raw-pointer ownership API (`unsafe`); the copy is observationally
//! identical (no vector observes the block's refcount or pointer identity —
//! the payload bytes are the same). The send/discard paths release exactly
//! the one reference the queue holds (drop = C
//! `obs_encoder_packet_release`).
//!
//! # Deliberately not ported here (with the owning surface)
//!
//! - `default_encoded_callback` (obs-output.c:2309 — the non-interleaved
//!   AV-flag path: the direct `encoded_packet` + `total_frames++`): the
//!   output object's surface — P4-23 (the P2-22 harness's sink already
//!   prints its lines; S-041 §5.4 cites `enc_packet_path` for it);
//! - `check_encoder_group_keyframe_alignment` / `purge_encoder_group_keyframe_data`
//!   (the encoder-group keyframe tracking, obs-output.c:2129–2193): the
//!   `encoder_group` is the encoder object's (P4-22); the fake encoders
//!   have none (the C returns early — `!packet->encoder->encoder_group`);
//! - the caption insertion of `send_interleaved` (R49 — "not covered"; the
//!   caption tracks are P2-21's `obs-output-caption` surface) and the
//!   registered packet-callback loop (R49 — the runner registers none);
//! - `interleave_packets`' `interleaved_mutex` + the output object's
//!   threads/signals — P4-23 (the port is the single-threaded model, as
//!   [`crate::delay`]).

use crate::delay::{EncoderPacketTime, LogLevel, QueuedPacket};
use crate::packet::{EncoderPacket, EncoderType, PacketData};
use crate::timestamps::packet_dts_usec;

/// C: `MAX_OUTPUT_VIDEO_ENCODERS` (obs-output.h:37).
pub const MAX_OUTPUT_VIDEO_ENCODERS: usize = 10;
/// C: `MAX_OUTPUT_AUDIO_ENCODERS` (obs-output.h:36).
pub const MAX_OUTPUT_AUDIO_ENCODERS: usize = 6;

/// `DARRAY_INVALID` (darray.h) — the C's "no index" marker.
const DARRAY_INVALID: usize = usize::MAX;

/// The attached-encoder config the interleaver reads (C: the
/// `obs_encoder_t` fields it dereferences: the timebase
/// ([`get_encoder_duration`](Self::prune_premature_packets)), the
/// `frame_rate_divisor` / `sample_rate` / `frame_size` of
/// [`calculate_batch_size`](Self::calculate_batch_size)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InterleaveEncoder {
    /// C: `encoder->timebase_num` (the frame-timing duration).
    pub timebase_num: i32,
    /// C: `encoder->timebase_den`.
    pub timebase_den: i32,
    /// C: `encoder->framesize` (audio — `get_frame_size`; 0 for video).
    pub framesize: usize,
    /// C: `encoder->audio_info.samples_per_sec` (audio — `get_sample_rate`;
    /// 0 for video).
    pub sample_rate: u32,
    /// C: `encoder->frame_rate_divisor` (video —
    /// `obs_encoder_get_frame_rate_divisor`; 1 by default, obs-encoder.c:148).
    pub divisor: u32,
}

/// The interleaver's host — the `struct obs_output` surface
/// [`Interleaver`] drives (each method names the C function it stands in
/// for). P4-23 replaces it with the real output object.
pub trait InterleaveHost {
    /// C: `output->context.name` (the batch-size log line).
    fn output_name(&self) -> &str;

    /// C: `output->info.encoded_packet(output->context.data, &out)`
    /// (obs-output.c:1755 — `send_interleaved`'s delivery). The payload is
    /// alive for the call (the queue entry's owner is dropped only after
    /// the call returns).
    fn send_packet(&mut self, packet: &mut EncoderPacket);

    /// C: `blog(level, ...)` — the frame-timing debug logs of
    /// `send_interleaved` (the conformance harness prints
    /// `log <level> <msg>`).
    fn log(&mut self, level: LogLevel, msg: String);
}

/// The per-arrival context [`Interleaver::interleave_packets`] reads off
/// the output object in the C.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InterleaveCtx {
    /// C: `active(output)` (obs-output.c:35 — `os_atomic_load_bool(&
    /// output->active)`): the guard at the top of `interleave_packets`
    /// (R41 — "ignored if the output is not active").
    pub active: bool,
}

impl InterleaveCtx {
    /// An active output (the encoded-callback context: the C's encoder
    /// callbacks only fire while the output is active).
    #[must_use]
    pub const fn active() -> Self {
        Self { active: true }
    }
}

/// One interleaved-queue entry: the packet copy + the reference owner
/// (C: `interleaved_packets.array[i]` — a `struct encoder_packet` whose
/// `data` points at a `create_instance` block the darray owns).
pub type InterleavedPacket = QueuedPacket;

/// The interleaver — the S-041 §5.4 state of `struct obs_output`
/// (obs-internal.h:1226–1240, 1261–1262, 1288): the interleaved queue, the
/// received flags, the offsets, the highest timestamps, the batch size
/// (Q-7 — never reset), `total_frames` and the per-video-track
/// frame-timing queues.
#[derive(Debug)]
pub struct Interleaver {
    /// C: `output->interleaved_packets` (a `DARRAY(struct
    /// encoder_packet)`, sorted by `dts_usec` — R43).
    queue: Vec<InterleavedPacket>,
    /// C: `output->received_audio`.
    received_audio: bool,
    /// C: `output->received_video[MAX_OUTPUT_VIDEO_ENCODERS]`.
    received_video: [bool; MAX_OUTPUT_VIDEO_ENCODERS],
    /// C: `output->video_offsets[]` — the first queued video packet **PTS**
    /// of the track (R47 — PTS, not DTS, so B-frame DTS become negative).
    video_offsets: [i64; MAX_OUTPUT_VIDEO_ENCODERS],
    /// C: `output->audio_offsets[]` — the first audio packet **DTS**, only
    /// when that dts > 0 (R47).
    audio_offsets: [i64; MAX_OUTPUT_AUDIO_ENCODERS],
    /// C: `output->highest_audio_ts`.
    highest_audio_ts: i64,
    /// C: `output->highest_video_ts[]`.
    highest_video_ts: [i64; MAX_OUTPUT_VIDEO_ENCODERS],
    /// C: `output->interleaver_max_batch_size` (R50/Q-7 — `+=`-accumulated
    /// at every `begin_data_capture`, **never reset**).
    interleaver_max_batch_size: usize,
    /// C: `output->total_frames` — the interleaver's counter
    /// (`send_interleaved` increments it for video; the C resets it at the
    /// top of `obs_output_begin_data_capture` —
    /// [`Interleaver::reset_total_frames`]; `log_frame_info` + the `state`
    /// line read it). The u32 wraps like the C's `int` counter at 2^31
    /// (the delay module's choice — no vector comes close).
    total_frames: u32,
    /// C: `output->encoder_packet_times[MAX_OUTPUT_VIDEO_ENCODERS]` — the
    /// per-video-track frame-timing queues (R09 content — out of S-041
    /// scope, §1.2; the interleaver carries them faithfully: pushed on
    /// arrival, matched+removed on send, front-popped on video discard,
    /// shifted by the video offset at initialize, emptied by
    /// [`Interleaver::reset`]).
    encoder_packet_times: Vec<Vec<EncoderPacketTime>>,
    /// C: `output->video_encoders[]` (the attached video encoders — the
    /// config mirror; `None` = the slot is free).
    video_encoders: [Option<InterleaveEncoder>; MAX_OUTPUT_VIDEO_ENCODERS],
    /// C: `output->audio_encoders[]`.
    audio_encoders: [Option<InterleaveEncoder>; MAX_OUTPUT_AUDIO_ENCODERS],
}

impl Default for Interleaver {
    fn default() -> Self {
        Self::new()
    }
}

impl Interleaver {
    /// A fresh interleaver (C: `bzalloc`'d `struct obs_output` — the
    /// received flags false, the offsets 0, the highest timestamps 0 /
    /// INT64_MIN, the batch size 0; `reset_packet_data` runs at the first
    /// `hook_data_capture` — R40).
    #[must_use]
    pub fn new() -> Self {
        Self {
            queue: Vec::new(),
            received_audio: false,
            received_video: [false; MAX_OUTPUT_VIDEO_ENCODERS],
            video_offsets: [0; MAX_OUTPUT_VIDEO_ENCODERS],
            audio_offsets: [0; MAX_OUTPUT_AUDIO_ENCODERS],
            highest_audio_ts: 0,
            highest_video_ts: [i64::MIN; MAX_OUTPUT_VIDEO_ENCODERS],
            interleaver_max_batch_size: 0,
            total_frames: 0,
            encoder_packet_times: vec![Vec::new(); MAX_OUTPUT_VIDEO_ENCODERS],
            video_encoders: [None; MAX_OUTPUT_VIDEO_ENCODERS],
            audio_encoders: [None; MAX_OUTPUT_AUDIO_ENCODERS],
        }
    }

    /// C: `obs_output_set_video_encoder2` (obs-output.c — the slot attach;
    /// the C stores the encoder pointer). `None` detaches.
    pub fn set_video_encoder(&mut self, slot: usize, cfg: Option<InterleaveEncoder>) {
        assert!(
            slot < MAX_OUTPUT_VIDEO_ENCODERS,
            "video encoder slot {slot} >= {MAX_OUTPUT_VIDEO_ENCODERS}"
        );
        self.video_encoders[slot] = cfg;
    }

    /// C: `obs_output_set_audio_encoder` (the audio slot attach). `None`
    /// detaches.
    pub fn set_audio_encoder(&mut self, slot: usize, cfg: Option<InterleaveEncoder>) {
        assert!(
            slot < MAX_OUTPUT_AUDIO_ENCODERS,
            "audio encoder slot {slot} >= {MAX_OUTPUT_AUDIO_ENCODERS}"
        );
        self.audio_encoders[slot] = cfg;
    }

    // ── R40: the data hook's reset ────────────────────────────────────────

    /// C: `reset_packet_data` (obs-output.c:2462 — called by
    /// `hook_data_capture` + `begin_delayed_capture` under the
    /// `interleaved_mutex`; R40): the received flags false, the offsets 0,
    /// `highest_audio_ts = 0`, `highest_video_ts[*] = INT64_MIN`, the
    /// frame-timing queues emptied, **the interleaved queue freed**
    /// (`free_packets` — the queued packets' references drop; they remain
    /// "freed" — the queue stays empty until the next begin). It does NOT
    /// touch `interleaver_max_batch_size` (Q-7) or `total_frames`.
    pub fn reset(&mut self) {
        self.received_audio = false;
        self.highest_audio_ts = 0;
        for i in 0..MAX_OUTPUT_VIDEO_ENCODERS {
            self.encoder_packet_times[i].clear();
            self.received_video[i] = false;
            self.video_offsets[i] = 0;
            self.highest_video_ts[i] = i64::MIN;
        }
        self.audio_offsets = [0; MAX_OUTPUT_AUDIO_ENCODERS];
        // C: free_packets(output) — every queued packet is released (the
        // owners drop — free-at-zero, S-041 §3.3).
        self.queue.clear();
    }

    /// C: `output->total_frames = 0` (obs-output.c:2770 — the top of
    /// `obs_output_begin_data_capture`; NOT part of `reset_packet_data`).
    pub fn reset_total_frames(&mut self) {
        self.total_frames = 0;
    }

    /// C: `output->total_frames` (the `state` line + `log_frame_info`
    /// readers).
    #[must_use]
    pub fn total_frames(&self) -> u32 {
        self.total_frames
    }

    // ── R50: the batch size ───────────────────────────────────────────────

    /// C: `calculate_batch_size` (obs-output.c:2711 — R50/Q-7), called at
    /// every `begin_data_capture` of an encoded output:
    ///
    /// - the intervals: per video encoder
    ///   `util_mul_div64(1e9, fps_den * divisor, fps_num)` ns, per audio
    ///   encoder `util_mul_div64(1e9, frame_size, sample_rate)` ns;
    /// - `L` = the largest interval;
    /// - the batch size is **added** (`+=`, Q-7 — never reset) over all
    ///   encoders of `floor(2L / interval_i)` (integer);
    /// - the debug log line
    ///   `Maximum interleaver batch size for '<name>' calculated to be N
    ///   packets`.
    ///
    /// `fps_num`/`fps_den` are the C's `obs_get_video_info` global video
    /// info (the port passes it in — the interleaver is separate from the
    /// core until P4-23).
    ///
    /// An interval of 0 contributes nothing (the C's division would SIGFPE
    /// — the conformance core never has a zero `frame_size`/`sample_rate`/
    /// `fps_num`; the port guards, matching the delay harness's D-2 note).
    pub fn calculate_batch_size(
        &mut self,
        host: &mut dyn InterleaveHost,
        fps_num: u32,
        fps_den: u32,
    ) {
        let mut largest_interval: u64 = 0;
        let mut intervals: Vec<u64> = Vec::new();

        // C: Step 1 — the largest interval between packets of any encoder.
        for cfg in self.video_encoders.iter().filter_map(|e| e.as_ref()) {
            // C: uint32_t den = ovi.fps_den *
            // obs_encoder_get_frame_rate_divisor(encoder);
            let den = u64::from(fps_den) * u64::from(cfg.divisor);
            // C: util_mul_div64(1000000000ULL, den, ovi.fps_num).
            let encoder_interval = util_mul_div64(1_000_000_000, den, u64::from(fps_num));
            intervals.push(encoder_interval);
            largest_interval = largest_interval.max(encoder_interval);
        }
        for cfg in self.audio_encoders.iter().filter_map(|e| e.as_ref()) {
            // C: util_mul_div64(1000000000ULL, frame_size, sample_rate).
            let encoder_interval = util_mul_div64(
                1_000_000_000,
                u64::try_from(cfg.framesize).expect("framesize fits u64"),
                u64::from(cfg.sample_rate),
            );
            intervals.push(encoder_interval);
            largest_interval = largest_interval.max(encoder_interval);
        }

        // C: Step 2 — how many packets fit into double the largest
        // interval, at each encoder's packet rate (the doubling gives
        // wiggle room — 33.3 ms video vs 21.3 ms audio). Q-7: `+=`, no
        // reset — the size accumulates over the starts of the same output.
        for interval in &intervals {
            if *interval == 0 {
                // The C's `(largest * 2) / 0` SIGFPEs (unreachable in the
                // conformance scope — documented guard).
                continue;
            }
            let num = (largest_interval * 2) / interval;
            self.interleaver_max_batch_size += usize::try_from(num).expect("batch size fits usize");
        }

        host.log(
            LogLevel::Debug,
            format!(
                "Maximum interleaver batch size for '{}' calculated to be {} packets",
                host.output_name(),
                self.interleaver_max_batch_size
            ),
        );
    }

    // ── R41–R44, R48: the arrival path ────────────────────────────────────

    /// C: `interleave_packets` (obs-output.c:2222 — the encoder callback
    /// R40 registers with all audio then all video encoders; R41–R44,
    /// R48).
    ///
    /// `packet.track_idx` is the C's `get_encoder_index(output, packet)`
    /// result (obs-output.c:2233 — the caller supplies it: the harness
    /// knows the attachment; the C finds the encoder pointer's position in
    /// the output's arrays). `packet_time` is the frame-timing record
    /// (R09 content — out of S-041 scope, §1.2; carried faithfully).
    /// `ctx.active` is the C's `active(output)` guard.
    pub fn interleave_packets(
        &mut self,
        packet: &mut EncoderPacket,
        packet_time: Option<&EncoderPacketTime>,
        ctx: &InterleaveCtx,
        host: &mut dyn InterleaveHost,
    ) {
        // C: if (!active(output)) return;
        if !ctx.active {
            return;
        }

        // C: pthread_mutex_lock(&output->interleaved_mutex); — the port:
        // the single-threaded model (the delay module's thread model).

        // C: /* if first video frame is not a keyframe, discard until
        //    received */ (R41 — the interleaver-layer gate; the ENCODER
        //    layer's first-keyframe gate is crate::packet_path's).
        if packet.encoder_type == EncoderType::Video
            && !self.received_video[packet.track_idx]
            && !packet.keyframe
        {
            self.discard_unused_audio_packets(packet.dts_usec);
            // C: pthread_mutex_unlock(...);
            //    if (output->active_delay_ns)
            //        obs_encoder_packet_release(packet);
            //    return;
            // The delay-path release is the delay module's queued-owner
            // drop (the module's refcount note — the port copies the
            // payload instead of taking the block over); nothing to do.
            return;
        }

        // C: received_video = true; for (...) if (video_encoders[i])
        //    received_video = received_video && received_video[i];
        let mut received_video = true;
        for i in 0..MAX_OUTPUT_VIDEO_ENCODERS {
            if self.video_encoders[i].is_some() {
                received_video = received_video && self.received_video[i];
            }
        }

        // C: check_encoder_group_keyframe_alignment(output, packet); —
        // the encoder-group tracking (obs-output.c:2178): the fake
        // encoders have no `encoder_group` (the C returns early); P4-22.

        // C: was_started = output->received_audio && received_video;
        let was_started = self.received_audio && received_video;

        // C: if (output->active_delay_ns) out = *packet;
        //    else obs_encoder_packet_create_instance(&out, packet);
        // (the port copies on both paths — the module's refcount note).
        let mut out = copy_packet(packet);

        // C: if (packet_time) { output_packet_time =
        //    da_push_back_new(output->encoder_packet_times[packet->track_idx]);
        //    *output_packet_time = *packet_time; }
        let mut ept_pos: Option<usize> = None;
        if let Some(pt) = packet_time {
            self.encoder_packet_times[packet.track_idx].push(*pt);
            ept_pos = Some(self.encoder_packet_times[packet.track_idx].len() - 1);
        }

        // C: if (was_started) apply_interleaved_packet_offset(output,
        //    &out, output_packet_time); else check_received(output, packet);
        if was_started {
            // C: apply_interleaved_packet_offset (obs-output.c:1442) —
            // the track offset off dts/pts (+ the timing record's pts)
            // and `dts_usec` recomputed as `packet_dts_usec(out)`
            // **without the encoder start_ts** (Q-2 — R42).
            let offset = if out.pkt.encoder_type == EncoderType::Video {
                self.video_offsets[out.pkt.track_idx]
            } else {
                self.audio_offsets[out.pkt.track_idx]
            };
            out.pkt.dts -= offset;
            out.pkt.pts -= offset;
            if let Some(r) = ept_pos {
                self.encoder_packet_times[out.pkt.track_idx][r].pts -= offset;
            }
            out.pkt.dts_usec = packet_dts_usec(out.pkt.dts, out.pkt.timebase_den);
        } else {
            self.check_received(&out.pkt);
        }

        // C: insert_interleaved_packet(output, &out); (R43 — the insert
        // order; the returned index is the queued packet's position — the
        // C's `out` local IS the queued copy from here on).
        let q_idx = self.insert_interleaved_packet(out);

        // C: received_video = true; for (...) ... (recomputed after the
        // insert — this packet's flag may have just been set).
        let mut received_video = true;
        for i in 0..MAX_OUTPUT_VIDEO_ENCODERS {
            if self.video_encoders[i].is_some() {
                received_video = received_video && self.received_video[i];
            }
        }

        // C: /* when both video and audio have been received, we're ready
        //    to start sending out packets (one at a time) */
        if self.received_audio && received_video {
            if !was_started {
                // R44: the start-up chain — prune → initialize → re-sort →
                // timing offsets → send one packet. (The C's two nested
                // `if`s — collapsed: the short-circuit is the same.)
                if self.prune_interleaved_packets() && self.initialize_interleaved_packets() {
                    self.resort_interleaved_packets();
                    self.apply_ept_offsets();
                    self.send_interleaved(host);
                }
            } else {
                // R48: the steady state — `set_higher_ts` on the queued
                // packet (the C's `out` local), then the streamable count:
                // one packet per arrival, a second only when more than
                // `interleaver_max_batch_size` remain eligible.
                if let Some(qp) = self.queue.get(q_idx) {
                    let (encoder_type, track_idx, dts_usec) =
                        (qp.pkt.encoder_type, qp.pkt.track_idx, qp.pkt.dts_usec);
                    self.set_higher_ts(encoder_type, track_idx, dts_usec);
                }

                let mut streamable = self.count_streamable_frames();
                if streamable != 0 {
                    self.send_interleaved(host);

                    // C: /* If we have more eligible packets queued than we
                    //    normally should have, send one additional packet
                    //    until we're back below the limit. */
                    //    if (--streamable > output->interleaver_max_batch_size)
                    //        send_interleaved(output);
                    streamable -= 1;
                    if streamable > self.interleaver_max_batch_size {
                        self.send_interleaved(host);
                    }
                }
            }
        }

        // C: pthread_mutex_unlock(&output->interleaved_mutex);
    }

    /// C: `check_received` (obs-output.c:1431 — R42's "received" flag of
    /// the packet's kind/track).
    fn check_received(&mut self, out: &EncoderPacket) {
        if out.encoder_type == EncoderType::Video {
            // C: if (!output->received_video[out->track_idx]) ... = true;
            self.received_video[out.track_idx] = true;
        } else {
            self.received_audio = true;
        }
    }

    /// C: `insert_interleaved_packet` (obs-output.c:2072 — R43): the new
    /// packet goes before the first queued packet with a strictly greater
    /// `dts_usec`; additionally a **video** packet goes before ANY queued
    /// packet with equal `dts_usec` unless both are video and the new
    /// packet's track index is greater (then it goes after that one — the
    /// track-index sort that keeps the pruning logic from removing
    /// additional video tracks); audio with equal `dts_usec` keeps arrival
    /// order (after the existing). Returns the insert index.
    fn insert_interleaved_packet(&mut self, out: InterleavedPacket) -> usize {
        let mut idx = 0;
        while idx < self.queue.len() {
            let cur = &self.queue[idx].pkt;
            // C: // sort video packets with same DTS by track index,
            //    // to prevent the pruning logic from removing additional
            //    // video tracks
            //    if (out->dts_usec == cur->dts_usec &&
            //        out->type == OBS_ENCODER_VIDEO &&
            //        cur->type == OBS_ENCODER_VIDEO &&
            //        out->track_idx > cur->track_idx)
            //        continue;
            if out.pkt.dts_usec == cur.dts_usec
                && out.pkt.encoder_type == EncoderType::Video
                && cur.encoder_type == EncoderType::Video
                && out.pkt.track_idx > cur.track_idx
            {
                idx += 1;
                continue;
            }
            // C: if (out->dts_usec == cur->dts_usec &&
            //     out->type == OBS_ENCODER_VIDEO) {
            //         break;
            //    } else if (out->dts_usec < cur->dts_usec) {
            //         break;
            //    }
            if (out.pkt.dts_usec == cur.dts_usec && out.pkt.encoder_type == EncoderType::Video)
                || out.pkt.dts_usec < cur.dts_usec
            {
                break;
            }
            idx += 1;
        }

        self.queue.insert(idx, out);
        idx
    }

    /// C: `resort_interleaved_packets` (obs-output.c:2092 — R44): drain
    /// the queue, `set_higher_ts` + re-insert every packet (the C swaps the
    /// darray out and rebuilds it — the port: `mem::take` + re-insert; the
    /// insert rule makes the result the R43-sorted order).
    fn resort_interleaved_packets(&mut self) {
        let old = std::mem::take(&mut self.queue);
        for qp in old {
            let (encoder_type, track_idx, dts_usec) =
                (qp.pkt.encoder_type, qp.pkt.track_idx, qp.pkt.dts_usec);
            self.set_higher_ts(encoder_type, track_idx, dts_usec);
            self.insert_interleaved_packet(qp);
        }
    }

    /// C: `set_higher_ts` (obs-output.c:1762 — R48: raise
    /// `highest_audio_ts` / `highest_video_ts[track]` to `dts_usec` if
    /// larger). The C takes the packet; the port takes its three fields
    /// (the borrow of the queue entry ends at the call).
    fn set_higher_ts(&mut self, encoder_type: EncoderType, track_idx: usize, dts_usec: i64) {
        if encoder_type == EncoderType::Video {
            if self.highest_video_ts[track_idx] < dts_usec {
                self.highest_video_ts[track_idx] = dts_usec;
            }
        } else if self.highest_audio_ts < dts_usec {
            self.highest_audio_ts = dts_usec;
        }
    }

    /// C: `has_higher_opposing_ts` (obs-output.c:1468 — R48's streamable
    /// rule): for audio — every attached video track's highest ts `>` the
    /// packet's `dts_usec`; for video — every *other* video track's highest
    /// ts `>` **and** `highest_audio_ts >` the packet's `dts_usec`.
    fn has_higher_opposing_ts(&self, packet: &EncoderPacket) -> bool {
        let mut has_higher = true;
        for i in 0..MAX_OUTPUT_VIDEO_ENCODERS {
            if self.video_encoders[i].is_none()
                || (packet.encoder_type == EncoderType::Video && i == packet.track_idx)
            {
                continue;
            }
            has_higher = has_higher && self.highest_video_ts[i] > packet.dts_usec;
        }
        if packet.encoder_type == EncoderType::Audio {
            has_higher
        } else {
            has_higher && self.highest_audio_ts > packet.dts_usec
        }
    }

    /// C: `count_streamable_frames` (obs-output.c:2205 — R48): count the
    /// leading queue entries that are streamable; counting stops at the
    /// first non-streamable entry.
    fn count_streamable_frames(&self) -> usize {
        let mut eligible = 0;
        for idx in 0..self.queue.len() {
            let pkt = &self.queue[idx].pkt;
            // C: /* Only count an interleaved packet as streamable if there
            //    are packets of the opposing type and of a higher timestamp
            //    in the interleave buffer. This ensures that the timestamps
            //    are monotonic. */
            if !self.has_higher_opposing_ts(pkt) {
                break;
            }
            eligible += 1;
        }
        eligible
    }

    // ── R49: the send ─────────────────────────────────────────────────────

    /// C: `send_interleaved` (obs-output.c:1681 — R49): pop the front; for
    /// video `total_frames++`, the caption insertion (**not covered** —
    /// R49; the caption tracks are P2-21's surface), the frame-timing
    /// record with equal `pts` of that track is matched and removed (the
    /// debug logs when missing / when the array is empty); the registered
    /// packet-callback loop (**not covered** — R49; the conformance runner
    /// registers none — the C's `pir` stamping rides along with it); then
    /// [`InterleaveHost::send_packet`] (C:
    /// `output->info.encoded_packet`) + the release (the queued owner
    /// drops — free-at-zero).
    fn send_interleaved(&mut self, host: &mut dyn InterleaveHost) {
        // C: struct encoder_packet out =
        //    output->interleaved_packets.array[0];
        //    da_erase(output->interleaved_packets, 0);
        // (the C reads array[0] unconditionally — every caller guarantees
        // a non-empty queue; the port guards instead of crashing).
        let Some(mut qp) = (if self.queue.is_empty() {
            None
        } else {
            Some(self.queue.remove(0))
        }) else {
            return;
        };

        if qp.pkt.encoder_type == EncoderType::Video {
            // C: output->total_frames++;
            self.total_frames = self.total_frames.wrapping_add(1);

            // C: the caption-track block (obs-output.c:1697–1723) —
            // "caption insertion (not covered)" (R49): the caption tracks
            // are P2-21's `obs-output-caption` surface; the conformance
            // fake output carries no captions.

            // C: /* Iterate the array of encoder packet times to find a
            //    matching PTS entry, and drain the array. Packet timing
            //    currently applies to video only. */
            let num_ept = self.encoder_packet_times[qp.pkt.track_idx].len();
            if num_ept != 0 {
                let mut found_ept = false;
                for i in 0..num_ept {
                    if self.encoder_packet_times[qp.pkt.track_idx][i].pts == qp.pkt.pts {
                        // C: ept_local = *ept;
                        //    da_erase(output->encoder_packet_times[out.track_idx], i);
                        //    found_ept = true; break;
                        // (ept_local rides the packet-callback loop —
                        // not covered, R49; the match + erase is the
                        // observable part.)
                        self.encoder_packet_times[qp.pkt.track_idx].remove(i);
                        found_ept = true;
                        break;
                    }
                }
                if !found_ept {
                    // C: blog(LOG_DEBUG, "%s: Track %lu encoder packet timing for
                    //    PTS%" PRId64 " not found.", __FUNCTION__, out.track_idx, out.pts);
                    host.log(
                        LogLevel::Debug,
                        format!(
                            "send_interleaved: Track {} encoder packet timing for PTS{} not found.",
                            qp.pkt.track_idx, qp.pkt.pts
                        ),
                    );
                }
            } else {
                // C: // encoder_packet_times should not be empty; log if so.
                //    blog(LOG_DEBUG, "%s: Track %lu encoder packet timing array empty.",
                //         __FUNCTION__, out.track_idx);
                host.log(
                    LogLevel::Debug,
                    format!(
                        "send_interleaved: Track {} encoder packet timing array empty.",
                        qp.pkt.track_idx
                    ),
                );
            }
        }

        // C: /* Iterate the registered packet callback(s) and invoke each
        //    one. ... */ (obs-output.c:1729–1740) — "invoke registered
        //    packet callbacks (not covered)" (R49): the conformance runner
        //    registers no packet callbacks (the loop body never runs).

        // C: output->info.encoded_packet(output->context.data, &out);
        host.send_packet(&mut qp.pkt);

        // C: obs_encoder_packet_release(&out); — the queued owner drops
        // here (free-at-zero, S-041 §3.3).
        drop(qp);
    }

    // ── R45/R46: the start-up pruning + the start index ───────────────────

    /// C: `find_first_packet_type_idx` (obs-output.c:1931 — R46's queue
    /// index of the first packet of `type` on track `idx`; `-1` = none).
    #[must_use]
    pub fn find_first_packet_type_idx(&self, encoder_type: EncoderType, idx: usize) -> i64 {
        for (i, qp) in self.queue.iter().enumerate() {
            let p = &qp.pkt;
            if p.encoder_type == encoder_type && p.track_idx == idx {
                return i64::try_from(i).expect("queue length fits i64");
            }
        }
        -1
    }

    /// C: `find_last_packet_type_idx` (obs-output.c:1945 — the last
    /// packet of `type` on track `idx`; `-1` = none).
    #[must_use]
    pub fn find_last_packet_type_idx(&self, encoder_type: EncoderType, idx: usize) -> i64 {
        for i in (0..self.queue.len()).rev() {
            let p = &self.queue[i].pkt;
            if p.encoder_type == encoder_type && p.track_idx == idx {
                return i64::try_from(i).expect("queue length fits i64");
            }
        }
        -1
    }

    /// C: `find_first_packet_type` (obs-output.c:1958 — the queue index of
    /// [`find_first_packet_type_idx`](Self::find_first_packet_type_idx) or
    /// `None`).
    #[must_use]
    pub fn find_first_packet_type(&self, encoder_type: EncoderType, idx: usize) -> Option<usize> {
        let idx = self.find_first_packet_type_idx(encoder_type, idx);
        usize::try_from(idx).ok()
    }

    /// C: `find_last_packet_type` (obs-output.c:1963).
    #[must_use]
    pub fn find_last_packet_type(&self, encoder_type: EncoderType, idx: usize) -> Option<usize> {
        let idx = self.find_last_packet_type_idx(encoder_type, idx);
        usize::try_from(idx).ok()
    }

    /// C: `get_first_audio_encoder_index` (obs-output.c:675 — the first
    /// attached audio slot).
    #[must_use]
    fn first_audio_encoder_index(&self) -> Option<usize> {
        self.audio_encoders.iter().position(|e| e.is_some())
    }

    /// C: `get_first_video_encoder_index` (obs-output.c:690).
    #[must_use]
    fn first_video_encoder_index(&self) -> Option<usize> {
        self.video_encoders.iter().position(|e| e.is_some())
    }

    /// C: `get_interleaved_start_idx` (obs-output.c:1773 — R46): the queue
    /// index of the audio packet closest in `|dts_usec|` to the first
    /// track-0 video packet; `idx = min(video_index, that)`; then if the
    /// first audio packet at or after `idx` has `pts <= 0` (the AAC/Opus
    /// "priming" packets — silence that should not be discarded), `idx` is
    /// lowered to the earliest first-audio-packet index of any track.
    fn get_interleaved_start_idx(&self) -> usize {
        // C: int64_t closest_diff = 0x7FFFFFFFFFFFFFFFLL;
        let mut closest_diff: i64 = i64::MAX;
        // C: struct encoder_packet *first_video =
        //    find_first_packet_type(output, OBS_ENCODER_VIDEO, 0);
        let Some(first_video_idx) = self.find_first_packet_type(EncoderType::Video, 0) else {
            // The C dereferences `first_video->dts_usec` in the loop below
            // (a NULL there is a crash); every caller guarantees a track-0
            // video packet (prune checked it; initialize re-checks via
            // get_audio_and_video_packets) — the port returns 0 instead.
            return 0;
        };
        let first_video_dts_usec = self.queue[first_video_idx].pkt.dts_usec;
        // C: size_t video_idx = DARRAY_INVALID; size_t idx = 0;
        let mut video_idx = DARRAY_INVALID;
        let mut idx = 0;

        for (i, qp) in self.queue.iter().enumerate() {
            let p = &qp.pkt;
            if p.encoder_type != EncoderType::Audio {
                // C: if (packet == first_video) video_idx = i;
                if i == first_video_idx {
                    video_idx = i;
                }
                continue;
            }
            // C: diff = llabs(packet->dts_usec - first_video->dts_usec);
            let diff = (p.dts_usec - first_video_dts_usec).abs();
            if diff < closest_diff {
                closest_diff = diff;
                idx = i;
            }
        }

        // C: idx = video_idx < idx ? video_idx : idx;
        idx = video_idx.min(idx);

        // C: /* Early AAC/Opus audio packets will be for "priming" the
        //    encoder and contain silence, but they should not be
        //    discarded. Set the idx to the first audio packet if closest
        //    PTS was <= 0. */
        //    size_t first_audio_idx = idx;
        //    while (output->interleaved_packets.array[first_audio_idx].type
        //           != OBS_ENCODER_AUDIO)
        //        first_audio_idx++;
        // (the C's scan is unbounded — an OOB read when no audio packet
        // sits at or after `idx`; the callers guarantee audio exists — the
        // port bounds the scan and skips the adjustment when it finds
        // none.)
        let mut first_audio_idx = idx;
        while first_audio_idx < self.queue.len()
            && self.queue[first_audio_idx].pkt.encoder_type != EncoderType::Audio
        {
            first_audio_idx += 1;
        }
        if first_audio_idx < self.queue.len() && self.queue[first_audio_idx].pkt.pts <= 0 {
            for i in 0..MAX_OUTPUT_AUDIO_ENCODERS {
                let audio_idx = self.find_first_packet_type_idx(EncoderType::Audio, i);
                if audio_idx >= 0 && usize::try_from(audio_idx).expect(">= 0") < idx {
                    idx = usize::try_from(audio_idx).expect(">= 0");
                }
            }
        }

        idx
    }

    /// C: `get_encoder_duration` (obs-output.c:1822 — R45's audio frame
    /// duration in µs: `(timebase_num * 1e6 / timebase_den) * framesize`,
    /// integer).
    fn get_encoder_duration(cfg: &InterleaveEncoder) -> i64 {
        (i64::from(cfg.timebase_num) * 1_000_000 / i64::from(cfg.timebase_den))
            * i64::try_from(cfg.framesize).expect("framesize fits i64")
    }

    /// C: `prune_premature_packets` (obs-output.c:1824 — R45): the
    /// start-up prune. Returns `-1` (stay in start-up — no video packet /
    /// a track's first audio packet missing, clearing that stream's
    /// received flag), `0` (nothing pruned — the start index comes from
    /// R46) or `max_idx + 1` (discard `[0, max_idx]` — **inclusive of the
    /// offending audio packet**, Q-4b).
    ///
    /// **Q-5**: with more than one audio encoder the decision
    /// (`diff > duration_usec`) uses the **last examined** track's gap —
    /// the C's `diff` variable, not `max_diff` — not the largest.
    fn prune_premature_packets(&mut self) -> i64 {
        // C: video_idx = find_first_packet_type_idx(output,
        //    OBS_ENCODER_VIDEO, 0);
        //    if (video_idx == -1) return -1;
        let Some(video_idx) = self.find_first_packet_type(EncoderType::Video, 0) else {
            return -1;
        };
        let video_idx = i64::try_from(video_idx).expect("queue length fits i64");

        // C: max_idx = video_idx;
        //    video = &output->interleaved_packets.array[video_idx];
        //    duration_usec = video->timebase_num * 1000000LL / video->timebase_den;
        let mut max_idx = video_idx;
        let (v_tb_num, v_tb_den, v_dts_usec) = {
            let v = &self.queue[usize::try_from(video_idx).expect("> 0")].pkt;
            (v.timebase_num, v.timebase_den, v.dts_usec)
        };
        let mut duration_usec = i64::from(v_tb_num) * 1_000_000 / i64::from(v_tb_den);

        // C: int64_t max_diff = 0; int64_t diff = 0;
        //    int64_t max_audio_duration_usec = 0; int audio_encoders = 0;
        let mut max_diff: i64 = 0;
        let mut diff: i64 = 0;
        let mut max_audio_duration_usec: i64 = 0;
        let mut audio_encoders: i64 = 0;

        for i in 0..MAX_OUTPUT_AUDIO_ENCODERS {
            if self.audio_encoders[i].is_none() {
                continue;
            }
            audio_encoders += 1;

            // C: audio_idx = find_first_packet_type_idx(output,
            //    OBS_ENCODER_AUDIO, i);
            //    if (audio_idx == -1) {
            //        output->received_audio = false;
            //        return -1;
            //    }
            let Some(audio_idx) = self.find_first_packet_type(EncoderType::Audio, i) else {
                self.received_audio = false;
                return -1;
            };
            let audio_idx = i64::try_from(audio_idx).expect("queue length fits i64");

            // C: audio = &output->interleaved_packets.array[audio_idx];
            //    if (audio_idx > max_idx) max_idx = audio_idx;
            if audio_idx > max_idx {
                max_idx = audio_idx;
            }

            // C: diff = audio->dts_usec - video->dts_usec;
            //    if (diff > max_diff) max_diff = diff;
            diff = self.queue[usize::try_from(audio_idx).expect("> 0")]
                .pkt
                .dts_usec
                - v_dts_usec;
            if diff > max_diff {
                max_diff = diff;
            }

            // C: audio_duration_usec = get_encoder_duration(output->audio_encoders[i]);
            //    if (audio_duration_usec > max_audio_duration_usec)
            //        max_audio_duration_usec = audio_duration_usec;
            let audio_duration_usec = Self::get_encoder_duration(
                self.audio_encoders[i].as_ref().expect("attached above"),
            );
            if audio_duration_usec > max_audio_duration_usec {
                max_audio_duration_usec = audio_duration_usec;
            }
        }

        // C: /* Once multiple audio encoders are running they are almost
        //    always out of phase by ~Xms. ... Instead give up on a tight
        //    video sync. */
        //    if (audio_encoders > 1 && duration_usec < max_audio_duration_usec)
        //        duration_usec = max_audio_duration_usec;
        if audio_encoders > 1 && duration_usec < max_audio_duration_usec {
            duration_usec = max_audio_duration_usec;
        }

        // C: return diff > duration_usec ? max_idx + 1 : 0;
        // (**Q-5**: `diff` — the LAST examined audio track's gap, not
        // `max_diff`.)
        if diff > duration_usec { max_idx + 1 } else { 0 }
    }

    /// C: `discard_to_idx` (obs-output.c:1885 — R41/R46): discard the
    /// packets `[0, idx)` — the video packets' frame-timing records pop
    /// from the front (the C's `da_pop_front` asserts non-empty; the
    /// invariant — every queued video packet pushed a record on arrival —
    /// holds, the port guards), every packet's reference drops (the C's
    /// `obs_encoder_packet_release`). The C's discard debug logs are
    /// compiled out (`DEBUG_STARTING_PACKETS == 0`) — no host needed.
    fn discard_to_idx(&mut self, idx: usize) {
        let n = idx.min(self.queue.len());
        for i in 0..n {
            let qp = &self.queue[i];
            if qp.pkt.encoder_type == EncoderType::Video {
                // C: #if DEBUG_STARTING_PACKETS == 1 — the discard debug
                //    logs are compiled out (the constant is 0).
                // C: da_pop_front(output->encoder_packet_times[packet->track_idx]);
                if !self.encoder_packet_times[qp.pkt.track_idx].is_empty() {
                    self.encoder_packet_times[qp.pkt.track_idx].remove(0);
                }
            }
            // C: obs_encoder_packet_release(packet); — the owner drops
            // with the entry below (free-at-zero).
        }
        self.queue.drain(..n);
    }

    /// C: `prune_interleaved_packets` (obs-output.c:1902 — R45): `false`
    /// = stay in start-up (the prune failed); otherwise discard to the
    /// start index (the prune's `max_idx + 1`, or R46's start index when
    /// nothing was pruned) and return `true`. The C's dump is compiled out
    /// (`DEBUG_STARTING_PACKETS == 0`) — no host needed.
    fn prune_interleaved_packets(&mut self) -> bool {
        // C: size_t start_idx = 0;
        //    int prune_start = prune_premature_packets(output);
        let prune_start = self.prune_premature_packets();

        // C: /* prunes the first video packet if it's too far away from
        //    audio */
        //    if (prune_start == -1) return false;
        //    else if (prune_start != 0) start_idx = (size_t)prune_start;
        //    else start_idx = get_interleaved_start_idx(output);
        let start_idx = if prune_start == -1 {
            return false;
        } else if prune_start != 0 {
            usize::try_from(prune_start).expect("prune_start >= 0")
        } else {
            self.get_interleaved_start_idx()
        };

        // C: if (start_idx) discard_to_idx(output, start_idx);
        if start_idx != 0 {
            self.discard_to_idx(start_idx);
        }
        true
    }

    /// C: `discard_unused_audio_packets` (obs-output.c:2113 — R47's gate
    /// drop): discard the queued packets with `dts_usec <` the dropped
    /// video packet's (the keyframe gate's "throw away queued audio older
    /// than the dropped packet").
    fn discard_unused_audio_packets(&mut self, dts_usec: i64) {
        // C: size_t idx = 0;
        //    for (; idx < output->interleaved_packets.num; idx++) {
        //        struct encoder_packet *p = &...array[idx];
        //        if (p->dts_usec >= dts_usec) break;
        //    }
        let mut idx = 0;
        while idx < self.queue.len() && self.queue[idx].pkt.dts_usec < dts_usec {
            idx += 1;
        }
        // C: if (idx) discard_to_idx(output, idx);
        if idx != 0 {
            self.discard_to_idx(idx);
        }
    }

    // ── R47: the initialize ───────────────────────────────────────────────

    /// C: `get_audio_and_video_packets` (obs-output.c:1970 — R47): the
    /// first queued packet index of every attached track (video: a missing
    /// one clears `received_video[i]` and fails; audio: a missing one
    /// clears `received_audio` and fails). Returns `found_video` (the C's
    /// return — true when any video packet was found). The out-arrays are
    /// the queue indices (`None` = the slot is not attached).
    // The loops index the out-arrays AND `self.video_encoders` /
    // `self.audio_encoders` at the same slot (the C's parallel arrays) —
    // the iterator form clippy suggests cannot see the self field.
    #[allow(clippy::needless_range_loop)]
    fn get_audio_and_video_packets(
        &mut self,
        video: &mut [Option<usize>; MAX_OUTPUT_VIDEO_ENCODERS],
        audio: &mut [Option<usize>; MAX_OUTPUT_AUDIO_ENCODERS],
    ) -> bool {
        let mut found_video = false;
        for i in 0..MAX_OUTPUT_VIDEO_ENCODERS {
            if self.video_encoders[i].is_some() {
                match self.find_first_packet_type(EncoderType::Video, i) {
                    Some(idx) => {
                        video[i] = Some(idx);
                        found_video = true;
                    }
                    None => {
                        self.received_video[i] = false;
                        return false;
                    }
                }
            }
        }
        for i in 0..MAX_OUTPUT_AUDIO_ENCODERS {
            if self.audio_encoders[i].is_some() {
                match self.find_first_packet_type(EncoderType::Audio, i) {
                    Some(idx) => {
                        audio[i] = Some(idx);
                    }
                    None => {
                        self.received_audio = false;
                        return false;
                    }
                }
            }
        }
        found_video
    }

    /// C: `initialize_interleaved_packets` (obs-output.c:1999 — R47):
    ///
    /// - fails (clearing the missing stream's received flag) if some
    ///   attached track has no queued packet;
    /// - fails with `received_audio = false` if for any audio track the
    ///   **last** queued audio packet has `dts_usec <` the first video
    ///   packet's (no audio past the first video packet — stay in
    ///   start-up);
    /// - discards to the start index (R46) and re-fetches;
    /// - the offsets: `video_offsets[t] =` the first queued video packet
    ///   **PTS** of track t; `audio_offsets[t] =` the first audio packet
    ///   **DTS** only when that dts > 0;
    /// - `highest_audio_ts -=` the first audio packet's `dts_usec`;
    /// - every queued packet is shifted by its track's offset +
    ///   `dts_usec` recomputed (Q-2 — no `start_ts`); the frame-timing
    ///   records are shifted by the video offset
    ///   ([`apply_ept_offsets`](Self::apply_ept_offsets) runs after, R44).
    // The loops index the local out-arrays AND the self encoder tables /
    // the queue at the same slot (the C's parallel arrays) — the iterator
    // form clippy suggests cannot see the other borrows.
    #[allow(clippy::needless_range_loop)]
    fn initialize_interleaved_packets(&mut self) -> bool {
        // C: if (!get_first_audio_encoder_index(output, &first_audio_idx))
        //        return false;
        //    if (!get_first_video_encoder_index(output, &first_video_idx))
        //        return false;
        let (Some(first_audio_idx), Some(first_video_idx)) = (
            self.first_audio_encoder_index(),
            self.first_video_encoder_index(),
        ) else {
            return false;
        };

        // C: struct encoder_packet *video[MAX_OUTPUT_VIDEO_ENCODERS] = {0};
        //    struct encoder_packet *audio[MAX_OUTPUT_AUDIO_ENCODERS] = {0};
        //    struct encoder_packet *last_audio[MAX_OUTPUT_AUDIO_ENCODERS] = {0};
        let mut video: [Option<usize>; MAX_OUTPUT_VIDEO_ENCODERS] =
            [None; MAX_OUTPUT_VIDEO_ENCODERS];
        let mut audio: [Option<usize>; MAX_OUTPUT_AUDIO_ENCODERS] =
            [None; MAX_OUTPUT_AUDIO_ENCODERS];
        let mut last_audio: [Option<usize>; MAX_OUTPUT_AUDIO_ENCODERS] =
            [None; MAX_OUTPUT_AUDIO_ENCODERS];

        // C: if (!get_audio_and_video_packets(output, video, audio))
        //        return false;
        if !self.get_audio_and_video_packets(&mut video, &mut audio) {
            return false;
        }

        for i in 0..MAX_OUTPUT_AUDIO_ENCODERS {
            if self.audio_encoders[i].is_some() {
                last_audio[i] = self.find_last_packet_type(EncoderType::Audio, i);
            }
        }

        // C: /* ensure that there is audio past the first video packet */
        //    for (...) if (audio_encoders[i]) {
        //        if (last_audio[i]->dts_usec < video[first_video_idx]->dts_usec) {
        //            output->received_audio = false;
        //            return false;
        //        }
        //    }
        let first_video_dts_usec = self.queue
            [video[first_video_idx].expect("attached + found above")]
        .pkt
        .dts_usec;
        for i in 0..MAX_OUTPUT_AUDIO_ENCODERS {
            if self.audio_encoders[i].is_some() {
                let last = last_audio[i].expect("attached track has a packet (fetched above)");
                if self.queue[last].pkt.dts_usec < first_video_dts_usec {
                    self.received_audio = false;
                    return false;
                }
            }
        }

        // C: /* clear out excess starting audio if it hasn't been already */
        //    start_idx = get_interleaved_start_idx(output);
        //    if (start_idx) {
        //        discard_to_idx(output, start_idx);
        //        if (!get_audio_and_video_packets(output, video, audio))
        //            return false;
        //    }
        let start_idx = self.get_interleaved_start_idx();
        if start_idx != 0 {
            self.discard_to_idx(start_idx);
            if !self.get_audio_and_video_packets(&mut video, &mut audio) {
                return false;
            }
        }

        // C: /* get new offsets */
        //    for (...) if (video_encoders[i])
        //        output->video_offsets[i] = video[i]->pts;
        //    for (...) if (audio_encoders[i] && audio[i]->dts > 0)
        //        output->audio_offsets[i] = audio[i]->dts;
        for i in 0..MAX_OUTPUT_VIDEO_ENCODERS {
            if self.video_encoders[i].is_some() {
                let idx = video[i].expect("attached + found above");
                self.video_offsets[i] = self.queue[idx].pkt.pts;
            }
        }
        for i in 0..MAX_OUTPUT_AUDIO_ENCODERS {
            if self.audio_encoders[i].is_some() {
                let idx = audio[i].expect("attached + found above");
                let dts = self.queue[idx].pkt.dts;
                // C: only when the first audio dts is positive (R47 — the
                // priming packets with dts <= 0 do not set the offset;
                // il_audio_priming).
                if dts > 0 {
                    self.audio_offsets[i] = dts;
                }
            }
        }

        // C: /* subtract offsets from highest TS offset variables */
        //    output->highest_audio_ts -= audio[first_audio_idx]->dts_usec;
        let first_audio_dts_usec = self.queue
            [audio[first_audio_idx].expect("attached + found above")]
        .pkt
        .dts_usec;
        self.highest_audio_ts -= first_audio_dts_usec;

        // C: /* apply new offsets to all existing packet DTS/PTS values */
        //    for (...) { apply_interleaved_packet_offset(output, packet, NULL); }
        for i in 0..self.queue.len() {
            self.apply_interleaved_packet_offset(i);
        }
        true
    }

    /// C: `apply_interleaved_packet_offset` (obs-output.c:1442 — R47's
    /// queued-packet shape; the `NULL` timing record): the track offset
    /// off dts/pts + `dts_usec` recomputed as `packet_dts_usec(out)`
    /// (**Q-2** — from `dts` alone, no `start_ts`).
    fn apply_interleaved_packet_offset(&mut self, queue_idx: usize) {
        // C: offset = (out->type == OBS_ENCODER_VIDEO) ?
        //    output->video_offsets[out->track_idx] : output->audio_offsets[out->track_idx];
        let offset = {
            let p = &self.queue[queue_idx].pkt;
            if p.encoder_type == EncoderType::Video {
                self.video_offsets[p.track_idx]
            } else {
                self.audio_offsets[p.track_idx]
            }
        };
        // C: out->dts -= offset; out->pts -= offset;
        //    (packet_time: NULL on this path — R47)
        //    out->dts_usec = packet_dts_usec(out);
        let p = &mut self.queue[queue_idx].pkt;
        p.dts -= offset;
        p.pts -= offset;
        p.dts_usec = packet_dts_usec(p.dts, p.timebase_den);
    }

    /// C: `apply_ept_offsets` (obs-output.c:2195 — R47/R44): the
    /// frame-timing records' pts shift by the video offset (the records
    /// associate with packets whose pts were shifted by the same offset).
    fn apply_ept_offsets(&mut self) {
        for i in 0..MAX_OUTPUT_VIDEO_ENCODERS {
            for j in 0..self.encoder_packet_times[i].len() {
                self.encoder_packet_times[i][j].pts -= self.video_offsets[i];
            }
        }
    }

    // ── the inspection surface (the conformance state/queue lines) ────────

    /// C: `output->interleaved_packets.num` (the `state`/`queue` lines'
    /// `queued`/`n`).
    #[must_use]
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    /// C: `output->received_video[track]` (the `state` line's `recv_v`).
    #[must_use]
    pub fn received_video(&self, track: usize) -> bool {
        self.received_video[track]
    }

    /// C: `output->received_audio` (the `state` line's `recv_a`).
    #[must_use]
    pub fn received_audio(&self) -> bool {
        self.received_audio
    }

    /// C: `output->highest_audio_ts` (the `state` line's `hi_a`).
    #[must_use]
    pub fn highest_audio_ts(&self) -> i64 {
        self.highest_audio_ts
    }

    /// C: `output->highest_video_ts[track]` (the `state` line's `hi_v0`).
    #[must_use]
    pub fn highest_video_ts(&self, track: usize) -> i64 {
        self.highest_video_ts[track]
    }

    /// C: `output->video_offsets[track]` (the `state` line's `voff`).
    #[must_use]
    pub fn video_offset(&self, track: usize) -> i64 {
        self.video_offsets[track]
    }

    /// C: `output->audio_offsets[track]` (the `state` line's `aoff`).
    #[must_use]
    pub fn audio_offset(&self, track: usize) -> i64 {
        self.audio_offsets[track]
    }

    /// C: `output->interleaver_max_batch_size` (the `state` line's
    /// `batch` — Q-7: never reset).
    #[must_use]
    pub fn interleaver_max_batch_size(&self) -> usize {
        self.interleaver_max_batch_size
    }

    /// The interleaved queue's `(type, track_idx, dts_usec)` entries in
    /// order (the `queue` line's list — the C's
    /// `printf(" %c%zu@%" PRId64, ...)`).
    #[must_use]
    pub fn queue_entries(&self) -> Vec<(EncoderType, usize, i64)> {
        self.queue
            .iter()
            .map(|qp| (qp.pkt.encoder_type, qp.pkt.track_idx, qp.pkt.dts_usec))
            .collect()
    }
}

/// The C's `obs_encoder_packet_create_instance(&out, packet)`
/// (obs-encoder.c:1888 — R42's copy): a fresh reference-counted block with
/// the payload copied (S-041 §3.3) + the struct copy.
fn copy_packet(packet: &EncoderPacket) -> InterleavedPacket {
    // C: obs_encoder_packet_create_instance(&out, packet) — the payload
    // copy (the C memcpy's `packet->size` bytes from `packet->data`).
    let payload: &[u8] = if packet.size == 0 || packet.data.is_null() {
        &[]
    } else {
        // SAFETY: the packet contract (S-041 §3.3 — the same one
        // `crate::delay`'s `push_packet` relies on): a packet with
        // `size > 0` and a non-NULL `data` carries `size` readable bytes
        // for the duration of the call.
        unsafe { core::slice::from_raw_parts(packet.data, packet.size) }
    };
    let owner = PacketData::new(payload);
    let mut pkt = *packet; // C: create_instance copies the struct fields too.
    pkt.data = owner.data_ptr();
    InterleavedPacket { pkt, owner }
}

/// C: `util_mul_div64` (util/util_uint64.h:23) — `num * mul / div` (the
/// exact result; the C's MSVC path is a 128-bit divide, the portable path
/// avoids the overflow — the u128 port is identical for every value the
/// batch path sees).
fn util_mul_div64(num: u64, mul: u64, div: u64) -> u64 {
    // The batch inputs are 1e9-scale; the product fits u128 with room (and
    // the C's exact path has the same bound).
    let r = u128::from(num) * u128::from(mul) / u128::from(div);
    u64::try_from(r).expect("util_mul_div64 result fits u64")
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── a minimal in-crate host for the unit tests ────────────────────────
    // (the conformance fake core — the full harness — lives in
    // tests/common/delay.rs; the vector replays drive that.)

    #[derive(Default)]
    struct MiniHost {
        name: String,
        logs: Vec<(LogLevel, String)>,
        /// The delivered packets (`(track, pts, dts, dts_usec, keyframe)`
        /// — the `encoded_packet` sink).
        delivered: Vec<(usize, i64, i64, i64, bool)>,
    }

    impl InterleaveHost for MiniHost {
        fn output_name(&self) -> &str {
            &self.name
        }
        fn send_packet(&mut self, packet: &mut EncoderPacket) {
            self.delivered.push((
                packet.track_idx,
                packet.pts,
                packet.dts,
                packet.dts_usec,
                packet.keyframe,
            ));
        }
        fn log(&mut self, level: LogLevel, msg: String) {
            self.logs.push((level, msg));
        }
    }

    fn host() -> MiniHost {
        MiniHost {
            name: "o".to_string(),
            ..Default::default()
        }
    }

    /// The 30 fps + 1024 @ 48 kHz configuration every conformance script
    /// uses (batch size 5 — R50). The video encoder's `divisor` is the C's
    /// default `frame_rate_divisor = 1` (obs-encoder.c:148).
    fn interleaver_1v1a() -> Interleaver {
        let mut il = Interleaver::new();
        il.set_video_encoder(
            0,
            Some(InterleaveEncoder {
                timebase_num: 1,
                timebase_den: 30,
                divisor: 1,
                ..Default::default()
            }),
        );
        il.set_audio_encoder(
            0,
            Some(InterleaveEncoder {
                timebase_num: 1,
                timebase_den: 48000,
                framesize: 1024,
                sample_rate: 48000,
                ..Default::default()
            }),
        );
        il
    }

    /// The 30 fps + 1024 @ 48 kHz, TWO audio tracks configuration.
    fn interleaver_1v2a() -> Interleaver {
        let mut il = interleaver_1v1a();
        il.set_audio_encoder(
            1,
            Some(InterleaveEncoder {
                timebase_num: 1,
                timebase_den: 48000,
                framesize: 1024,
                sample_rate: 48000,
                ..Default::default()
            }),
        );
        il
    }

    fn pkt(
        encoder_type: EncoderType,
        track: usize,
        pts: i64,
        dts: i64,
        keyframe: bool,
    ) -> EncoderPacket {
        EncoderPacket {
            encoder_type,
            track_idx: track,
            pts,
            dts,
            keyframe,
            timebase_num: 1,
            timebase_den: if encoder_type == EncoderType::Video {
                30
            } else {
                48000
            },
            ..EncoderPacket::default()
        }
    }

    fn video(pts: i64, dts: i64, kf: bool) -> EncoderPacket {
        pkt(EncoderType::Video, 0, pts, dts, kf)
    }

    fn audio(pts: i64, dts: i64) -> EncoderPacket {
        pkt(EncoderType::Audio, 0, pts, dts, false)
    }

    /// R50/Q-7: 30 fps + 1024 @ 48 kHz → 2 + 3 = 5; the size accumulates
    /// (never reset) over the starts of the same output: 5, 10, 15 (the
    /// il_batch_accumulates vector's shape).
    #[test]
    fn batch_size_accumulates_and_never_resets() {
        let mut il = interleaver_1v1a();
        let mut h = host();
        il.calculate_batch_size(&mut h, 30, 1);
        assert_eq!(il.interleaver_max_batch_size(), 5);
        assert!(h.logs.iter().any(|(l, m)| *l == LogLevel::Debug
            && m == "Maximum interleaver batch size for 'o' calculated to be 5 packets"));
        // Q-7: reset (R40) does NOT touch the batch size; a second begin
        // accumulates.
        il.reset();
        assert_eq!(il.interleaver_max_batch_size(), 5);
        il.calculate_batch_size(&mut h, 30, 1);
        assert_eq!(il.interleaver_max_batch_size(), 10);
        il.calculate_batch_size(&mut h, 30, 1);
        assert_eq!(il.interleaver_max_batch_size(), 15);
    }

    /// R40: the reset clears the received flags, the offsets, the highest
    /// timestamps (INT64_MIN for video) + the queue — but NOT the batch
    /// size (Q-7) and NOT total_frames (the C resets that separately at
    /// the top of begin_data_capture).
    #[test]
    fn reset_clears_packet_state_not_batch_or_frames() {
        let mut il = interleaver_1v1a();
        let mut h = host();
        il.calculate_batch_size(&mut h, 30, 1);
        let mut p = audio(0, 0);
        il.interleave_packets(&mut p, None, &InterleaveCtx::active(), &mut h);
        assert!(il.received_audio());
        il.reset_total_frames();
        assert_eq!(il.total_frames(), 0);
        il.reset();
        assert!(!il.received_audio());
        assert!(!il.received_video(0));
        assert_eq!(il.highest_audio_ts(), 0);
        assert_eq!(il.highest_video_ts(0), i64::MIN);
        assert_eq!(il.video_offset(0), 0);
        assert_eq!(il.audio_offset(0), 0);
        assert_eq!(il.queued(), 0);
        assert_eq!(il.interleaver_max_batch_size(), 5); // Q-7
    }

    /// R41: a non-keyframe video packet while the track's received flag is
    /// clear is dropped — and the queued audio older than it is discarded
    /// (the gate's `discard_unused_audio_packets`; the
    /// il_gating_keyframe vector's shape).
    #[test]
    fn keyframe_gate_drops_delta_and_older_audio() {
        let mut il = interleaver_1v1a();
        let mut h = host();
        // Two audio packets queued (received_audio, no video yet):
        // dts_usec 0 and 21333 (1024 * 1e6 / 48000).
        let mut a0 = audio(0, 0);
        il.interleave_packets(&mut a0, None, &InterleaveCtx::active(), &mut h);
        let mut a1 = audio(1024, 1024);
        a1.dts_usec = 21333;
        il.interleave_packets(&mut a1, None, &InterleaveCtx::active(), &mut h);
        assert_eq!(il.queued(), 2);
        // The delta video packet (dts_usec 66666 = 2 * 1e6 / 30) — dropped
        // by the gate; the audio with dts_usec < 66666 goes with it.
        let mut delta = video(2, 2, false);
        delta.dts_usec = 66666;
        il.interleave_packets(&mut delta, None, &InterleaveCtx::active(), &mut h);
        assert_eq!(il.queued(), 0);
        assert!(!il.received_video(0));
        assert!(h.delivered.is_empty());
        // A keyframe passes the gate (received_video set; the start-up
        // attempt fails — the audio is gone: the prune finds no audio
        // packet and clears received_audio again; the keyframe stays
        // queued).
        let mut kf = video(2, 2, true);
        kf.dts_usec = 66666;
        il.interleave_packets(&mut kf, None, &InterleaveCtx::active(), &mut h);
        assert!(il.received_video(0));
        assert_eq!(il.queued(), 1);
    }

    /// R43: at equal `dts_usec` a video packet goes before ANY queued
    /// packet — unless both are video and the new track index is greater
    /// (then after); audio keeps arrival order (the il_multitrack_*
    /// vectors' shape).
    #[test]
    fn insert_order_tie_breaks() {
        let mut il = interleaver_1v1a();
        il.set_video_encoder(
            1,
            Some(InterleaveEncoder {
                timebase_num: 1,
                timebase_den: 30,
                ..Default::default()
            }),
        );
        let mut h = host();

        // Audio at 0 queued.
        let mut a = audio(0, 0);
        il.interleave_packets(&mut a, None, &InterleaveCtx::active(), &mut h);
        // Video track 0 at 0 — before the queued audio (equal dts_usec,
        // video first).
        let mut v0 = video(0, 0, true);
        il.interleave_packets(&mut v0, None, &InterleaveCtx::active(), &mut h);
        let entries = il.queue_entries();
        assert_eq!(entries[0].0, EncoderType::Video);
        assert_eq!(entries[0].1, 0);
        assert_eq!(entries[1].0, EncoderType::Audio);

        // Video track 1 at 0 — both video, new track (1) > cur track (0)
        // → AFTER the queued video.
        let mut v1 = video(0, 0, true);
        v1.track_idx = 1;
        // Insert directly (the arrival path would need the track-1
        // received-flag dance — the insert rule is what is pinned).
        il.insert_interleaved_packet(copy_packet(&v1));
        let entries = il.queue_entries();
        assert_eq!(entries[0].1, 0); // track 0
        assert_eq!(entries[1].1, 1); // track 1 after it
        assert_eq!(entries[2].0, EncoderType::Audio);

        // Audio at 0 again — equal dts_usec, audio → arrival order
        // (after the existing audio).
        let a2 = audio(0, 0);
        il.insert_interleaved_packet(copy_packet(&a2));
        let entries = il.queue_entries();
        assert_eq!(
            entries
                .iter()
                .map(|(t, tr, _)| (*t, *tr))
                .collect::<Vec<_>>(),
            vec![
                (EncoderType::Video, 0),
                (EncoderType::Video, 1),
                (EncoderType::Audio, 0),
                (EncoderType::Audio, 0),
            ]
        );
    }

    /// Q-2 + R47: after start, `dts_usec` is recomputed from `dts` alone
    /// (no `start_ts`) — the offset-subtracted dts (the il_offsets vector:
    /// video dts 8 with offset 10 → dts -2 → dts_usec -66666).
    #[test]
    fn dts_usec_recomputed_from_dts_after_start() {
        let mut il = interleaver_1v1a();
        let mut h = host();
        // The il_offsets shape: audio (pts 5000, dts 5000) at dts_usec 0
        // (the encoder's offset_usec cancels the first packet) + video
        // keyframe (pts 10, dts 8) at dts_usec 0.
        let mut a = audio(5000, 5000);
        il.interleave_packets(&mut a, None, &InterleaveCtx::active(), &mut h);
        let mut v = video(10, 8, true);
        il.interleave_packets(&mut v, None, &InterleaveCtx::active(), &mut h);
        // voff = 10 (the first video PTS), aoff = 5000 (the first audio
        // dts > 0). The start-up sends the front — the video (inserted
        // before the audio at equal dts_usec): pts 0, dts -2, dts_usec
        // -66666 (Q-2: recomputed from dts=-2 — truncating toward zero).
        assert_eq!(il.video_offset(0), 10);
        assert_eq!(il.audio_offset(0), 5000);
        assert_eq!(h.delivered.len(), 1);
        let d = h.delivered[0];
        assert_eq!(d.0, 0); // track
        assert_eq!(d.1, 0); // pts
        assert_eq!(d.2, -2); // dts
        assert_eq!(d.3, -66666); // dts_usec (Q-2)
        assert!(d.4); // keyframe
    }

    /// Q-5 + Q-4b: with several audio tracks the prune decision uses the
    /// LAST track's gap, not the largest; the start-up prune discards
    /// [0, max_idx] inclusive of the offending audio packet (the
    /// il_prune_two_audio_tracks vector's two runs).
    #[test]
    fn prune_uses_last_tracks_gap() {
        // Run 1: track 0 far (100000us), track 1 close → the last track's
        // gap (0) decides → NO prune.
        let mut il = interleaver_1v2a();
        let mut h = host();
        // Three video keyframes at 0, 33333, 66666us.
        for dts in [0, 1, 2] {
            let mut v = video(dts, dts, true);
            v.dts_usec = packet_dts_usec(dts, 30);
            il.interleave_packets(&mut v, None, &InterleaveCtx::active(), &mut h);
        }
        assert_eq!(il.queued(), 3);
        // Track 0's first audio at 100000us (the enc_start_ts shape).
        let mut a0 = audio(0, 0);
        a0.dts_usec = 100000;
        il.interleave_packets(&mut a0, None, &InterleaveCtx::active(), &mut h);
        // Track 1's first audio at 0 — the start-up runs now (both tracks
        // delivered): the last track's gap (track 1: 0 - 0 = 0) ≤ 33333 →
        // NO prune (Q-5) — the video packets survive; the start chain sent
        // one packet.
        let mut a1 = audio(0, 0);
        a1.track_idx = 1;
        il.interleave_packets(&mut a1, None, &InterleaveCtx::active(), &mut h);
        assert_eq!(il.queued(), 4); // 5 queued - 1 sent
        assert_eq!(h.delivered.len(), 1);
        assert!(il.received_video(0));

        // Run 2 (the other way round): track 1 far → the last track's gap
        // (100000) > 33333 → prune (Q-4b: [0, max_idx] inclusive).
        let mut il2 = interleaver_1v2a();
        let mut h2 = host();
        for dts in [0, 1, 2] {
            let mut v = video(dts, dts, true);
            v.dts_usec = packet_dts_usec(dts, 30);
            il2.interleave_packets(&mut v, None, &InterleaveCtx::active(), &mut h2);
        }
        let mut b0 = audio(0, 0);
        il2.interleave_packets(&mut b0, None, &InterleaveCtx::active(), &mut h2);
        let mut b1 = audio(0, 0);
        b1.track_idx = 1;
        b1.dts_usec = 100000; // track 1 far — the LAST track decides.
        il2.interleave_packets(&mut b1, None, &InterleaveCtx::active(), &mut h2);
        // The prune discarded [0, max_idx] inclusive (Q-4b): the video
        // packets AND the offending audio are gone; initialize fails (no
        // video) → received_video cleared, stay in start-up.
        assert_eq!(il2.queued(), 0);
        assert!(!il2.received_video(0));
        assert!(h2.delivered.is_empty());
    }

    /// R48: at most two packets per arrival — the second only when
    /// `count - 1 > interleaver_max_batch_size` (the il_batch_overflow
    /// vector's shape: batch 5; the pile-up of 10 video packets sends one
    /// per arrival until the very late audio packet makes them all
    /// eligible — then two per arrival).
    #[test]
    fn at_most_two_packets_per_arrival() {
        let mut il = interleaver_1v1a();
        let mut h = host();
        // The begin's batch-size computation (R50: 2 + 3 = 5).
        il.calculate_batch_size(&mut h, 30, 1);
        // Start up with audio 0 + video 0 (the start sends the video).
        let mut a = audio(0, 0);
        il.interleave_packets(&mut a, None, &InterleaveCtx::active(), &mut h);
        let mut v = video(0, 0, true);
        il.interleave_packets(&mut v, None, &InterleaveCtx::active(), &mut h);
        assert_eq!(h.delivered.len(), 1); // the start-up's one send
        assert_eq!(il.queued(), 1); // the audio holds

        // Two more audio packets (the vector's A@21333/A@42666): nothing
        // is streamable (hi_v0 = 0 is not > their dts_usec).
        let mut a1 = audio(1024, 1024);
        a1.dts_usec = 21333;
        il.interleave_packets(&mut a1, None, &InterleaveCtx::active(), &mut h);
        let mut a2 = audio(2048, 2048);
        a2.dts_usec = 42666;
        il.interleave_packets(&mut a2, None, &InterleaveCtx::active(), &mut h);
        assert_eq!(h.delivered.len(), 1);

        // The first video after the pile-up setup (dts 1 → 33333): the
        // count (3) - 1 = 2 ≤ 5 → ONE send.
        let mut v1 = video(1, 1, false);
        v1.dts_usec = 33333;
        il.interleave_packets(&mut v1, None, &InterleaveCtx::active(), &mut h);
        assert_eq!(h.delivered.len(), 2);

        // Pile up video (dts 2..12 → 66666..366666): the vector's shape —
        // the sends continue one per arrival while the streamable count
        // stays ≤ batch + 1, then stop (the audio stalls at 42666).
        for dts in 2..12 {
            let mut v = video(dts, dts, false);
            v.dts_usec = packet_dts_usec(dts, 30);
            il.interleave_packets(&mut v, None, &InterleaveCtx::active(), &mut h);
        }
        // (The exact send count is pinned by the vector replay; the
        // invariant pinned here: no arrival ever sends more than two.)
        assert!(h.delivered.len() <= 1 + 10 * 2);

        // A very late audio packet (dts 24000 → 500000us) makes the whole
        // pile-up eligible: the count - 1 > 5 → TWO sends per arrival.
        let before = h.delivered.len();
        let mut late = audio(24000, 24000);
        late.dts_usec = 500000;
        il.interleave_packets(&mut late, None, &InterleaveCtx::active(), &mut h);
        assert_eq!(h.delivered.len() - before, 2); // two sends — R48
        let mut late2 = audio(25024, 25024);
        late2.dts_usec = 521333;
        il.interleave_packets(&mut late2, None, &InterleaveCtx::active(), &mut h);
        assert_eq!(h.delivered.len() - before, 4); // two sends
        // The last one: the count falls to 6 → 6 - 1 = 5 is NOT > 5 →
        // ONE send.
        let mut late3 = audio(26048, 26048);
        late3.dts_usec = 542666;
        il.interleave_packets(&mut late3, None, &InterleaveCtx::active(), &mut h);
        assert_eq!(h.delivered.len() - before, 5); // one send
    }

    /// R46/R47: the AAC/Opus priming packets (the first audio dts <= 0)
    /// are kept and do not change the audio offset (the
    /// il_audio_priming vector's shape): the first delivered packet is the
    /// priming audio packet itself (re-sorted to the front at its true
    /// dts_usec).
    #[test]
    fn priming_audio_kept_and_offset_untouched() {
        let mut il = interleaver_1v1a();
        let mut h = host();
        // Audio (pts 0, dts -1024) at dts_usec 0 (the encoder's
        // offset_usec cancels it), (pts 1024, dts 0) at 21333,
        // (pts 2048, dts 1024) at 42666 + video keyframe 0 at 0.
        let mut a0 = audio(0, -1024);
        il.interleave_packets(&mut a0, None, &InterleaveCtx::active(), &mut h);
        let mut a1 = audio(1024, 0);
        a1.dts_usec = 21333;
        il.interleave_packets(&mut a1, None, &InterleaveCtx::active(), &mut h);
        let mut a2 = audio(2048, 1024);
        a2.dts_usec = 42666;
        il.interleave_packets(&mut a2, None, &InterleaveCtx::active(), &mut h);
        let mut v = video(0, 0, true);
        il.interleave_packets(&mut v, None, &InterleaveCtx::active(), &mut h);
        // The start index: min(video 0, closest-audio 1) = 0; the priming
        // check lands on the packet at idx... the queue is
        // [V@0, A@0, A@21333, A@42666] — first_audio_idx scans to A@0
        // (pts 0 <= 0) → the adjustment lowers idx to the earliest
        // first-audio index (1 — not below 0) → no discard.
        // The offsets: voff = 0, aoff: the first audio dts = -1024 — NOT
        // > 0 → 0 (the priming packet does not set the offset).
        // The re-sort puts A@-21333 (dts -1024, offset 0) at the front →
        // the start-up sends IT (the vector's first delivery).
        assert_eq!(il.audio_offset(0), 0);
        assert_eq!(h.delivered.len(), 1);
        let d = h.delivered[0];
        assert_eq!(d.0, 0); // track 0 — the priming audio packet
        assert!(!d.4); // not a keyframe (audio)
        assert_eq!(d.1, 0); // pts
        assert_eq!(d.2, -1024); // dts
        assert_eq!(d.3, -21333); // dts_usec (recomputed)
        assert_eq!(il.queued(), 3);
    }

    /// R49: the frame-timing record is matched + removed on send; the
    /// debug logs fire when the array is empty / when no record matches.
    #[test]
    fn ept_record_consumed_on_send_with_debug_logs() {
        // Start up WITHOUT a timing record (the harness feeds records for
        // video normally — here: none) → the send logs "array empty".
        let mut il = interleaver_1v1a();
        let mut h = host();
        let mut a = audio(0, 0);
        il.interleave_packets(&mut a, None, &InterleaveCtx::active(), &mut h);
        let mut v = video(0, 0, true);
        il.interleave_packets(&mut v, None, &InterleaveCtx::active(), &mut h);
        assert!(h.logs.iter().any(|(l, m)| *l == LogLevel::Debug
            && m == "send_interleaved: Track 0 encoder packet timing array empty."));

        // A fresh interleaver WITH the matching record: consumed (no log),
        // total_frames++.
        let mut il2 = interleaver_1v1a();
        let mut h2 = host();
        let mut a = audio(0, 0);
        il2.interleave_packets(&mut a, None, &InterleaveCtx::active(), &mut h2);
        let mut v = video(0, 0, true);
        let ept = EncoderPacketTime {
            pts: 0,
            cts: 1,
            ..Default::default()
        };
        il2.interleave_packets(&mut v, Some(&ept), &InterleaveCtx::active(), &mut h2);
        assert_eq!(il2.total_frames(), 1);
        assert!(
            !h2.logs
                .iter()
                .any(|(_, m)| m.contains("empty") || m.contains("not found"))
        );

        // A non-matching record → "not found".
        let mut il3 = interleaver_1v1a();
        let mut h3 = host();
        let mut a = audio(0, 0);
        il3.interleave_packets(&mut a, None, &InterleaveCtx::active(), &mut h3);
        let mut v = video(0, 0, true);
        let ept = EncoderPacketTime {
            pts: 99, // never matches the packet's pts 0
            cts: 1,
            ..Default::default()
        };
        il3.interleave_packets(&mut v, Some(&ept), &InterleaveCtx::active(), &mut h3);
        assert!(h3.logs.iter().any(|(l, m)| *l == LogLevel::Debug
            && m == "send_interleaved: Track 0 encoder packet timing for PTS0 not found."));
    }

    /// R41: the output-not-active guard — nothing happens.
    #[test]
    fn inactive_output_ignores_packets() {
        let mut il = interleaver_1v1a();
        let mut h = host();
        let mut v = video(0, 0, true);
        il.interleave_packets(&mut v, None, &InterleaveCtx { active: false }, &mut h);
        assert_eq!(il.queued(), 0);
        assert!(h.delivered.is_empty());
    }

    /// R45: the prune failure paths — no video packet → -1 (stay in
    /// start-up); a track's first audio missing → received_audio cleared,
    /// -1.
    #[test]
    fn prune_failure_paths() {
        let mut il = interleaver_1v1a();
        // No video packet → prune fails.
        assert_eq!(il.prune_premature_packets(), -1);

        // A second audio track with no queued packet → received_audio
        // cleared, -1 (the arrival's start-up attempt hits it).
        il.set_audio_encoder(
            1,
            Some(InterleaveEncoder {
                timebase_num: 1,
                timebase_den: 48000,
                framesize: 1024,
                sample_rate: 48000,
                ..Default::default()
            }),
        );
        let mut h = host();
        let mut v = video(0, 0, true);
        il.interleave_packets(&mut v, None, &InterleaveCtx::active(), &mut h);
        let mut a = audio(0, 0);
        il.interleave_packets(&mut a, None, &InterleaveCtx::active(), &mut h);
        assert!(!il.received_audio());
    }

    /// R47: initialize fails when the last audio packet does not extend
    /// past the first video packet (received_audio cleared — stay in
    /// start-up); a later audio packet (past the video) starts it.
    #[test]
    fn initialize_requires_audio_past_video() {
        let mut il = interleaver_1v1a();
        let mut h = host();
        // Video keyframe at 100000us (dts 3), audio only at 0.
        let mut a = audio(0, 0);
        il.interleave_packets(&mut a, None, &InterleaveCtx::active(), &mut h);
        let mut v = video(3, 3, true);
        v.dts_usec = 100000;
        il.interleave_packets(&mut v, None, &InterleaveCtx::active(), &mut h);
        // The start-up: prune ok (diff 0 - 100000 ≤ 33333 → 0);
        // initialize: last_audio (A@0) < video (100000) → fail,
        // received_audio cleared.
        assert!(!il.received_audio());
        assert!(h.delivered.is_empty());
        assert_eq!(il.queued(), 2);
        // A later audio packet (past the video) → the start runs.
        let mut a2 = audio(1024, 1024);
        a2.dts_usec = 121333;
        il.interleave_packets(&mut a2, None, &InterleaveCtx::active(), &mut h);
        assert!(il.received_audio());
        assert!(!h.delivered.is_empty());
    }

    /// The `util_mul_div64` port (u128 intermediate — identical to the C's
    /// exact path for the batch inputs).
    #[test]
    fn mul_div_exactness() {
        assert_eq!(util_mul_div64(1_000_000_000, 1, 30), 33_333_333);
        assert_eq!(util_mul_div64(1_000_000_000, 1024, 48000), 21_333_333);
        assert_eq!(util_mul_div64(1_000_000_000, 2, 3), 666_666_666);
    }
}
