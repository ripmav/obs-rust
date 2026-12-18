#![no_main]
//! P2-18.4: differential fuzz of the S-012 §5.3 AVC helpers — the Rust
//! `obs_video_bitstream::avc::{keyframe, parse_packet_priority,
//! parse_packet, parse_header_detail, extract_headers}` vs the pinned C
//! `libobs/obs-avc.c` (compiled into the harness by `build.rs`, together
//! with `util/array-serializer.c` + `util/bitstream.c` and the bmem stubs
//! of `c/dstr-shim.c`).
//!
//! Every fuzz input drives all five entry points twice — once over a
//! NAL-alphabet-biased buffer, once over the raw input bytes — and the
//! results must agree exactly:
//!
//! - `obs_avc_keyframe` (R10) vs `avc::keyframe`.
//! - `obs_parse_avc_packet_priority` (R20/R21) vs
//!   `avc::parse_packet_priority` (the source priority comes from the raw
//!   bytes, 0..=9 — the initial-priority-kept cases included).
//! - `obs_parse_avc_packet` (R22) vs `avc::parse_packet`: the AVCC bytes,
//!   the sticky keyframe flag (Q-6 — the source flag is driven from the
//!   raw bytes too) and the priority/drop_priority. The C's §3.2 refcount
//!   block is freed through the harness's `bfree` (the Rust API returns
//!   the payload `Vec<u8>` — the §9 divergence).
//! - `obs_parse_avc_header` (R30–R35) vs `avc::parse_header_detail`: the
//!   record bytes, except on the two defect paths the detail API flags —
//!   D-4 (the high-profile `ue()` on 31+ zero bits: the C evaluates
//!   `1 << 31`/`1 << 32`, UB — the port pins the x86-64/aarch64 hardware
//!   result; here only the output *length* is compared) and D-6 (an SPS/PPS
//!   over 65535 bytes: the C writes a truncated-length corrupt record, the
//!   port returns `None` per R35 — the C's corrupt output is not compared).
//! - `obs_extract_avc_headers` (R40) vs `avc::extract_headers`: all three
//!   outputs, bytes and sizes.
//!
//! Input bias (the structured pass): each byte maps through `b % 16` →
//! `00` (3/16 — dense start codes)/`01`/`03` (EPB)/`67` (SPS header)/`48`
//! (PPS header)/`65` (IDR)/`41` (slice)/`06` (SEI)/`09` (AUD)/`e1`
//! (forbidden bit, Q-2)/`64` (high profile_idc 100)/`1e` (SPS payload)/
//! passthrough (1/8 — arbitrary bytes, e.g. profile 110 `6e`). The raw
//! pass adds the unrestricted alphabet on top.
//!
//! Runs: `cargo fuzz run avc` (needs `cargo-fuzz`; the fuzz crate is
//! standalone — excluded from the workspace).

use std::slice;

use libfuzzer_sys::fuzz_target;
use obs_video_bitstream::avc::{
    extract_headers, keyframe, parse_header_detail, parse_packet, parse_packet_priority,
};

/// `struct encoder_packet` (spec S-012 §3.1) — the 64-bit layout the C
/// ABI uses on x86-64/aarch64 (the `sizeof = 88` the conformance runner's
/// `layout` command prints). Only `data`, `size`, `keyframe`, `priority`
/// and `drop_priority` are touched by the component under test; the other
/// fields ride along so the struct copy (`*avc_packet = *src`) is exact.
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
    fn obs_avc_keyframe(data: *const u8, size: usize) -> bool;
    fn obs_parse_avc_packet_priority(packet: *const EncoderPacket) -> i32;
    fn obs_parse_avc_packet(out: *mut EncoderPacket, src: *const EncoderPacket);
    fn obs_parse_avc_header(header: *mut *mut u8, data: *const u8, size: usize) -> usize;
    fn obs_extract_avc_headers(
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

    // --- R10: keyframe ---
    // SAFETY: `ptr` is the live buffer (or the static for the empty
    // case) and `n` its length; `obs_avc_keyframe` reads only within
    // `[data, data + size)` (its iteration never reads past `end`; the
    // empty range performs no reads at all).
    let c_kf = unsafe { obs_avc_keyframe(ptr, n) };
    assert_eq!(keyframe(data), c_kf, "keyframe mismatch: {}", err());

    // --- R20/R21: priority ---
    let src = packet(ptr, n, priority, keyframe_src);
    // SAFETY: `src` is a live local with the §3.1 layout; the C reads
    // `src->data`/`src->size` (in bounds, as above) and the scalar
    // fields; it does not modify the packet.
    let c_pri = unsafe { obs_parse_avc_packet_priority(&src) };
    assert_eq!(
        parse_packet_priority(data, priority),
        c_pri,
        "priority mismatch: {}",
        err()
    );

    // --- R22: packet conversion ---
    unsafe {
        let mut out = packet(std::ptr::null(), 0, 0, false);
        // SAFETY: `out`/`src` are live locals with the §3.1 layout; the
        // C writes `*out` (a fresh bmalloc allocation for `out.data`,
        // prefixed by the 8-byte refcount of §3.2) and reads only within
        // `src->data`/`src->size` (in bounds).
        obs_parse_avc_packet(&mut out, &src);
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
        // `bfree((long *)out.data - 1)`).
        bfree(out.data.cast_mut().sub(8));
    }

    // --- R30-R35: header record ---
    unsafe {
        let mut h: *mut u8 = std::ptr::null_mut();
        // SAFETY: `h` is a live local; the C writes `*h` only on the
        // success paths (a bmalloc/bmemdup allocation) and reads only
        // within `[data, data + size)` (in bounds, as above).
        let c_ret = obs_parse_avc_header(&mut h, ptr, n);
        let detail = parse_header_detail(data);
        match (detail.record, detail.d4_ub, detail.d6_oversize) {
            (Some(rec), d4, false) => {
                // The record length never depends on the D-4 field
                // values (the four extra bytes are fixed-width).
                assert_ne!(c_ret, 0, "header ret=0 vs Some: {}", err());
                assert_eq!(rec.len(), c_ret, "header length: {}", err());
                if !d4 {
                    // SAFETY: the C allocated `h` with `bmalloc`/`bmemdup`
                    // and wrote `c_ret` bytes into it (the return value
                    // is the record length); live and in bounds here.
                    assert_eq!(
                        slice::from_raw_parts(h, c_ret),
                        rec.as_slice(),
                        "header data: {}",
                        err()
                    );
                }
                bfree(h);
            }
            (None, _, false) => {
                assert_eq!(c_ret, 0, "header ret vs None: {}", err());
                assert!(h.is_null(), "header set on failure: {}", err());
            }
            (None, _, true) => {
                // D-6: an SPS/PPS over 65535 bytes — the C writes the
                // truncated-length corrupt record (R35's defect); the
                // port returns None (the spec's required behaviour). Only
                // the port's side is pinned here; the C's corrupt output
                // is not compared — but the C still returns a bmalloced
                // record block through `*header`, so free it.
                bfree(h);
            }
            (Some(_), _, true) => unreachable!("the detail API never pairs Some with d6"),
        }
    }

    // --- R40: header extraction ---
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
        obs_extract_avc_headers(ptr, n, &mut np, &mut ns, &mut hp, &mut hs, &mut sp, &mut ss);
        let r = extract_headers(data);
        assert_eq!(r.new, c_slice(np, ns), "extract new: {}", err());
        assert_eq!(r.header, c_slice(hp, hs), "extract header: {}", err());
        assert_eq!(r.sei, c_slice(sp, ss), "extract sei: {}", err());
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
            4 => 0x67, // SPS header (type 7, nal_ref_idc 3)
            5 => 0x48, // PPS header (type 8)
            6 => 0x65, // IDR (type 5)
            7 => 0x41, // non-IDR slice (type 1)
            8 => 0x06, // SEI (type 6)
            9 => 0x09, // AUD (type 9)
            10 => 0xe1, // forbidden bit set (Q-2: priority 7)
            11 => 0x64, // high profile_idc = 100
            12 => 0x1e, // SPS payload byte (profile/constraints/level region)
            _ => b, // raw passthrough (1/8: arbitrary bytes)
        })
        .collect();
    check(&biased, input);
    // The raw pass: the input bytes as-is (arbitrary profiles/lengths;
    // the D-4/D-6 bookkeeping keeps the comparison honest).
    check(input, input);
});