#![no_main]
//! P2-20.3: differential fuzz of the S-012 §5.5 AV1 helpers — the Rust
//! `obs_video_bitstream::av1::{keyframe, extract_headers, metadata_obu,
//! metadata_obu_itu_t35}` vs the pinned C `libobs/obs-av1.c` (compiled
//! into the harness by `build.rs`, with the bmem stubs of `c/dstr-shim.c`
//! and the conformance suite's `obsconfig.h` stand-in for `obs.h`).
//!
//! Unlike the AVC/HEVC targets, the C reference has **defect paths that
//! read out of bounds** (D-1: an OBU extent past the end — the extract
//! `da_push_back_array` copies beyond the buffer, and the `size - start`
//! underflow when the extension byte is missing reads the whole address
//! space; D-2: the keyframe read of a missing payload byte) and
//! **undefined behaviour** (D-3: the LEB128 groups 5..8 shift an `int`).
//! Calling the C on such an input would crash the harness (ASan) — so
//! every input is first run through [`c_defined`], a port of the
//! conformance runner's safe-model walk ([`gen/nal_runner.c` `m_*`]) that
//! flags exactly those conditions:
//!
//! - the C comparison (keyframe + extract) runs **only** when the walk
//!   finds no D-1/D-2/D-3 condition anywhere in the input — then every C
//!   entry point reads in bounds and computes defined values, and the
//!   results must agree exactly (the conformance runner cross-checks the
//!   same model against the C on every non-defect vector line);
//! - on a flagged input the Rust side still runs (bounds-checked by
//!   construction — the panic-free domain is the point) and the defect
//!   behaviour stays pinned by the C-generated vector `17-defects-av1`
//!   (the runner's safe-model output = the required behaviour = what the
//!   port computes).
//!
//! [`metadata_obu`] / [`metadata_obu_itu_t35`] (R73) have no defect path
//! (pure construction — the C `bzalloc`s and writes every byte), so they
//! are compared on **every** input.
//!
//! Every fuzz input drives the entry points twice — once over an
//! OBU-alphabet-biased buffer, once over the raw input bytes:
//!
//! - `obs_av1_keyframe` (R71) vs `av1::keyframe` (the first
//!   FRAME(6)/FRAME_HEADER(3) OBU with a non-zero size decides via its
//!   first payload byte).
//! - `obs_extract_av1_headers` (R72) vs `av1::extract_headers`: both
//!   outputs, bytes and sizes. The C's DARRAY blocks are freed through
//!   the harness's `bfree` (the Rust API returns the payload `Vec<u8>`
//!   — the §9 divergence).
//! - `metadata_obu` / `metadata_obu_itu_t35` (R73) vs the port: the
//!   built OBU bytes + sizes; the C's `bzalloc` block is freed through
//!   `bfree` in every arm.
//!
//! The R70 core (`parse_obu_header`/`leb128`) is file-local in the C
//! (the runner reaches the statics by `#include`-ing `obs-av1.c`), so it
//! is not differentially fuzzed here — vectors `12`/`17` + the unit tests
//! pin it.
//!
//! Input bias (the structured pass): each byte maps through `b % 16` →
//! `00` (3/16 — zero size bytes / type-0 OBUs)/`12` (TD header)/`0a`
//! (sequence header)/`32` (FRAME header)/`1a` (FRAME_HEADER header)/`2a`
//! (METADATA header)/`22` (TILE_GROUP)/`7a` (PADDING)/`0e` (extension +
//! has-size)/`36` (extension + has-size FRAME)/`01`/`05` (small size
//! bytes)/passthrough (2/16 — arbitrary bytes). The raw pass adds the
//! unrestricted alphabet on top.
//!
//! Runs: `cargo fuzz run av1` (needs `cargo-fuzz`; the fuzz crate is
//! standalone — excluded from the workspace).

use std::slice;

use libfuzzer_sys::fuzz_target;
use obs_video_bitstream::av1::{
    extract_headers, keyframe, metadata_obu as rust_metadata_obu,
    metadata_obu_itu_t35 as rust_metadata_obu_itu_t35,
};

unsafe extern "C" {
    fn obs_av1_keyframe(data: *const u8, size: usize) -> bool;
    fn obs_extract_av1_headers(
        packet: *const u8,
        size: usize,
        new_packet_data: *mut *mut u8,
        new_packet_size: *mut usize,
        header_data: *mut *mut u8,
        header_size: *mut usize,
    );
    fn metadata_obu(
        source_buffer: *const u8,
        source_bufsize: usize,
        out_buffer: *mut *mut u8,
        outbuf_size: *mut usize,
        metadata_type: u8,
    );
    fn metadata_obu_itu_t35(
        itut_t35_buffer: *const u8,
        itut_bufsize: usize,
        out_buffer: *mut *mut u8,
        outbuf_size: *mut usize,
    );
    /// The `c/dstr-shim.c` `bfree` (the allocator stubs the C side uses).
    fn bfree(ptr: *mut u8);
}

/// The C output slice for `(ptr, n)` — an empty output is `&[]` (the C
/// leaves NULL with size 0 — `da_init`/`bzalloc` never produce a NULL
/// with a non-zero size; `bfree(NULL)` is legal).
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

/// The safe-model walk over the input (a port of the conformance runner's
/// `m_extract` walk + the `m_obu`/`m_keyframe` defect flags): `true` when
/// every C entry point reads in bounds and computes defined values on
/// this input (no D-1/D-2/D-3 anywhere).
///
/// The defect conditions mirror the runner's model exactly:
///
/// - **D-1 (underflow)**: the has-size flag with `start > avail` — the C
///   computes the LEB128 window `size - start` with unsigned wrap-around
///   and reads the whole address space.
/// - **D-3**: a LEB128 group whose payload overflows the C's `int`
///   shift — group 5..=8 with a non-zero payload, or group 5 with a
///   payload above 7 (the runner's `*ub` conditions).
/// - **D-2**: FRAME/FRAME_HEADER with a non-zero size whose first payload
///   byte is not present (`pos + start >= n`) — the C's keyframe read.
/// - **D-1 (extent)**: the OBU extent `start + size` past the end of the
///   data — the C's extract `da_push_back_array` copies beyond the
///   buffer.
fn c_defined(data: &[u8]) -> bool {
    let n = data.len();
    let mut pos = 0usize;
    while pos < n {
        let avail = n - pos;
        let b0 = data[pos];
        let obu_type = (b0 >> 3) & 15;
        let ext = (b0 >> 2) & 1;
        let has_size = (b0 >> 1) & 1 != 0;
        let hdr_len = 1 + usize::from(ext);
        // D-1 (underflow): the reference would compute `avail - hdr_len`
        // with unsigned wrap-around here.
        if has_size && hdr_len > avail {
            return false;
        }
        // The LEB128 size — the same window the safe model reads (the
        // production parser clamps it identically; the D-3 flags are the
        // runner's model's, on the consumed bytes).
        let mut value = 0u64;
        let mut len = 0usize;
        if has_size {
            for (i, &b) in data[pos + hdr_len..].iter().take(8).enumerate() {
                len += 1;
                if (i == 4 && (b & 0x7f) > 7) || (i >= 5 && (b & 0x7f) != 0) {
                    return false; // D-3: the C's int shift is UB here.
                }
                value |= (u64::from(b) & 0x7f) << (i * 7);
                if b & 0x80 == 0 {
                    break;
                }
            }
        }
        let start = hdr_len + len;
        let size = if has_size {
            value
        } else {
            // Q-7: no size field — the OBU is the rest minus the header.
            (avail - 1) as u64
        };
        // D-2: the deciding OBU's first payload byte is not present.
        if size != 0 && (obu_type == 6 || obu_type == 3) && start >= avail {
            return false;
        }
        // D-1 (extent): the chunk reaches past the end (u128 — the size
        // can be up to 2^56 - 1).
        let extent = (start as u128) + u128::from(size);
        if extent > avail as u128 {
            return false;
        }
        // The clean walk advances exactly like both C walks (the extent
        // is in bounds, so the clamped and unclamped steps agree).
        pos += extent as usize;
    }
    true
}

fn check(data: &[u8], input: &[u8]) {
    let n = data.len();
    // The metadata type the C side gets (the conformance runner drives it
    // from the script argument; here from the raw bytes).
    let metadata_type = input.first().copied().unwrap_or(0);

    // The C reference must not see a *dangling* pointer for the empty
    // input (the `nal_startcode`/`hevc` precedent: the harness gives the
    // empty case a static byte). The Rust side still runs on the empty
    // slice (R80).
    static EMPTY: [u8; 1] = [0; 1];
    let ptr: *const u8 = if data.is_empty() {
        EMPTY.as_ptr()
    } else {
        data.as_ptr()
    };
    let err = || format!("data={}", hex(data));

    // --- R71/R72: keyframe + extract (only when the C is defined) ---
    // The Rust side runs on every input (bounds-checked by construction —
    // the defect domain is pinned by vector `17-defects-av1`).
    let r_kf = keyframe(data);
    let r_ex = extract_headers(data);
    if c_defined(data) {
        // SAFETY: `ptr` is the live buffer (or the static for the empty
        // case) and `n` its length. `c_defined` guarantees every OBU
        // extent is in bounds, so `obs_av1_keyframe` reads only its
        // deciding payload byte within `[data, data + size)` (the walk
        // steps stay in bounds) and `obs_extract_av1_headers` copies only
        // in-bounds chunks; both write their outputs through the out
        // parameters only.
        let c_kf = unsafe { obs_av1_keyframe(ptr, n) };
        assert_eq!(r_kf, c_kf, "keyframe mismatch: {}", err());

        unsafe {
            let mut np: *mut u8 = std::ptr::null_mut();
            let mut ns = 0;
            let mut hp: *mut u8 = std::ptr::null_mut();
            let mut hs = 0;
            // SAFETY: the four output locals are live; the C writes all
            // four (`da_init` assigns even for the empty outputs —
            // NULL/0) and reads only within `[packet, packet + size)`
            // (in bounds, as above).
            obs_extract_av1_headers(ptr, n, &mut np, &mut ns, &mut hp, &mut hs);
            assert_eq!(r_ex.new, c_slice(np, ns), "extract new: {}", err());
            assert_eq!(r_ex.header, c_slice(hp, hs), "extract header: {}", err());
            // Free every block the C allocated (bfree(NULL) is legal for
            // the empty outputs — da_init leaves them NULL with size 0).
            bfree(np);
            bfree(hp);
        }
    }

    // --- R73: metadata OBU builders (no defect path — every input) ---
    unsafe {
        let mut ob: *mut u8 = std::ptr::null_mut();
        let mut os = 0;
        // SAFETY: `ob`/`os` are live; the C `bzalloc`s the block into `ob`
        // and writes every byte (header + size + type + payload +
        // trailing bits); it reads only within
        // `[source_buffer, source_buffer + source_bufsize)` (the live
        // input).
        metadata_obu(ptr, n, &mut ob, &mut os, metadata_type);
        let r = rust_metadata_obu(data, metadata_type);
        assert_eq!(r.len(), os, "metadata_obu size: {}", err());
        assert_eq!(r, c_slice(ob, os), "metadata_obu data: {}", err());
        // The block always exists (bzalloc of a non-zero size) — free it
        // in this arm.
        bfree(ob);
    }
    unsafe {
        let mut ob: *mut u8 = std::ptr::null_mut();
        let mut os = 0;
        // SAFETY: as above — `metadata_obu_itu_t35` is the C's wrapper
        // over `metadata_obu` with type 4.
        metadata_obu_itu_t35(ptr, n, &mut ob, &mut os);
        let r = rust_metadata_obu_itu_t35(data);
        assert_eq!(r.len(), os, "metadata_obu_itu_t35 size: {}", err());
        assert_eq!(r, c_slice(ob, os), "metadata_obu_itu_t35 data: {}", err());
        bfree(ob);
    }
}

fuzz_target!(|input: &[u8]| {
    // The structured pass: the OBU-alphabet bias (see the module docs).
    let biased: Vec<u8> = input
        .iter()
        .map(|&b| match b % 16 {
            0 | 1 | 13 => 0x00, // zero size byte / type-0 OBU
            2 => 0x12,          // TD header (type 2, has-size)
            3 => 0x0a,          // sequence header (type 1, has-size)
            4 => 0x32,          // FRAME header (type 6, has-size)
            5 => 0x1a,          // FRAME_HEADER header (type 3, has-size)
            6 => 0x2a,          // METADATA header (type 5, has-size)
            7 => 0x22,          // TILE_GROUP header (type 4, has-size)
            8 => 0x7a,          // PADDING header (type 15, has-size)
            9 => 0x0e,          // extension + has-size (type 1)
            10 => 0x36,         // extension + has-size (type 6)
            11 => 0x01,         // small size byte
            12 => 0x05,         // small size byte
            _ => b,             // raw passthrough (2/16: arbitrary bytes)
        })
        .collect();
    check(&biased, input);
    // The raw pass: the input bytes as-is (arbitrary OBU types/sizes;
    // the c_defined gate keeps the comparison honest on the defect
    // domain).
    check(input, input);
});