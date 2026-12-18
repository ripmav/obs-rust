#![no_main]
//! P2-19.3: differential fuzz of the S-012 §5.4 HEVC helpers — the Rust
//! `obs_video_bitstream::hevc::{keyframe, parse_packet_priority,
//! parse_packet, extract_headers}` vs the pinned C `libobs/obs-hevc.c`
//! (compiled into the harness by `build.rs`, together with
//! `util/array-serializer.c` and the bmem stubs of `c/dstr-shim.c`).
//!
//! Every fuzz input drives all four entry points twice — once over a
//! NAL-alphabet-biased buffer, once over the raw input bytes — and the
//! results must agree exactly:
//!
//! - `obs_hevc_keyframe` (R50) vs `hevc::keyframe` (the first NAL with
//!   `t <= 23` decides; `t >= 16` = IRAP; types 24..=63 skipped).
//! - `obs_parse_hevc_packet_priority` (R52) vs
//!   `hevc::parse_packet_priority` (the source priority comes from the raw
//!   bytes, 0..=9 — the initial-priority-kept cases included).
//! - `obs_parse_hevc_packet` (R53) vs `hevc::parse_packet`: the
//!   length-prefixed bytes, the sticky keyframe flag (Q-6 — the source
//!   flag is driven from the raw bytes too) and the
//!   priority/drop_priority. The C's §3.2 refcount block is freed through
//!   the harness's `bfree` (the Rust API returns the payload `Vec<u8>` —
//!   the §9 divergence).
//! - `obs_extract_hevc_headers` (R54) vs `hevc::extract_headers`: all
//!   three outputs, bytes and sizes.
//!
//! There is no header-record entry point (obs-hevc.h has no
//! `obs_parse_hevc_header` — that is the AVC-only R30–R35 surface), so
//! unlike the `avc` target there are no D-4/D-6 defect paths here.
//!
//! Input bias (the structured pass): each byte maps through `b % 16` →
//! `00` (3/16 — dense start codes)/`01`/`03` (EPB — the scanner is naive,
//! P2-17.2)/`40` (VPS header)/`42` (SPS header)/`44` (PPS header)/`26`
//! (IDR_W_RADL)/`2a` (CRA_NUT)/`02` (TRAIL_R)/`4e` (SEI_PREFIX)/`50`
//! (SEI_SUFFIX)/`a6` (forbidden bit + IDR — HEVC has no Q-2-style
//! priority boost, the `& 0x7f` mask drops it)/passthrough (2/16 —
//! arbitrary bytes). The raw pass adds the unrestricted alphabet on top.
//!
//! Runs: `cargo fuzz run hevc` (needs `cargo-fuzz`; the fuzz crate is
//! standalone — excluded from the workspace).

use std::slice;

use libfuzzer_sys::fuzz_target;
use obs_video_bitstream::hevc::{extract_headers, keyframe, parse_packet, parse_packet_priority};

/// `struct encoder_packet` (spec S-012 §3.1) — the 64-bit layout the C
/// ABI uses on x86-64/aarch64 (the `sizeof = 88` the conformance runner's
/// `layout` command prints). Only `data`, `size`, `keyframe`, `priority`
/// and `drop_priority` are touched by the component under test; the other
/// fields ride along so the struct copy (`*hevc_packet = *src`) is exact.
#[repr(C)]
#[derive(Clone, Copy)]
struct EncoderPacket {
    data: *const u8,
    size: usize,
    pts: i64,
    dts: i64,
    timebase_num: i32,
    timebase_den: i32,
    r#type: i32,
    keyframe: bool,
    dts_usec: i64,
    sys_dts_usec: i64,
    priority: i32,
    drop_priority: i32,
    track_idx: usize,
    encoder: *const u8,
}

// The §3.1 offsets/size — a layout drift fails the build instead of
// silently corrupting the differential comparison. (64-bit hosts only;
// a 32-bit build would fail these asserts and must re-derive §3.1.)
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<EncoderPacket>() == 88);
    assert!(offset_of!(EncoderPacket, data) == 0);
    assert!(offset_of!(EncoderPacket, size) == 8);
    assert!(offset_of!(EncoderPacket, pts) == 16);
    assert!(offset_of!(EncoderPacket, dts) == 24);
    assert!(offset_of!(EncoderPacket, timebase_num) == 32);
    assert!(offset_of!(EncoderPacket, timebase_den) == 36);
    assert!(offset_of!(EncoderPacket, r#type) == 40);
    assert!(offset_of!(EncoderPacket, keyframe) == 44);
    assert!(offset_of!(EncoderPacket, dts_usec) == 48);
    assert!(offset_of!(EncoderPacket, sys_dts_usec) == 56);
    assert!(offset_of!(EncoderPacket, priority) == 64);
    assert!(offset_of!(EncoderPacket, drop_priority) == 68);
    assert!(offset_of!(EncoderPacket, track_idx) == 72);
    assert!(offset_of!(EncoderPacket, encoder) == 80);
};

unsafe extern "C" {
    fn obs_hevc_keyframe(data: *const u8, size: usize) -> bool;
    fn obs_parse_hevc_packet_priority(packet: *const EncoderPacket) -> i32;
    fn obs_parse_hevc_packet(out: *mut EncoderPacket, src: *const EncoderPacket);
    fn obs_extract_hevc_headers(
        packet: *const u8,
        size: usize,
        new_packet_data: *mut *mut u8,
        new_packet_size: *mut usize,
        header_data: *mut *mut u8,
        header_size: *mut usize,
        sei_data: *mut *mut u8,
        sei_size: *mut usize,
    );
    /// The `c/dstr-shim.c` `bfree` (the allocator stubs the C side uses).
    fn bfree(ptr: *mut u8);
}

fn packet(data: *const u8, size: usize, priority: i32, keyframe: bool) -> EncoderPacket {
    EncoderPacket {
        data,
        size,
        pts: 0,
        dts: 0,
        timebase_num: 0,
        timebase_den: 0,
        r#type: 0,
        keyframe,
        dts_usec: 0,
        sys_dts_usec: 0,
        priority,
        drop_priority: 0,
        track_idx: 0,
        encoder: std::ptr::null(),
    }
}

/// The C output slice for `(ptr, n)` — an empty output is `&[]` (the C
/// leaves NULL with size 0; `bfree(NULL)` is legal).
fn c_slice<'a>(ptr: *const u8, n: usize) -> &'a [u8] {
    if n == 0 {
        &[]
    } else {
        // SAFETY: the C allocated `ptr` with the harness `bmalloc` (the
        // dstr-shim `malloc`) and wrote `n` bytes into it; `ptr` stays
        // live and in bounds for the whole comparison (the caller frees
        // it after this function returns).
        unsafe { slice::from_raw_parts(ptr, n) }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn check(data: &[u8], input: &[u8]) {
    let n = data.len();
    // The packet fields the C reads (the conformance runner drives them
    // from the script arguments; here from the raw bytes).
    let priority = input.first().map_or(0, |&b| i32::from(b) % 10);
    let keyframe_src = input.get(1).is_some_and(|&b| b & 1 != 0);

    // The C reference must not see a *dangling* pointer for the empty
    // input (the `nal_startcode` precedent: the word scan's `end - 3` /
    // `end - 6` pointer arithmetic underflows to a huge value when the
    // pointer is numerically below 3). The empty case gets a static byte;
    // the Rust side still runs on the empty slice (R80).
    static EMPTY: [u8; 1] = [0; 1];
    let ptr: *const u8 = if data.is_empty() {
        EMPTY.as_ptr()
    } else {
        data.as_ptr()
    };
    let err = || format!("data={}", hex(data));

    // --- R50: keyframe ---
    // SAFETY: `ptr` is the live buffer (or the static for the empty
    // case) and `n` its length; `obs_hevc_keyframe` reads only within
    // `[data, data + size)` (its iteration never reads past `end`; the
    // empty range performs no reads at all).
    let c_kf = unsafe { obs_hevc_keyframe(ptr, n) };
    assert_eq!(keyframe(data), c_kf, "keyframe mismatch: {}", err());

    // --- R52: priority ---
    let src = packet(ptr, n, priority, keyframe_src);
    // SAFETY: `src` is a live local with the §3.1 layout; the C reads
    // `src->data`/`src->size` (in bounds, as above) and the scalar
    // fields; it does not modify the packet.
    let c_pri = unsafe { obs_parse_hevc_packet_priority(&src) };
    assert_eq!(
        parse_packet_priority(data, priority),
        c_pri,
        "priority mismatch: {}",
        err()
    );

    // --- R53: packet conversion ---
    unsafe {
        let mut out = packet(std::ptr::null(), 0, 0, false);
        // SAFETY: `out`/`src` are live locals with the §3.1 layout; the
        // C writes `*out` (a fresh bmalloc allocation for `out.data`,
        // prefixed by the 8-byte refcount of §3.2) and reads only within
        // `src->data`/`src->size` (in bounds).
        obs_parse_hevc_packet(&mut out, &src);
        let r = parse_packet(data, keyframe_src, priority);
        assert_eq!(r.data.len(), out.size, "packet size mismatch: {}", err());
        assert_eq!(
            r.data,
            c_slice(out.data, out.size),
            "packet data mismatch: {}",
            err()
        );
        assert_eq!(r.keyframe, out.keyframe, "packet keyframe: {}", err());
        assert_eq!(r.priority, out.priority, "packet priority: {}", err());
        assert_eq!(
            r.drop_priority, out.drop_priority,
            "packet drop_priority: {}",
            err()
        );
        // The §3.2 block: `out.data = block + sizeof(long)`; free the
        // block through the same allocator that made it (the runner does
        // `bfree((long *)out.data - 1)`). `serialize_hevc_data` writes
        // the 8-byte refcount unconditionally, so the block always
        // exists — every arm frees it.
        bfree(out.data.cast_mut().sub(8));
    }

    // --- R54: header extraction ---
    unsafe {
        let mut np: *mut u8 = std::ptr::null_mut();
        let mut ns = 0;
        let mut hp: *mut u8 = std::ptr::null_mut();
        let mut hs = 0;
        let mut sp: *mut u8 = std::ptr::null_mut();
        let mut ss = 0;
        // SAFETY: the six output locals are live; the C writes all six
        // (`da_init` assigns even for the empty outputs — NULL/0) and
        // reads only within `[packet, packet + size)` (in bounds).
        obs_extract_hevc_headers(ptr, n, &mut np, &mut ns, &mut hp, &mut hs, &mut sp, &mut ss);
        let r = extract_headers(data);
        assert_eq!(r.new, c_slice(np, ns), "extract new: {}", err());
        assert_eq!(r.header, c_slice(hp, hs), "extract header: {}", err());
        assert_eq!(r.sei, c_slice(sp, ss), "extract sei: {}", err());
        // Free every block the C allocated (bfree(NULL) is legal for the
        // empty outputs — da_init leaves them NULL with size 0).
        bfree(np);
        bfree(hp);
        bfree(sp);
    }
}

fuzz_target!(|input: &[u8]| {
    // The structured pass: the NAL-alphabet bias (see the module docs).
    let biased: Vec<u8> = input
        .iter()
        .map(|&b| match b % 16 {
            0 | 1 | 13 => 0x00,
            2 => 0x01,
            3 => 0x03,
            4 => 0x40, // VPS header (t = 32)
            5 => 0x42, // SPS header (t = 33)
            6 => 0x44, // PPS header (t = 34)
            7 => 0x26, // IDR_W_RADL (t = 19)
            8 => 0x2a, // CRA_NUT (t = 21)
            9 => 0x02, // TRAIL_R (t = 1)
            10 => 0x4e, // SEI_PREFIX (t = 39)
            11 => 0x50, // SEI_SUFFIX (t = 40)
            12 => 0xa6, // forbidden bit + IDR (t = 19; no Q-2 boost)
            _ => b, // raw passthrough (2/16: arbitrary bytes)
        })
        .collect();
    check(&biased, input);
    // The raw pass: the input bytes as-is (arbitrary NAL types/lengths).
    check(input, input);
});