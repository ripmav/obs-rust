//! P2-22.3 — the packet path (S-041 §5.1 R08/R10/R11, §6 pseudocode),
//! ported from `libobs/obs-encoder.c`: `send_off_encoder_packet`
//! (obs-encoder.c:1394), `send_packet` (obs-encoder.c:1360),
//! `send_first_video_packet` (obs-encoder.c:1326) and the callback list they
//! drive.
//!
//! This is the *queue* part of the packet path the Phase 2 guide assigns to
//! P2-22 (pure algorithms, fake inputs): the timestamp + fan-out core, the
//! first-keyframe gate with the SEI prefix, the hold-back semantics and the
//! reverse-order callback fan-out. The encoder/output objects that own the
//! real callbacks (the output's `default_encoded_callback`/
//! `interleave_packets`, the raw-frame connections) are P4-22/P4-23; the
//! traces replay here feed the same inputs the `encoutput` vectors do
//! (`emit` through the packet path, `vframe` through the fake video
//! pipeline) and compare the packet-path lines.
//!
//! Deliberately NOT ported here (with the owning surface):
//!
//! - the `encoder_packet_time` lookup/erase (R09) — the frame-timing
//!   metrics; their content is out of S-041 scope (§1.2) and no vector
//!   observes them;
//! - the `success == false` teardown (error log + `full_stop`, R08) —
//!   object-level; [`PacketPathState::send_off_encoder_packet`] reports the
//!   failure to the caller instead (returns `false`);
//! - `audio_pause_check` / `pause_audio` / `unpause_audio` (the audio-side
//!   pause, obs-encoder.c:1771–1835) — the audio buffering path is P4-22
//!   (R07); the video-side pause is complete in [`crate::pause`];
//! - the audio buffering/alignment + paired-encoder gating (R06/R07 —
//!   `enc_flow_sync`'s trace needs those; deferred to P4-22 with reason).

use crate::packet::EncoderPacket;
use crate::pause::PauseData;
use crate::timestamps::{dts_usec, packet_dts_usec, sys_dts_usec};

/// C: `enum obs_encoder_type` — re-exported for convenience.
pub use crate::packet::EncoderType;

/// The callback sink — C: `encoded_callback_t new_packet` + `void *param`
/// (the pair is invoked as `cb->new_packet(cb->param, packet,
/// packet_time)`). The port boxes the closure; `packet_time` (the
/// `encoder_packet_time` metrics, R09) is out of S-041 scope (§1.2), so the
/// sink sees the packet only.
pub type CallbackSink = Box<dyn FnMut(&mut EncoderPacket)>;

/// The fake input for the plugin's `get_sei_data` (R10): `None` = the
/// plugin has no `get_sei_data` (or it returned false / NULL / empty —
/// C: `!get_sei(...) || !sei || !size`, obs-encoder.c:1320–1341);
/// `Some(bytes)` = the result bytes (an empty slice is "no SEI", as in C).
/// The C queries the plugin per first-packet attempt; the scripted fake
/// plugin returns a constant, so the field form is observationally
/// identical in the traces (the real plugin surface lands with P4-22).
pub type SeiSource = Option<Vec<u8>>;

/// C: `struct encoder_callback` (obs-encoder.c) — one registered callback.
pub struct EncoderCallback {
    /// C: `cb->sent_first_packet` — the first-keyframe gate flag (R10);
    /// per-callback (a second output's callback starts with its own gate).
    pub sent_first_packet: bool,
    /// C: `cb->new_packet` (+ `cb->param`).
    sink: CallbackSink,
}

impl core::fmt::Debug for EncoderCallback {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // The sink is an opaque boxed closure (the C's function pointer +
        // param pair); only the gate flag is observable state.
        f.debug_struct("EncoderCallback")
            .field("sent_first_packet", &self.sent_first_packet)
            .field("sink", &"<callback>")
            .finish()
    }
}

/// The packet-path state of an encoder — the pure part of
/// `struct obs_encoder` (obs-internal.h:1240+) that
/// [`PacketPathState::send_off_encoder_packet`] touches (R08/R10/R11).
///
/// The object-only fields (`callbacks_mutex`, `init_mutex`, the media
/// connections, `paired_encoders`, `outputs`, the profiler names, …) are
/// P4-22's; this struct is the trace surface the vectors pin.
#[derive(Debug)]
pub struct PacketPathState {
    /// C: `encoder->callbacks` (a `DARRAY(struct encoder_callback)`,
    /// iterated in **reverse** order — R08).
    pub callbacks: Vec<EncoderCallback>,
    /// C: `encoder->first_received` (R08).
    pub first_received: bool,
    /// C: `encoder->offset_usec` (R08 — the first received packet's
    /// `dts_us`, even when the keyframe gate withholds it).
    pub offset_usec: i64,
    /// C: `encoder->start_ts` (ns — the first accepted frame's timestamp;
    /// set by the frame path R06(c)/R07, fed as fake input in the traces).
    pub start_ts: u64,
    /// C: `encoder->pause` (the `sys_dts_usec` offset, R08).
    pub pause: PauseData,
    /// C: `encoder->encoded_frames` (`unsigned` — R11: the number of video
    /// packets that went through with `received`; incremented after the
    /// callbacks).
    pub encoded_frames: u32,
    /// C: `encoder->info.type` — gates the keyframe/SEI path (video only).
    pub encoder_type: EncoderType,
    /// The fake plugin `get_sei_data` input (see [`SeiSource`]).
    sei: SeiSource,
}

impl PacketPathState {
    /// A fresh packet path for an encoder of `encoder_type`.
    #[must_use]
    pub fn new(encoder_type: EncoderType, sei: SeiSource) -> Self {
        Self {
            callbacks: Vec::new(),
            first_received: false,
            offset_usec: 0,
            start_ts: 0,
            pause: PauseData::default(),
            encoded_frames: 0,
            encoder_type,
            sei,
        }
    }

    /// Registers a callback (C: `obs_encoder_start_internal` pushes the
    /// `(cb, param)` pair onto `encoder->callbacks` — the duplicate check
    /// and the first-callback side effects (pause reset, `cur_pts = 0`, the
    /// raw connection) are object-level, P4-22/R05).
    pub fn add_callback(&mut self, sink: CallbackSink) {
        self.callbacks.push(EncoderCallback {
            sent_first_packet: false,
            sink,
        });
    }

    /// C: `send_off_encoder_packet(struct obs_encoder *encoder, bool
    /// success, bool received, struct encoder_packet *pkt)`
    /// (obs-encoder.c:1394) — the packet path core (R08):
    ///
    /// - `success == false` → the C error-logs and `full_stop`s; the port
    ///   reports the failure (returns `false`) and delivers nothing — the
    ///   teardown is the caller's (P4-22);
    /// - `received == false` (with success) → nothing delivered, no state
    ///   change (R11 hold-back);
    /// - otherwise: the first received packet sets
    ///   `offset_usec = dts_us(pkt)` + `first_received` — *even if the
    ///   first-keyframe gate then withholds it* (R08's note); then
    ///   `dts_usec = start_ts/1000 + dts_us - offset_usec` and
    ///   `sys_dts_usec = dts_usec + pause.ts_offset/1000`; then every
    ///   callback in **reverse registration order**; then, for video
    ///   packets, `encoded_frames` is incremented after the callbacks.
    ///
    /// Returns `false` only for the `success == false` case.
    pub fn send_off_encoder_packet(
        &mut self,
        success: bool,
        received: bool,
        pkt: &mut EncoderPacket,
    ) -> bool {
        if !success {
            // C: blog(LOG_ERROR, "Error encoding with encoder '%s'", ...);
            //    full_stop(encoder); return;
            return false;
        }

        if received {
            if !self.first_received {
                // C: encoder->offset_usec = packet_dts_usec(pkt);
                self.offset_usec = packet_dts_usec(pkt.dts, pkt.timebase_den);
                self.first_received = true;
            }

            // C: pkt->dts_usec = encoder->start_ts / 1000 +
            //    packet_dts_usec(pkt) - encoder->offset_usec;
            pkt.dts_usec = dts_usec(
                self.start_ts,
                packet_dts_usec(pkt.dts, pkt.timebase_den),
                self.offset_usec,
            );

            // C: pthread_mutex_lock(&encoder->pause.mutex);
            //    pkt->sys_dts_usec = pkt->dts_usec;
            //    pkt->sys_dts_usec += encoder->pause.ts_offset / 1000;
            //    pthread_mutex_unlock(&encoder->pause.mutex);
            // (the &mut self scope is the critical section — crate::pause docs)
            pkt.sys_dts_usec = sys_dts_usec(pkt.dts_usec, self.pause.ts_offset);

            // C: the encoder_packet_time lookup/erase for video packets
            //    (R09) — frame-timing metrics, out of S-041 scope (§1.2):
            //    the port carries no timing records, so `packet_time` is
            //    NULL for every callback (the C passes NULL when no record
            //    matches anyway).

            // C: for (size_t i = encoder->callbacks.num; i > 0; i--) —
            //    REVERSE registration order (R08).
            let mut i = self.callbacks.len();
            while i > 0 {
                i -= 1;
                self.send_packet(i, pkt);
            }

            // C: if (pkt->type == OBS_ENCODER_VIDEO) encoder->encoded_frames++;
            if pkt.encoder_type == EncoderType::Video {
                // C: `encoder->encoded_frames++` on a `uint32_t` wraps on
                // overflow; `wrapping_add` matches (debug `+=` would panic).
                self.encoded_frames = self.encoded_frames.wrapping_add(1);
            }
        }

        true
    }

    /// C: `send_packet(struct obs_encoder *encoder, struct encoder_callback
    /// *cb, struct encoder_packet *packet, struct encoder_packet_time
    /// *packet_time)` (obs-encoder.c:1360).
    fn send_packet(&mut self, idx: usize, pkt: &mut EncoderPacket) {
        // C: /* include SEI in first video packet */
        //    if (encoder->info.type == OBS_ENCODER_VIDEO && !cb->sent_first_packet)
        //        send_first_video_packet(encoder, cb, packet, packet_time);
        //    else
        //        cb->new_packet(cb->param, packet, packet_time);
        if self.encoder_type == EncoderType::Video && !self.callbacks[idx].sent_first_packet {
            self.send_first_video_packet(idx, pkt);
        } else {
            self.deliver(idx, pkt);
        }
    }

    /// C: `send_first_video_packet(...)` (obs-encoder.c:1326) — the
    /// first-keyframe gate + SEI prefix (R10):
    ///
    /// - non-keyframes are withheld **for this callback only** (the flag is
    ///   per-callback: `cb->sent_first_packet`);
    /// - with SEI data: the delivered packet's payload is `SEI || original`
    ///   (a temporary copy — the C builds it in a `DARRAY(uint8_t)` and
    ///   frees it after the callback); `size` grows by the SEI length;
    /// - without SEI: the packet is delivered unchanged;
    /// - either way `cb->sent_first_packet = true` after the delivery.
    fn send_first_video_packet(&mut self, idx: usize, pkt: &mut EncoderPacket) {
        // C: /* always wait for first keyframe */ if (!packet->keyframe) return;
        if !pkt.keyframe {
            return;
        }

        // C: get_sei(encoder, &sei, &size) — None/empty result = no SEI.
        // (Owned clone: this runs at most once per callback — the first
        // keyframe — so the copy is off the hot path; the C's DARRAY lives
        // exactly as long as the callback too.)
        let sei = self.sei.clone().unwrap_or_default();

        if sei.is_empty() {
            // C: the no-SEI branch: `cb->new_packet(cb->param, packet,
            // packet_time); cb->sent_first_packet = true; return;`
            self.deliver(idx, pkt);
        } else {
            // C: da_push_back_array(data, sei, size);
            //    da_push_back_array(data, packet->data, packet->size);
            //    first_packet = *packet;
            //    first_packet.data = data.array;
            //    first_packet.size = data.num;
            //    cb->new_packet(cb->param, &first_packet, packet_time);
            //    cb->sent_first_packet = true;
            //    da_free(data);
            let mut buf = Vec::with_capacity(sei.len() + pkt.size);
            buf.extend_from_slice(&sei);
            if pkt.size > 0 && !pkt.data.is_null() {
                // SAFETY: the caller's packet contract — a non-NULL `data`
                // with `size > 0` points at `size` readable bytes (the C's
                // `da_push_back_array(data, packet->data, packet->size)`
                // reads the same range; a NULL/zero-size payload contributes
                // nothing, as in the C's zero-length push).
                buf.extend_from_slice(unsafe { core::slice::from_raw_parts(pkt.data, pkt.size) });
            }
            let mut first_packet = *pkt;
            first_packet.data = buf.as_mut_ptr();
            first_packet.size = buf.len();
            {
                let cb = &mut self.callbacks[idx];
                (cb.sink)(&mut first_packet);
            }
            // C: da_free(data); — `buf` drops here.
        }
        // C: `cb->sent_first_packet = true;` — set in BOTH branches, after
        // the delivery (obs-encoder.c:1340/1352).
        self.callbacks[idx].sent_first_packet = true;
    }

    /// C: `cb->new_packet(cb->param, packet, packet_time)` — the plain
    /// delivery.
    fn deliver(&mut self, idx: usize, pkt: &mut EncoderPacket) {
        let cb = &mut self.callbacks[idx];
        (cb.sink)(pkt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A trace-collecting sink (the fake output plugin's `encoded_packet`).
    fn trace_sink(trace: std::rc::Rc<RefCell<Vec<String>>>) -> CallbackSink {
        Box::new(move |pkt: &mut EncoderPacket| {
            trace.borrow_mut().push(format!(
                "pkt pts={} dts={} usec={} kf={} size={}",
                pkt.pts, pkt.dts, pkt.dts_usec, pkt.keyframe, pkt.size
            ));
        })
    }

    fn video_pkt(pts: i64, dts: i64, kf: bool) -> EncoderPacket {
        EncoderPacket {
            pts,
            dts,
            keyframe: kf,
            encoder_type: EncoderType::Video,
            timebase_num: 1,
            timebase_den: 30,
            size: 3,
            ..EncoderPacket::default()
        }
    }

    /// R08: the first received packet sets offset_usec; dts_usec/sys_dts_usec
    /// follow the formula; video increments encoded_frames after the
    /// callbacks. (The enc_packet_path vector's arithmetic.)
    #[test]
    fn send_off_computes_timestamps_and_counts() {
        let trace = std::rc::Rc::new(RefCell::new(Vec::new()));
        let mut pp = PacketPathState::new(EncoderType::Video, None);
        pp.start_ts = 2_000_000_000;
        pp.add_callback(trace_sink(trace.clone()));

        let mut pkt = video_pkt(6, 4, true);
        // keep the packet contract: a non-NULL payload of `size` bytes.
        let payload = [1u8, 2, 3];
        pkt.data = payload.as_ptr().cast_mut();
        assert!(pp.send_off_encoder_packet(true, true, &mut pkt));
        // first received packet: offset_usec = dts_us = 4*1e6/30 = 133333;
        // dts_usec = 2000000 + 133333 - 133333 = 2000000 (R08).
        assert_eq!(pp.offset_usec, 133_333);
        assert!(pp.first_received);
        assert_eq!(pkt.dts_usec, 2_000_000);
        assert_eq!(pkt.sys_dts_usec, 2_000_000); // ts_offset 0
        assert_eq!(pp.encoded_frames, 1);
        assert_eq!(
            *trace.borrow(),
            vec!["pkt pts=6 dts=4 usec=2000000 kf=true size=3".to_string()]
        );
    }

    /// R11 hold-back: received=false delivers nothing and changes no state.
    #[test]
    fn hold_back_received_false() {
        let trace = std::rc::Rc::new(RefCell::new(Vec::new()));
        let mut pp = PacketPathState::new(EncoderType::Video, None);
        pp.add_callback(trace_sink(trace.clone()));

        let mut pkt = video_pkt(0, 0, true);
        assert!(pp.send_off_encoder_packet(true, false, &mut pkt));
        assert!(trace.borrow().is_empty());
        assert!(!pp.first_received);
        assert_eq!(pp.offset_usec, 0);
        assert_eq!(pp.encoded_frames, 0);
        assert_eq!(pkt.dts_usec, 0); // untouched
    }

    /// R08's note: offset_usec is taken from the first received packet even
    /// when the keyframe gate withholds it (the enc_packet_path vector: the
    /// first two delta frames set offset_usec=0, then the keyframe is
    /// delivered).
    #[test]
    fn offset_usec_set_even_when_gate_withholds() {
        let trace = std::rc::Rc::new(RefCell::new(Vec::new()));
        let mut pp = PacketPathState::new(EncoderType::Video, None);
        pp.add_callback(trace_sink(trace.clone()));

        let mut p0 = video_pkt(0, 0, false);
        let payload = [7u8, 7, 7];
        p0.data = payload.as_ptr().cast_mut();
        pp.send_off_encoder_packet(true, true, &mut p0);
        assert!(pp.first_received);
        assert_eq!(pp.offset_usec, 0);
        assert!(trace.borrow().is_empty()); // withheld (not a keyframe)

        let mut p2 = video_pkt(2, 2, true);
        p2.data = payload.as_ptr().cast_mut();
        pp.send_off_encoder_packet(true, true, &mut p2);
        assert_eq!(p2.dts_usec, 66_666);
        assert_eq!(trace.borrow().len(), 1);
        assert!(pp.callbacks[0].sent_first_packet);
    }

    /// R10: the SEI prefix on the first delivered video packet (the
    /// enc_packet_path vector: `sei=aabb` → size 3+2=5, b0=aa); later
    /// packets unmodified; audio never gated.
    #[test]
    fn sei_prefix_first_video_packet_only() {
        let trace = std::rc::Rc::new(RefCell::new(Vec::new()));
        let mut pp = PacketPathState::new(EncoderType::Video, Some(vec![0xaa, 0xbb]));
        let trace2 = trace.clone();
        pp.add_callback(Box::new(move |pkt: &mut EncoderPacket| {
            // SAFETY: the packet contract — a non-NULL `data` with `size > 0`
            // points at `size` readable bytes (the no-SEI and SEI branches
            // both hand the sink a live payload: the test's buffer / the
            // SEI-prefix Vec).
            let bytes = unsafe { core::slice::from_raw_parts(pkt.data, pkt.size) }.to_vec();
            trace2.borrow_mut().push(format!(
                "pts={} size={} data={:02x?}",
                pkt.pts, pkt.size, bytes
            ));
        }));

        let payload = [0x03u8, 0x03, 0x03];
        let mut kf = video_pkt(2, 2, true);
        kf.data = payload.as_ptr().cast_mut();
        pp.send_off_encoder_packet(true, true, &mut kf);
        assert_eq!(
            *trace.borrow(),
            vec!["pts=2 size=5 data=[aa, bb, 03, 03, 03]".to_string()]
        );

        let mut delta = video_pkt(3, 3, false);
        delta.data = payload.as_ptr().cast_mut();
        pp.send_off_encoder_packet(true, true, &mut delta);
        assert_eq!(trace.borrow()[1], "pts=3 size=3 data=[03, 03, 03]");
    }

    /// R08: callbacks fire in REVERSE registration order (the C iterates
    /// `i = num; i > 0; i--`).
    #[test]
    fn callbacks_fire_in_reverse_order() {
        let order = std::rc::Rc::new(RefCell::new(Vec::new()));
        let mut pp = PacketPathState::new(EncoderType::Audio, None);
        for name in ["first", "second"] {
            let order = order.clone();
            pp.add_callback(Box::new(move |_pkt: &mut EncoderPacket| {
                order.borrow_mut().push(name.to_string());
            }));
        }
        let mut pkt = EncoderPacket {
            encoder_type: EncoderType::Audio,
            timebase_num: 1,
            timebase_den: 48000, // a valid denominator (the C SIGFPEs on 0)
            ..EncoderPacket::default()
        };
        pp.send_off_encoder_packet(true, true, &mut pkt);
        assert_eq!(
            *order.borrow(),
            vec!["second".to_string(), "first".to_string()]
        );
        // audio: no keyframe gate, no encoded_frames count.
        assert_eq!(pp.encoded_frames, 0);
    }

    /// success=false → the port reports the failure, delivers nothing
    /// (the C's full_stop is the caller's — P4-22).
    #[test]
    fn failure_reports_without_delivering() {
        let trace = std::rc::Rc::new(RefCell::new(Vec::new()));
        let mut pp = PacketPathState::new(EncoderType::Video, None);
        pp.add_callback(trace_sink(trace.clone()));
        let mut pkt = video_pkt(0, 0, true);
        assert!(!pp.send_off_encoder_packet(false, false, &mut pkt));
        assert!(trace.borrow().is_empty());
        assert!(!pp.first_received);
    }

    /// The pause offset shifts sys_dts_usec only (R08) — dts_usec itself is
    /// untouched (the pause/resume vector's emit_ts lines).
    #[test]
    fn pause_offset_shifts_sys_dts_only() {
        let mut pp = PacketPathState::new(EncoderType::Video, None);
        pp.start_ts = 1_000_000_000;
        pp.pause.ts_offset = 2_500; // a 2.5 ms pause (fake input)
        let mut pkt = video_pkt(1, 1, true);
        let payload = [9u8];
        pkt.data = payload.as_ptr().cast_mut();
        pp.send_off_encoder_packet(true, true, &mut pkt);
        // first received: offset_usec = dts_us = 33333; dts_usec =
        // 1000000 + 33333 - 33333 = 1000000; sys shifts by 2500/1000.
        assert_eq!(pkt.dts_usec, 1_000_000);
        assert_eq!(pkt.sys_dts_usec, 1_000_002); // + 2500/1000
    }
}
