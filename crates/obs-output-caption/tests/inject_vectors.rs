//! The P2-21.2/.3 caption inject conformance replay: the scripts
//! `test/conformance/scripts/caption/{12-inject-avc,13-inject-hevc,
//! 14-inject-text}.script` replayed through the REAL production path of
//! [`obs_output_caption`] (`crates/obs-output-caption`) and compared
//! **byte-for-byte** against the committed C-generated vectors
//! (`test/conformance/vectors/caption/*.expected`) — the done-whens'
//! "CEA-608 bytes equal" + "golden SEI bytes".
//!
//! The vectors are generated from the pinned C toolchain: the caption
//! runner (`test/conformance/gen/caption_runner.c`) drives the real
//! libcaption primitives (eia608_parity_varify, cea708_init/add_cc_data/
//! render, caption_frame_from_text, sei_from_caption_frame, sei_message_*,
//! sei_render) through the `add_caption` composition transcribed
//! line-by-line from `libobs/obs-output.c` (obs-output.c itself cannot
//! link standalone — it is the whole output object, P4-23). This replay
//! drives the port's production code through the same composition:
//!
//! - [`CaptionOutput::attach_video_encoder`] + [`CaptionOutput::
//!   output_caption`] (the `obs_output_caption` entry point — the CC
//!   packets queued as the C's deque items),
//! - [`CaptionOutput::send_interleaved_captions`] with `pts = 1` (the
//!   `send_interleaved` caption gating — `frame_timestamp = 1.0` opens
//!   both gates: `last_caption_timestamp (0) < 1.0` for the CC queue and
//!   `caption_timestamp (0) <= 1.0` for the text queue),
//! - [`CaptionOutput::output_caption_text2`] for the text path (the
//!   `obs_output_output_caption_text2` entry point — the runner models
//!   `caption_text_new`'s truncation, the port's
//!   [`CaptionText::new`] does the same).
//!
//! The runner's auxiliary lines (the cc count, the per-message payload,
//! the raw SEI) are re-derived here from the port's ACTUAL output bytes
//! through the C-ported parsers (`sei_parse` + `Cea708::parse_h264` —
//! both vectorised separately: `08-sei-parse`, `11-encode`) — a
//! round-trip consistency check on top of the direct packet comparison.
//! The AV1 branch has no runner command (its `metadata_obu` lives in
//! `obs-av1.c`, which the caption area does not link); its golden is
//! pinned by the crate's unit tests from the C-vector payload + the
//! nal/15 OBU format (see `docs/tests/obs-output-caption-inject_vectors.md`).

mod common;

use common::{Runner, expected, hex_or_dash, replay_with};
use obs_caption::{
    Cea708, Status,
    mpeg::{Sei, sei_parse},
};
use obs_output_caption::{CaptionOutput, Cea708Data, Codec, VideoPacket};

/// The runner's `inj_drain_cc_data` token contract: every PACKET token is
/// one 3-byte CC packet (the C runner exits(2) otherwise — a script
/// defect; the replay panics the same way).
fn packet(r: &Runner, tok: &str) -> [u8; 3] {
    let p = r.resolve(tok);
    assert_eq!(p.len(), 3, "inject: need 3 bytes at {tok}");
    [p[0], p[1], p[2]]
}

/// Drive the CC-data injection path: attach track 0, queue the packets via
/// the `obs_output_caption` entry point, inject via the gating (pts = 1 →
/// frame_timestamp 1.0 opens the CC gate) and return the packet bytes.
fn inject_cc(out: &mut CaptionOutput, packets: &[[u8; 3]], orig: &[u8], codec: Codec) -> Vec<u8> {
    let mut data = Vec::new();
    for p in packets {
        data.extend_from_slice(p);
    }
    out.attach_video_encoder(0);
    out.output_caption(&Cea708Data {
        data: &data,
        packets: (data.len() / 3) as u32,
        timestamp: 0,
    });
    let mut pkt = VideoPacket::new(codec, orig.to_vec());
    pkt.pts = 1;
    out.send_interleaved_captions(&mut pkt);
    pkt.data
}

/// The derived SEI lines shared by the three commands: parse the rendered
/// SEI (skipping the NAL header byte — `sei_parse` takes the payload after
/// it, as `08-sei-parse` pins) into the message lines, and (cc-data
/// paths) the cea708 parse of the first message's payload into the cc
/// count. Returns `(cc_line_suffix, msg_lines)`; `cc` is `None` for the
/// text path (no cea708 pack).
fn sei_lines(sei: &[u8], with_cc: bool) -> (Option<usize>, Vec<String>) {
    assert!(!sei.is_empty(), "the render is never empty on these paths");
    let mut s = Sei::new(0.0);
    assert_eq!(sei_parse(&mut s, &sei[1..], 0.0), Status::Ok);
    let mut msgs = Vec::new();
    for m in &s.messages {
        msgs.push(format!("msg {} {}", m.msg_type, hex_or_dash(m.data())));
    }
    let cc = if with_cc {
        let payload = s
            .messages
            .first()
            .expect("the cc-data path carries one message");
        let mut c = Cea708::init(0.0);
        c.parse_h264(payload.data());
        Some(c.cc_count() as usize)
    } else {
        None
    };
    (cc, msgs)
}

fn replay_avc(r: &mut Runner, a: &[String]) {
    let orig = r.resolve(&a[1]);
    let packets: Vec<[u8; 3]> = a[2..].iter().map(|t| packet(r, t)).collect();
    let mut out = CaptionOutput::new();
    let data = inject_cc(&mut out, &packets, &orig, Codec::H264);

    // The SEI sits after the original bytes + the 4-byte start code.
    assert!(data.len() > orig.len() + 4, "the injection did not happen");
    let sei = &data[orig.len() + 4..];
    let (cc, msgs) = sei_lines(sei, true);
    let mut o = String::new();
    o.push_str(&format!("avc cc={}\n", cc.expect("cc-data path")));
    for m in &msgs {
        o.push_str(&format!("avc {m}\n"));
    }
    o.push_str(&format!("avc sei {}\n", hex_or_dash(sei)));
    // The runner prints the original bytes and the injection as separate
    // print_hex calls — an empty part prints "-".
    o.push_str(&format!(
        "avc pkt n={} {}{}\n",
        data.len(),
        hex_or_dash(&data[..orig.len()]),
        hex_or_dash(&data[orig.len()..])
    ));
    r.out.push_str(&o);
}

fn replay_hevc(r: &mut Runner, a: &[String]) {
    let orig = r.resolve(&a[1]);
    let packets: Vec<[u8; 3]> = a[2..].iter().map(|t| packet(r, t)).collect();
    let mut out = CaptionOutput::new();
    let data = inject_cc(&mut out, &packets, &orig, Codec::Hevc);

    // The HEVC packet: orig + the 3-byte start code + the 2-byte swapped
    // NAL header + the SEI payload minus the AVC SEI NAL byte — the full
    // render is the leading 0x6 (the C's sei_render NAL byte) prepended.
    assert!(data.len() > orig.len() + 5, "the injection did not happen");
    let mut sei = vec![0x06];
    sei.extend_from_slice(&data[orig.len() + 3 + 2..]);
    let (cc, msgs) = sei_lines(&sei, true);
    let mut o = String::new();
    o.push_str(&format!("hevc cc={}\n", cc.expect("cc-data path")));
    for m in &msgs {
        o.push_str(&format!("hevc {m}\n"));
    }
    o.push_str(&format!("hevc sei {}\n", hex_or_dash(&sei)));
    o.push_str(&format!(
        "hevc pkt n={} {}{}\n",
        data.len(),
        hex_or_dash(&data[..orig.len()]),
        hex_or_dash(&data[orig.len()..])
    ));
    r.out.push_str(&o);
}

fn replay_text(r: &mut Runner, a: &[String]) {
    let orig = r.resolve(&a[1]);
    let text = a[2].clone();
    let mut out = CaptionOutput::new();
    out.attach_video_encoder(0);
    out.set_active(true);
    out.output_caption_text2(&text, 2.0);
    let mut pkt = VideoPacket::new(Codec::H264, orig.to_vec());
    pkt.pts = 1;
    out.send_interleaved_captions(&mut pkt);
    let data = pkt.data;

    assert!(data.len() > orig.len() + 4, "the injection did not happen");
    let sei = &data[orig.len() + 4..];
    let (_, msgs) = sei_lines(sei, false);
    let mut o = String::new();
    o.push_str(&format!("txt nmsg={}\n", msgs.len()));
    for m in &msgs {
        o.push_str(&format!("txt {m}\n"));
    }
    o.push_str(&format!("txt sei {}\n", hex_or_dash(sei)));
    o.push_str(&format!(
        "txt pkt n={} {}{}\n",
        data.len(),
        hex_or_dash(&data[..orig.len()]),
        hex_or_dash(&data[orig.len()..])
    ));
    r.out.push_str(&o);
}

fn command(r: &mut Runner, a: &[String]) {
    match a[0].as_str() {
        "inject_avc" => {
            assert!(a.len() >= 3, "inject_avc: need ORIG + packets");
            replay_avc(r, a);
        }
        "inject_hevc" => {
            assert!(a.len() >= 3, "inject_hevc: need ORIG + packets");
            replay_hevc(r, a);
        }
        "inject_text" => {
            assert!(a.len() >= 3, "inject_text: need ORIG + TEXT");
            replay_text(r, a);
        }
        other => panic!("unknown command {other}"),
    }
}

/// The three replayed scripts, compared byte-for-byte against the
/// committed C-generated vectors.
#[test]
fn vector_12_inject_avc() {
    let out = replay_with("12-inject-avc", command);
    assert_eq!(out, expected("12-inject-avc"));
}

#[test]
fn vector_13_inject_hevc() {
    let out = replay_with("13-inject-hevc", command);
    assert_eq!(out, expected("13-inject-hevc"));
}

#[test]
fn vector_14_inject_text() {
    let out = replay_with("14-inject-text", command);
    assert_eq!(out, expected("14-inject-text"));
}
