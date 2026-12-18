//! The P2-22.1 done-when: the **ABI layout test** for `struct
//! encoder_packet` (S-041 §3.3).
//!
//! The C-generated conformance vector
//! `test/conformance/vectors/nal/23-packet-layout.expected` (the nal
//! runner's `layout` command — `gen/nal_runner.c`, `sizeof` + every
//! `offsetof` of `struct encoder_packet`, compiled against the pinned
//! `libobs/obs-encoder.h`) is the oracle: every value the C prints must
//! equal the Rust mirror's `size_of`/`offset_of`. The compile-time
//! assertions in `src/packet.rs` pin the same values at compile time; this
//! test pins them against the C build itself (the two together are the
//! done-when — a layout drift fails here even if the constants were
//! "updated" by hand).
//!
//! Platform note: the vector is LP64 (x86-64 / aarch64 — identical layout:
//! `long`/pointers 8, C enum `int` 4, `bool` 1, no bitfields); the
//! compile-time assertions carry the same LP64 assumption (the
//! `obs-media-io` enums precedent).

use std::mem::{offset_of, size_of};

use obs_encoder_output::packet::EncoderPacket;
use obs_encoder_output::{EncoderType, PacketData};

/// Parse `key=value` pairs off the vector's single `layout ...` line.
fn layout_values() -> Vec<(String, usize)> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test/conformance/vectors/nal/23-packet-layout.expected"
    );
    let text =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("reading the layout vector: {e}"));
    let line = text
        .lines()
        .find(|l| l.starts_with("layout "))
        .expect("the vector must hold the layout line");
    line.split_whitespace()
        .skip(1)
        .map(|kv| {
            let (k, v) = kv.split_once('=').expect("key=value");
            (
                k.to_string(),
                v.parse().unwrap_or_else(|e| panic!("parsing {k}: {e}")),
            )
        })
        .collect()
}

/// The done-when: the Rust mirror matches the C struct field for field.
#[test]
fn encoder_packet_layout_matches_the_c_vector() {
    let v = layout_values();
    let get = |k: &str| {
        v.iter()
            .find(|(name, _)| name == k)
            .unwrap_or_else(|| panic!("the vector has no {k}"))
            .1
    };

    assert_eq!(size_of::<EncoderPacket>(), get("sizeof"), "sizeof");
    assert_eq!(offset_of!(EncoderPacket, data), get("data"), "data");
    assert_eq!(offset_of!(EncoderPacket, size), get("size"), "size");
    assert_eq!(offset_of!(EncoderPacket, pts), get("pts"), "pts");
    assert_eq!(offset_of!(EncoderPacket, dts), get("dts"), "dts");
    assert_eq!(
        offset_of!(EncoderPacket, timebase_num),
        get("timebase_num"),
        "timebase_num"
    );
    assert_eq!(
        offset_of!(EncoderPacket, timebase_den),
        get("timebase_den"),
        "timebase_den"
    );
    // C field `type` (Rust: `encoder_type`).
    assert_eq!(offset_of!(EncoderPacket, encoder_type), get("type"), "type");
    assert_eq!(
        offset_of!(EncoderPacket, keyframe),
        get("keyframe"),
        "keyframe"
    );
    assert_eq!(
        offset_of!(EncoderPacket, dts_usec),
        get("dts_usec"),
        "dts_usec"
    );
    assert_eq!(
        offset_of!(EncoderPacket, sys_dts_usec),
        get("sys_dts_usec"),
        "sys_dts_usec"
    );
    assert_eq!(
        offset_of!(EncoderPacket, priority),
        get("priority"),
        "priority"
    );
    assert_eq!(
        offset_of!(EncoderPacket, drop_priority),
        get("drop_priority"),
        "drop_priority"
    );
    assert_eq!(
        offset_of!(EncoderPacket, track_idx),
        get("track_idx"),
        "track_idx"
    );
    assert_eq!(
        offset_of!(EncoderPacket, encoder),
        get("encoder"),
        "encoder"
    );

    // The enum mirror itself: a C `enum` is `int`-sized, AUDIO=0/VIDEO=1.
    assert_eq!(size_of::<EncoderType>(), 4);
    assert_eq!(EncoderType::Audio as i32, 0);
    assert_eq!(EncoderType::Video as i32, 1);
    // The struct field at the C `type` offset is the enum.
    assert_eq!(
        offset_of!(EncoderPacket, encoder_type) + size_of::<EncoderType>(),
        get("keyframe")
    );
}

/// The refcount block (S-041 §3.3 — "a block with a `long` counter in
/// front"): an `EncoderPacket` whose `data` came from a [`PacketData`]
/// carries the counter exactly `REFS_SIZE` (8 on LP64 — C `sizeof(long)`)
/// bytes before `data`, and the payload is reachable through it. This is
/// the C's `((long *)src->data) - 1` round trip, checked against the live
/// block.
#[test]
fn refcount_sits_in_the_8_bytes_before_data() {
    use obs_encoder_output::packet::{REFS_SIZE, data_refs};

    assert_eq!(REFS_SIZE, 8, "C long is 8 bytes on LP64");

    let d = PacketData::new(&[0xde, 0xad, 0xbe, 0xef]);
    let pkt = EncoderPacket {
        data: d.data_ptr(),
        size: d.len(),
        ..EncoderPacket::default()
    };

    // The counter is the 8 bytes in front of `data` (the C's read).
    // SAFETY: `pkt.data` is the payload of the live block owned by `d`
    // (created above); `data - REFS_SIZE` is the block's counter.
    let counter = unsafe { *(pkt.data.sub(REFS_SIZE) as *const usize) };
    assert_eq!(counter, 1);
    // SAFETY: same block invariant — the module's accessor agrees.
    assert_eq!(unsafe { data_refs(pkt.data) }, 1);

    // And the payload is the bytes after the counter.
    // SAFETY: `pkt.data`/`size` come from the live block (`d`).
    let payload = unsafe { std::slice::from_raw_parts(pkt.data, pkt.size) };
    assert_eq!(payload, &[0xde, 0xad, 0xbe, 0xef]);
}
