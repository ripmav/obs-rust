//! The fake output — `CaptionOutput`: the caption side of the OBS output
//! object ([`crate::inject::add_caption`]'s caller), ported for P2-21.2.
//!
//! The C's `struct obs_output` carries `caption_tracks[MAX_OUTPUT_VIDEO_ENCODERS]`
//! (one [`CaptionTrackData`] per video-encoder slot, created when a video
//! encoder is assigned — `obs_output_set_video_encoder`, obs-output.c:1051-1055),
//! each guarded by its own `caption_mutex`, plus the `active` flag. The
//! real output object is P4-23 — this port stands in for it with the fake:
//!
//! - [`CaptionOutput::output_caption`] — `obs_output_caption`
//!   (obs-output.c:3116): queue the CEA-708 CC packets on EVERY
//!   initialised track.
//! - [`CaptionOutput::output_caption_text1`] /
//!   [`CaptionOutput::output_caption_text2`] — the caption-text entry
//!   points (obs-output.c:3147-3175): text1 delegates to text2 with the
//!   2.0-second display duration; text2 checks the `active` flag and
//!   appends one truncated text node per initialised track.
//! - [`CaptionOutput::send_interleaved_captions`] — the caption block of
//!   `send_interleaved` (obs-output.c:1690-1715): the frame-timestamp
//!   gating that decides when the text queue / the CC queue feed
//!   [`add_caption`](crate::inject::add_caption) and updates the two
//!   gating timestamps.
//! - [`CaptionOutput::attach_video_encoder`] /
//!   [`detach_video_encoder`] — the caption-track create/destroy of the
//!   encoder assignment (obs-output.c:1051-1055).
//! - [`CaptionOutput::reset_captions_on_start`] /
//!   [`CaptionOutput::free_pending_text_on_stop`] — the caption-state
//!   resets of the start/stop paths (obs-output.c:381-390 / 515-523).
//!
//! Threading: the C's per-track `pthread_mutex` becomes a per-track
//! [`Mutex`] (std — no new dependency; the C's pthread mutex has no
//! poisoning, and a panic while holding it aborts the C process — the port
//! recovers the guard on poison and proceeds with the state as-is, the
//! closest safe equivalent). The lock structure mirrors the C exactly:
//! every public entry point takes the track's lock for the duration of one
//! operation, and [`add_caption`](crate::inject::add_caption) runs with
//! the caller holding the lock (as the C's does — `send_interleaved`
//! locks, then calls it). No operation ever nests locks, so the port is
//! deadlock-free by construction (one lock per operation, the C's order).
//!
//! The C's `obs_output_valid` (a non-NULL + validity check —
//! `obs_ptr_valid`) is the port's type system: the entry points take
//! `&self`, so a NULL output is not expressible.

use std::sync::{Mutex, MutexGuard};

use crate::MAX_OUTPUT_VIDEO_ENCODERS;
use crate::inject::{VideoPacket, add_caption};
use crate::track::{CaptionTrackData, Cea708Data};

/// One caption track: the C's `caption_track_data` + its `caption_mutex`
/// (the port keeps the lock and the state together — the state machine
/// itself is [`CaptionTrackData`], unlocked, exactly as the C's
/// `add_caption`/entry-point loop bodies run with the caller holding the
/// lock).
#[derive(Debug)]
struct CaptionTrack {
    data: Mutex<CaptionTrackData>,
}

/// The fake output — the caption side of `struct obs_output`
/// (see the module docs).
#[derive(Debug, Default)]
pub struct CaptionOutput {
    /// `output->caption_tracks[]` — one slot per video-encoder index;
    /// `None` = uninitialised (the C's NULL — no video encoder assigned).
    tracks: [Option<CaptionTrack>; MAX_OUTPUT_VIDEO_ENCODERS],
    /// `output->active` — the C's atomic flag (`active(output)`,
    /// obs-output.c:35-38; set on start, obs-output.c:2790). The text
    /// entry points drop their input while inactive.
    active: bool,
}

/// Lock one track's state, recovering the guard on poison (see the module
/// docs — the C's pthread mutex has no poisoning).
fn lock_track(track: &CaptionTrack) -> MutexGuard<'_, CaptionTrackData> {
    track.data.lock().unwrap_or_else(|e| e.into_inner())
}

impl CaptionOutput {
    /// A fresh output: no tracks initialised (the C's `bzalloc` — every
    /// `caption_tracks[i]` NULL), inactive.
    #[must_use]
    pub fn new() -> Self {
        Self {
            tracks: std::array::from_fn(|_| None),
            active: false,
        }
    }

    /// Set the `active` flag (the C's `os_atomic_set_bool(&output->active,
    /// ...)` on start/stop). The text entry points drop their input while
    /// inactive ([`CaptionOutput::output_caption_text2`]).
    pub fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    /// The `active` flag (the C's `active(output)`).
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// The caption-track creation of the video-encoder assignment
    /// (obs-output.c:1051-1055 — `destroy_caption_track` +
    /// `create_caption_track` when the encoder is non-NULL): a fresh,
    /// empty track replaces any previous one at `track_idx`.
    ///
    /// Deviations (documented): the C gates the index on the output's
    /// `OBS_OUTPUT_MULTI_TRACK_VIDEO` flag (obs-output.c:1032-1040 — a
    /// non-multi-track output only takes index 0), rejects the call when
    /// the output is not `active`, and early-returns when the slot already
    /// holds the same encoder (obs-output.c:1024-1049); these are
    /// output-vtable concerns (P4-23), so the fake accepts any index below
    /// [`MAX_OUTPUT_VIDEO_ENCODERS`] with no active/identity gate.
    pub fn attach_video_encoder(&mut self, track_idx: usize) {
        if track_idx >= MAX_OUTPUT_VIDEO_ENCODERS {
            return;
        }
        self.tracks[track_idx] = Some(CaptionTrack {
            data: Mutex::new(CaptionTrackData::new()),
        });
    }

    /// The caption-track destruction of the video-encoder assignment
    /// (obs-output.c:1051-1053 — `destroy_caption_track`: the C frees the
    /// mutex + the deque + the text list; the port drops the state).
    pub fn detach_video_encoder(&mut self, track_idx: usize) {
        if track_idx >= MAX_OUTPUT_VIDEO_ENCODERS {
            return;
        }
        self.tracks[track_idx] = None;
    }

    /// `obs_output_caption` (obs-output.c:3116-3129) — queue the CEA-708
    /// CC packets on EVERY initialised track (the C's loop skips the NULL
    /// slots; there is no `active` check on this path — the C has none).
    pub fn output_caption(&self, captions: &Cea708Data<'_>) {
        for track in self.tracks.iter().flatten() {
            let mut data = lock_track(track);
            data.push_cc_packets(captions.data, captions.packets);
        }
    }

    /// `obs_output_output_caption_text1` (obs-output.c:3147-3152) — the
    /// two-argument form: delegate to text2 with the 2.0-second display
    /// duration (the C's `2.0f` float literal widening to the double
    /// parameter — exactly 2.0).
    pub fn output_caption_text1(&self, text: &str) {
        self.output_caption_text2(text, 2.0);
    }

    /// `obs_output_output_caption_text2` (obs-output.c:3154-3175) — queue
    /// one caption-text node per initialised track. The C's
    /// `obs_output_valid` check is the port's type system (`&self`); the
    /// `active` check drops the input while the output is inactive. The
    /// text is truncated to [`CAPTION_LINE_BYTES`] by
    /// [`CaptionTrackData::push_text`] (the C's `snprintf` —
    /// [`CaptionText::new`](crate::track::CaptionText::new)).
    ///
    /// [`CAPTION_LINE_BYTES`]: crate::CAPTION_LINE_BYTES
    pub fn output_caption_text2(&self, text: &str, display_duration: f64) {
        if !self.active {
            return;
        }
        for track in self.tracks.iter().flatten() {
            let mut data = lock_track(track);
            data.push_text(text, display_duration);
        }
    }

    /// The caption block of `send_interleaved` (obs-output.c:1690-1715) —
    /// the frame-timestamp gating for one video packet:
    ///
    /// - `frame_timestamp = (pts * timebase_num) / timebase_den`,
    /// - the TEXT queue: when the head node exists and
    ///   `caption_timestamp <= frame_timestamp`, run
    ///   [`add_caption`]; on success
    ///   `caption_timestamp = frame_timestamp + display_duration`,
    /// - the CC queue: when non-empty and
    ///   `last_caption_timestamp < frame_timestamp`, set
    ///   `last_caption_timestamp = frame_timestamp` and run
    ///   [`add_caption`] (the return is not consulted — the C ignores it).
    ///
    /// The packet is mutated in place (the C's `add_caption` re-points
    /// `out->data`); all other fields are untouched.
    ///
    /// Deviations (documented): the C runs this block for video packets
    /// (`out.type == OBS_ENCODER_VIDEO`) — the fake only carries video
    /// packets; the C indexes `caption_tracks[out.track_idx]` (and
    /// dereferences it before the NULL check) — an out-of-range index or
    /// an uninitialised track is an out-of-bounds read / NULL dereference
    /// in C; the port treats both as "no track" and no-ops.
    pub fn send_interleaved_captions(&self, pkt: &mut VideoPacket) {
        if pkt.track_idx >= MAX_OUTPUT_VIDEO_ENCODERS {
            return;
        }
        let Some(track) = self.tracks[pkt.track_idx].as_ref() else {
            return;
        };
        let mut data = lock_track(track);
        let frame_timestamp = frame_timestamp(pkt);

        if !data.text_queue.is_empty() && data.caption_timestamp <= frame_timestamp {
            // The C reads the head's display_duration BEFORE add_caption
            // (which pops the head).
            let display_duration = data
                .text_queue
                .front()
                .expect("queue non-empty")
                .display_duration;
            if add_caption(&mut data, pkt) {
                data.caption_timestamp = frame_timestamp + display_duration;
            }
        }

        if !data.cc_queue.is_empty() && data.last_caption_timestamp < frame_timestamp {
            data.last_caption_timestamp = frame_timestamp;
            add_caption(&mut data, pkt);
        }
    }

    /// The caption-state reset of the start path (obs-output.c:381-390 —
    /// inside `obs_output_actual_start`): per track, `caption_timestamp =
    /// 0` and the CC deque freed + re-initialised. The TEXT queue is NOT
    /// touched (the C doesn't).
    pub fn reset_captions_on_start(&self) {
        for track in self.tracks.iter().flatten() {
            let mut data = lock_track(track);
            data.caption_timestamp = 0.0;
            data.cc_queue.clear();
        }
    }

    /// The caption-state cleanup of the stop path (obs-output.c:515-523 —
    /// inside `obs_output_actual_stop`): per track, the pending text nodes
    /// are freed (`while (ctrack->caption_head) ... bfree`).
    ///
    /// Deviation (documented): the C does NOT take the `caption_mutex`
    /// around this loop (a race against the entry points in C); the port
    /// locks for soundness — no observable difference single-threaded, and
    /// the lock is the safe reading of the C's intent.
    pub fn free_pending_text_on_stop(&self) {
        for track in self.tracks.iter().flatten() {
            let mut data = lock_track(track);
            data.text_queue.clear();
        }
    }
}

/// `(out.pts * out.timebase_num) / (double)out.timebase_den`
/// (obs-output.c:1697). The C's int64 multiply wraps on overflow (UB, but
/// that is the hardware behaviour — the port uses wrapping multiplication);
/// `timebase_den == 0` divides as a double (inf/NaN — the same as C).
fn frame_timestamp(pkt: &VideoPacket) -> f64 {
    let scaled = pkt.pts.wrapping_mul(i64::from(pkt.timebase_num));
    scaled as f64 / f64::from(pkt.timebase_den)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inject::Codec;

    fn hex(b: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(b.len() / 2);
        let mut i = 0;
        while i < b.len() {
            let hi = char::from(b[i]).to_digit(16).expect("hex") as u8;
            let lo = char::from(b[i + 1]).to_digit(16).expect("hex") as u8;
            out.push(hi * 16 + lo);
            i += 2;
        }
        out
    }

    #[test]
    fn fresh_output_has_no_tracks_and_is_inactive() {
        let mut out = CaptionOutput::new();
        assert!(!out.is_active());
        // The entry points no-op without tracks (the C skips the NULL
        // slots) — no panic, nothing queued anywhere.
        out.output_caption(&Cea708Data {
            data: &[0x00, 0x94, 0x20],
            packets: 1,
            timestamp: 0,
        });
        out.set_active(true);
        out.output_caption_text1("Hello");
        let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
        out.send_interleaved_captions(&mut pkt);
        assert_eq!(pkt.data, vec![0x65]); // unchanged
    }

    #[test]
    fn output_caption_queues_on_every_track() {
        let mut out = CaptionOutput::new();
        out.attach_video_encoder(0);
        out.attach_video_encoder(3);
        // The C's obs_output_caption has no active check.
        out.output_caption(&Cea708Data {
            data: &[0x00, 0x94, 0x20, 0x00, 0x94, 0x2f],
            packets: 2,
            timestamp: 0,
        });
        // Both tracks got the packets (checked through the injection:
        // track 0 and track 3 each produce the same SEI).
        for idx in [0, 3] {
            let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
            pkt.track_idx = idx;
            pkt.pts = 1; // the CC gate: last_caption_timestamp (0) < ft
            out.send_interleaved_captions(&mut pkt);
            // orig + 00 00 00 01 + the SEI of the two-word packet.
            assert_eq!(
                pkt.data,
                [
                    vec![0x65],
                    hex(b"00000001060411b50031474139340342fffc9420fc942fff80")
                ]
                .concat()
            );
        }
        // Track 1 (never attached): the packet is untouched.
        let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
        pkt.track_idx = 1;
        pkt.pts = 1;
        out.send_interleaved_captions(&mut pkt);
        assert_eq!(pkt.data, vec![0x65]);
    }

    #[test]
    fn text1_delegates_to_text2_with_two_seconds() {
        let mut out = CaptionOutput::new();
        out.attach_video_encoder(0);
        out.set_active(true);
        out.output_caption_text1("Hi");
        // The node carries the 2.0 display duration; the injection works
        // (the duration only matters for the gating timestamp — checked
        // in text_gating_*).
        let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
        pkt.pts = 1;
        out.send_interleaved_captions(&mut pkt);
        assert_ne!(pkt.data, vec![0x65]);
    }

    #[test]
    fn text_dropped_while_inactive() {
        let mut out = CaptionOutput::new();
        out.attach_video_encoder(0);
        // Inactive (the C's `active(output)` check, obs-output.c:3161).
        out.output_caption_text1("Hello");
        out.output_caption_text2("Hello", 2.0);
        out.set_active(true);
        out.output_caption_text1("Hello");
        // One node only (the inactive calls dropped).
        let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
        pkt.pts = 1;
        out.send_interleaved_captions(&mut pkt);
        assert_ne!(pkt.data, vec![0x65]);
        // The CC path has no active check — but nothing was queued.
    }

    #[test]
    fn text_gating_timestamps() {
        let mut out = CaptionOutput::new();
        out.attach_video_encoder(0);
        out.set_active(true);
        out.output_caption_text2("Hi", 2.0);

        // frame_timestamp 0: caption_timestamp (0) <= 0 → the head sends,
        // caption_timestamp becomes 0 + 2.0.
        let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
        pkt.pts = 0;
        out.send_interleaved_captions(&mut pkt);
        assert_ne!(pkt.data, vec![0x65]); // injected
        // The queue is now empty — a second packet at the same timestamp
        // injects nothing more (the text path pops one node per call).
        let mut pkt2 = VideoPacket::new(Codec::H264, vec![0x66]);
        pkt2.pts = 0;
        out.send_interleaved_captions(&mut pkt2);
        assert_eq!(pkt2.data, vec![0x66]); // untouched

        // Queue another; at frame_timestamp 1.0 the gate holds again
        // (2.0 > 1.0 would BLOCK — caption_timestamp 2.0 <= 1.0 is false).
        out.output_caption_text2("Again", 1.0);
        let mut pkt3 = VideoPacket::new(Codec::H264, vec![0x67]);
        pkt3.pts = 1;
        pkt3.timebase_num = 1;
        pkt3.timebase_den = 1;
        out.send_interleaved_captions(&mut pkt3);
        assert_eq!(pkt3.data, vec![0x67]); // blocked (2.0 > 1.0)
        // At frame_timestamp 2.0 the gate opens (2.0 <= 2.0).
        let mut pkt4 = VideoPacket::new(Codec::H264, vec![0x68]);
        pkt4.pts = 2;
        out.send_interleaved_captions(&mut pkt4);
        assert_ne!(pkt4.data, vec![0x68]); // injected
    }

    #[test]
    fn cc_gating_strictly_increasing() {
        let mut out = CaptionOutput::new();
        out.attach_video_encoder(0);
        out.output_caption(&Cea708Data {
            data: &[0x00, 0x94, 0x20],
            packets: 1,
            timestamp: 0,
        });
        // frame_timestamp 0: last_caption_timestamp (0) < 0 is FALSE → no
        // injection (the C's strict `<`).
        let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
        pkt.pts = 0;
        out.send_interleaved_captions(&mut pkt);
        assert_eq!(pkt.data, vec![0x65]);
        // frame_timestamp > 0: injects (and drains — the C's while loop).
        let mut pkt2 = VideoPacket::new(Codec::H264, vec![0x66]);
        pkt2.pts = 1;
        out.send_interleaved_captions(&mut pkt2);
        assert_ne!(pkt2.data, vec![0x66]);
        // The queue is drained — a later packet at a higher timestamp
        // injects nothing (the CC branch needs a non-empty queue).
        let mut pkt3 = VideoPacket::new(Codec::H264, vec![0x67]);
        pkt3.pts = 2;
        out.send_interleaved_captions(&mut pkt3);
        assert_eq!(pkt3.data, vec![0x67]);
    }

    #[test]
    fn priority_and_track_guards() {
        let mut out = CaptionOutput::new();
        out.attach_video_encoder(0);
        out.output_caption(&Cea708Data {
            data: &[0x00, 0x94, 0x20],
            packets: 1,
            timestamp: 0,
        });
        // priority > 1: add_caption bails (the queue stays).
        let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
        pkt.pts = 1;
        pkt.priority = 2;
        out.send_interleaved_captions(&mut pkt);
        assert_eq!(pkt.data, vec![0x65]);
        // The queue survived (a normal packet still injects).
        let mut pkt2 = VideoPacket::new(Codec::H264, vec![0x66]);
        pkt2.pts = 2;
        out.send_interleaved_captions(&mut pkt2);
        assert_ne!(pkt2.data, vec![0x66]);

        // Out-of-range track index: no-op (the C would be out of bounds).
        out.output_caption(&Cea708Data {
            data: &[0x00, 0x94, 0x20],
            packets: 1,
            timestamp: 0,
        });
        let mut pkt3 = VideoPacket::new(Codec::H264, vec![0x67]);
        pkt3.track_idx = MAX_OUTPUT_VIDEO_ENCODERS;
        pkt3.pts = 1;
        out.send_interleaved_captions(&mut pkt3);
        assert_eq!(pkt3.data, vec![0x67]);
    }

    #[test]
    fn start_reset_and_stop_cleanup() {
        let mut out = CaptionOutput::new();
        out.attach_video_encoder(0);
        out.set_active(true);
        out.output_caption(&Cea708Data {
            data: &[0x00, 0x94, 0x20],
            packets: 1,
            timestamp: 0,
        });
        out.output_caption_text2("Hi", 2.0);

        // Start: the CC queue + caption_timestamp reset; the text queue
        // survives (the C doesn't touch it).
        out.reset_captions_on_start();
        let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
        pkt.pts = 0; // caption_timestamp is 0 again → the gate opens
        out.send_interleaved_captions(&mut pkt);
        assert_ne!(pkt.data, vec![0x65]); // the text node still there

        // Stop: the pending text nodes are freed.
        out.output_caption_text2("Again", 2.0);
        out.free_pending_text_on_stop();
        let mut pkt2 = VideoPacket::new(Codec::H264, vec![0x66]);
        pkt2.pts = 100;
        out.send_interleaved_captions(&mut pkt2);
        assert_eq!(pkt2.data, vec![0x66]); // nothing left to send
    }

    #[test]
    fn detach_drops_the_track_state() {
        let mut out = CaptionOutput::new();
        out.attach_video_encoder(0);
        out.set_active(true);
        out.output_caption_text2("Hi", 2.0);
        out.detach_video_encoder(0);
        out.attach_video_encoder(0); // a fresh track (the C's create)
        let mut pkt = VideoPacket::new(Codec::H264, vec![0x65]);
        pkt.pts = 1;
        out.send_interleaved_captions(&mut pkt);
        assert_eq!(pkt.data, vec![0x65]); // the old state is gone
    }

    #[test]
    fn frame_timestamp_matches_the_c_expression() {
        // (pts * timebase_num) / timebase_den.
        let mut pkt = VideoPacket::new(Codec::H264, vec![]);
        pkt.pts = 3600;
        pkt.timebase_num = 1;
        pkt.timebase_den = 90_000;
        assert_eq!(frame_timestamp(&pkt), 3600.0 / 90_000.0);
        // timebase_den 0: the C divides as a double (inf).
        pkt.timebase_den = 0;
        assert!(frame_timestamp(&pkt).is_infinite());
        // The int64 multiply wraps (the C's two's-complement behaviour):
        // i64::MAX * 2 wraps to -2; 2^62 * 4 wraps to 0.
        pkt.pts = i64::MAX;
        pkt.timebase_num = 2;
        pkt.timebase_den = 1;
        assert_eq!(frame_timestamp(&pkt), -2.0);
        pkt.pts = 1i64 << 62;
        pkt.timebase_num = 4;
        assert_eq!(frame_timestamp(&pkt), 0.0);
    }
}
