//! Pixel-format converters (P2-04.1 / P2-04.2 / P2-04.3).
//!
//! Ported from the pinned OBS 33.0.1 checkout:
//! `libobs/media-io/format-conversion.c` + `format-conversion.h`
//! (spec S-013 §5.4 R30–R36, §5.5 R37–R40, §8 D-2/Q-1/Q-3/Q-4/Q-5).
//!
//! Ported surface — the six pure converters:
//!
//! - packed UYVX → planar: [`compress_uyvx_to_i420`] (R30–R33),
//!   [`compress_uyvx_to_nv12`] (R30–R34), [`convert_uyvx_to_i444`]
//!   (R30, R31, R35);
//! - planar → packed 32-bit: [`decompress_420`] (R37),
//!   [`decompress_nv12`] (R38), [`decompress_422`] (R39, lead/trail).
//!
//! The C reference is **SSE-only** (`sse-intrin.h`, no scalar path). P2-04.1/.2
//! ported the per-pixel *logic*; P2-04.3 (D-40 option b) restructures the hot
//! loops into **4-pixel-group SIMD** form on the admitted `wide` crate
//! (ADR 0005 admitted-deps log): one `u8x16` per 16-byte group, byte
//! `shuffle_zeroing` for the UYVX demux / UV interleave (pshufb on SSSE3+,
//! `vqtbl1q` on NEON, exact scalar fallback elsewhere) and `u16x8` arithmetic
//! for the truncating 2x2 chroma average. The group ops are byte-identical to
//! the C by construction: every C saturation step (`packs_epi32` /
//! `packus_epi16`) is a no-op on the 0..=255 value ranges that reach it, and
//! the chroma sums (≤ 1020) never leave the `u16` lanes — so the shuffles +
//! adds reproduce the SSE result bit for bit (the committed vectors pin this:
//! `mediaconv` scripts 10/11/12/13/14 compress, 20/21/22/23/24/25 decompress;
//! the unit tests below replay all eleven).
//!
//! # D-2 contract (S-013 §8) — what this port guarantees
//!
//! The C reference uses aligned 16-byte loads (`_mm_load_si128`) and processes
//! full 4-pixel groups unconditionally, so it **faults on unaligned inputs**
//! and **overruns the output rows when `out_linesize[0]` is not a multiple of
//! 4** (and reads past the input row on the trailing partial group). This
//! port:
//!
//! - accepts **any alignment** (plain slice indexing + `From<&[u8]>` loads —
//!   no alignment notion anywhere);
//! - **never writes outside `[0, rows * ols)`** of the planes it is given
//!   (bounds-checked indexing; calls outside the contract panic instead of
//!   corrupting memory);
//! - processes only `ols0` pixels when `ols0 % 4 != 0`: full 4-pixel SIMD
//!   groups while `x + 4 <= width`, then a clipped scalar tail (the only
//!   behaviour that cannot corrupt memory). The scalar port already diverged
//!   from C here out-of-contract (clipped trailing groups, skipped incomplete
//!   chroma pairs) — the SIMD port keeps exactly that behaviour;
//! - keeps the **32-bit wrap** of the offsets the C computes in `u32`
//!   (`y * in_linesize`, `x * 4`, `y * 2 * out_linesize`, ... — S-013 §2:
//!   products the reference computes in 32 bits wrap modulo 2^32 and a
//!   conforming implementation MUST NOT widen them): every such product uses
//!   `wrapping_*` per S-013 §9 (overflow checks off in release; the wrap is
//!   the semantics, not an accident). In-contract the values are plane
//!   offsets far below 2^32, so the wrap never triggers there.
//!
//! Pitfalls pinned here:
//!
//! - **R30 / Q-5 (processed width):** `width = min(in_linesize,
//!   out_linesize[0])` — the input stride is in **bytes**, the luma output
//!   stride is used as a **pixel count**. Output padding in the luma plane is
//!   computed from real input pixels; cropping works by passing a smaller
//!   `out_linesize[0]` (vector `14`). Chroma padding is free (R32/R33).
//! - **R32:** the 2x2 chroma average is a truncating `>> 2` (sums reach
//!   1020, so `255*4 -> 255`), never rounded to nearest (vector `11`).
//! - **R35 / Q-3:** [`convert_uyvx_to_i444`] ignores `out_linesize[1]` and
//!   `[2]` — U and V are written with the **luma** stride (callers must pass
//!   equal strides; vector `14` exercises the divergence).
//! - **Q-1:** the decoders emit different byte orders: `decompress_420`
//!   writes memory bytes `V U Y 0`, `decompress_nv12` writes `Y U V 0`, and
//!   [`decompress_422`] has its own lead/trail layouts (R39). Reproduce
//!   exactly — callers' shaders were written against them.
//! - **Q-4:** [`decompress_422`]'s word count is `min(in_linesize,
//!   out_linesize) / 2` and the same `in_linesize` is the **byte stride** of
//!   the input rows — the function is only meaningful for single-row calls or
//!   when callers pass `in_linesize` = pixel count with overlapping rows
//!   (vector `25`).
//! - **R37/R38 (row ranges):** the decoders iterate chroma rows
//!   `start_y / 2 .. end_y / 2` with integer division — odd `start_y` rounds
//!   down, odd `end_y` drops the last incomplete pair (vector `21`). The
//!   compressors pair rows `y, y+1` for `y = start_y, start_y+2, ... < end_y`
//!   (even values are the contract; see D-2 above).
//!
//! The functions take plain slices (no alignment or NULL-plane notions); a
//! [`VideoFrame`](crate::frame::VideoFrame) caller passes
//! `frame.data[i]` slices sized by [`video_frame_get_linesizes`
//! ](crate::frame::video_frame_get_linesizes) /
//! [`video_frame_get_plane_heights`](crate::frame::video_frame_get_plane_heights)
//! (P2-03.3 helpers). All functions are reentrant on disjoint buffers (S-013
//! §7).

use wide::bytemuck;
use wide::{u8x16, u16x8};

/// Processes one UYVX row pair per loop iteration; the three compress/convert
/// variants share the loop shape (S-013 §6 pseudocode), differing only in what
/// they write per pixel / per 2x2 block.
#[derive(Clone, Copy)]
enum Kind {
    I420,
    Nv12,
    I444,
}

/// Reads one UYVX pixel's byte `i` (0 = U, 1 = Y, 2 = V, 3 = X — never read)
/// of column `c` in the input row starting at byte `row`. Scalar-tail only —
/// the SIMD groups read through `u8x16` loads.
#[inline]
fn uyvx(input: &[u8], row: usize, c: usize, i: usize) -> u8 {
    input[row + c * 4 + i]
}

// ------------------------------------------------------------- SIMD constants
//
// Byte-permutation index vectors for `u8x16::shuffle_zeroing` (out-of-range
// indices yield zero, deterministically) and the 16-bit lane swap for the
// chroma pair sums. Every constant below is the exact byte layout the C SSE
// sequence produces (traced against the committed vectors — see the module
// docs); the shuffles replace C's `_mm_shuffle_epi32` / `_mm_shufflelo_epi16`
// / `packs` / `packus` chains, whose saturations are no-ops on these ranges.

/// Luma bytes (byte 1 of each pixel) of a UYVX group -> lanes 0..3.
const Y_BYTES: [u8; 16] = [1, 5, 9, 13, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
/// I444 U bytes (byte 0) -> lanes 0..3.
const U_BYTES: [u8; 16] = [0, 4, 8, 12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
/// I444 V bytes (byte 2) -> lanes 0..3.
const V_BYTES: [u8; 16] = [2, 6, 10, 14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
/// C's `uv_mask` (`_mm_set1_epi16(0x00FF)`): keeps bytes 0 (U) and 2 (V) of
/// each pixel, zeroes Y and X.
const UV_MASK: [u8; 16] = [
    0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00,
];
/// C's `_mm_shuffle_epi32(add_val, _MM_SHUFFLE(2, 3, 0, 1))` — the 32-bit
/// dword swap D0<->D1, D2<->D3 — expressed as `u16x8` 16-bit lane indices:
/// the horizontal pair-sum step of the chroma average (U pairs with U, V
/// with V).
const SWAP_ADJ16: [u16; 8] = [2, 3, 0, 1, 6, 7, 4, 5];
/// I420 chroma store order: the averaged bytes are `[u01, 0, v01, 0, u01,
/// 0, v01, 0, u23, 0, v23, 0, u23, 0, v23, 0]` (the pair sums occupy lanes
/// 0-3 and 4-7 — C's `pack_ch_2plane` dword chain duplicates them); build
/// C's dword0 `[u01, u23, v01, v23]` (two u16 stores: U plane, then V plane).
const I420_CHROMA: [u8; 16] = [0, 8, 2, 10, 0, 8, 2, 10, 0, 8, 2, 10, 0, 8, 2, 10];
/// NV12 chroma store order: from the same averaged bytes build C's
/// `pack_ch_1plane` dword0 `[u01, v01, u23, v23]` (interleaved U V).
const NV12_CHROMA: [u8; 16] = [0, 2, 8, 10, 0, 2, 8, 10, 0, 2, 8, 10, 0, 2, 8, 10];
/// Decoder word build, `decompress_420` (Q-1 `V U Y 0`): from the chroma-pair
/// bytes `[V0, U0, V1, U1, 0, ...]` spread each sample's two chroma bytes
/// over the two pixels it covers — `[V0, U0, 0, 0, V0, U0, 0, 0, V1, U1, 0,
/// 0, V1, U1, 0, 0]` (index 4 = the zero padding lane).
const UV_PAIR_420: [u8; 16] = [0, 1, 4, 4, 0, 1, 4, 4, 2, 3, 4, 4, 2, 3, 4, 4];
/// Decoder word build, `decompress_420` (Q-1 `V U Y 0`): interleave the four
/// luma bytes of the pixel pair over the word's byte 2 — `[0, 0, Y0, 0,
/// 0, 0, Y1, 0, 0, 0, Y2, 0, 0, 0, Y3, 0]` (index 4 = the zero padding lane).
const Y_INTERLEAVE_420: [u8; 16] = [4, 4, 0, 4, 4, 4, 1, 4, 4, 4, 2, 4, 4, 4, 3, 4];
/// Decoder word build, `decompress_nv12` (Q-1 `Y U V 0`): the interleaved UV
/// bytes `[U0, V0, U1, V1, 0, ...]` go to bytes 1-2 of each word — `[0, U0,
/// V0, 0, 0, U0, V0, 0, 0, U1, V1, 0, 0, U1, V1, 0]`.
const UV_PAIR_NV12: [u8; 16] = [4, 0, 1, 4, 4, 0, 1, 4, 4, 2, 3, 4, 4, 2, 3, 4];
/// Decoder word build, `decompress_nv12` (Q-1 `Y U V 0`): the luma bytes go
/// to byte 0 of each word — `[Y0, 0, 0, 0, Y1, 0, 0, 0, Y2, 0, 0, 0, Y3, 0,
/// 0, 0]`.
const Y_INTERLEAVE_NV12: [u8; 16] = [0, 4, 4, 4, 1, 4, 4, 4, 2, 4, 4, 4, 3, 4, 4, 4];
/// [`decompress_422`] `leading_lum = true` (YUY2 / YVYU): per input word
/// `[b0 b1 b2 b3]` write `[b0 b1 b2 b3] [b2 b1 b2 b3]` (R39).
const LEAD_422: [u8; 16] = [0, 1, 2, 3, 2, 1, 2, 3, 4, 5, 6, 7, 6, 5, 6, 7];
/// [`decompress_422`] `leading_lum = false` (UYVY): per input word
/// `[b0 b1 b2 b3]` write `[b0 b1 b2 b3] [b0 b3 b2 b3]` (R39).
const TRAIL_422: [u8; 16] = [0, 1, 2, 3, 0, 3, 2, 3, 4, 5, 6, 7, 4, 7, 6, 7];

/// Bitcast `u8x16` -> `u16x8` (same 16 bytes; used to run the chroma
/// average in 16-bit lanes after the `UV_MASK` zero-extension).
#[inline]
fn as_u16x8(v: u8x16) -> u16x8 {
    let a: [u8; 16] = v.to_array();
    u16x8::from_array(bytemuck::cast::<[u8; 16], [u16; 8]>(a))
}

/// Bitcast `u16x8` -> `u8x16` (the reverse of [`as_u16x8`]).
#[inline]
fn as_u8x16(v: u16x8) -> u8x16 {
    let a: [u16; 8] = v.to_array();
    u8x16::from_array(bytemuck::cast::<[u16; 8], [u8; 16]>(a))
}

/// R32: the truncating 2x2 chroma average of one 4-pixel group, both rows.
///
/// Mirrors C's `pack_ch_*` chain (`uv_mask` AND -> 16-bit lane add ->
/// dword-swap add -> `srai 2`): the masked rows give `u16` lanes
/// `[U0, V0, U1, V1, U2, V2, U3, V3]` (≤ 255 each), the lane add keeps
/// `[U0+U0', V0+V0', ...]` ≤ 510, the dword swap + add makes the 2x2 sums
/// `[u01, v01, u01, v01, u23, v23, u23, v23]` ≤ 1020 (the pair sums occupy
/// lanes 0-3 and 4-7 — C's chain duplicates them the same way) — all inside
/// the `u16` lanes — and `>> 2` truncates. Result: the averaged bytes as
/// `u8x16`, 16-bit lanes `[u01, v01, u01, v01, u23, v23, u23, v23]` (bytes
/// `[u01, 0, v01, 0, u01, 0, v01, 0, u23, 0, v23, 0, ...]` — the store
/// orders below pick them up).
#[inline]
fn chroma_avg(l0: u8x16, l1: u8x16) -> u8x16 {
    let mask = u8x16::from_array(UV_MASK);
    let sum = as_u16x8(l0 & mask) + as_u16x8(l1 & mask);
    let pair = sum + sum.shuffle_zeroing(u16x8::from_array(SWAP_ADJ16));
    as_u8x16(pair.unbounded_shr_scalar(2))
}

/// One 4-pixel group of one row pair: the SIMD body of the three
/// compress/convert converters (R31 luma, R35 I444 U/V, R32/R33/R34 chroma).
///
/// `row0` / `row1` are the byte offsets of the group's 16 bytes in the two
/// input rows; `lum_pos0` / `lum_pos1` the luma-plane write positions of the
/// two rows; `chroma_pos` the I420/NV12 chroma write position (unused for
/// I444). All positions were computed by the caller with the C's 32-bit
/// wrapping arithmetic; the writes below are bounds-checked (D-2: an
/// out-of-contract position panics instead of corrupting memory).
#[allow(clippy::too_many_arguments)]
fn compress_simd_group(
    kind: Kind,
    input: &[u8],
    row0: usize,
    row1: usize,
    y_plane: &mut [u8],
    c1_plane: &mut [u8],
    c2_plane: Option<&mut [u8]>,
    lum_pos0: usize,
    lum_pos1: usize,
    chroma_pos: usize,
) {
    // D-2: unaligned loads are fine (the C faults here — `_mm_load_si128`).
    let l0 = u8x16::from(&input[row0..row0 + 16]);
    let l1 = u8x16::from(&input[row1..row1 + 16]);

    // R31 luma: byte 1 of each pixel. C's `pack_shift` (mask + byte shift +
    // `packs`/`packus`) extracts exactly these bytes — its saturations are
    // no-ops on 0..=255 — so the shuffle reproduces it byte for byte.
    let y0 = l0.shuffle_zeroing(u8x16::from_array(Y_BYTES)).to_array();
    let y1 = l1.shuffle_zeroing(u8x16::from_array(Y_BYTES)).to_array();
    y_plane[lum_pos0..lum_pos0 + 4].copy_from_slice(&y0[..4]);
    y_plane[lum_pos1..lum_pos1 + 4].copy_from_slice(&y1[..4]);

    match kind {
        Kind::I444 => {
            // R35 / Q-3: U = byte 0, V = byte 2, written with the LUMA
            // stride (C's `pack_val` / `pack_shift` with the 0xFF / 0xFF0000
            // masks — same no-op-saturation argument as the luma).
            let u_plane = c1_plane;
            let v_plane = c2_plane.expect("i444 needs three planes");
            let u0 = l0.shuffle_zeroing(u8x16::from_array(U_BYTES)).to_array();
            let u1 = l1.shuffle_zeroing(u8x16::from_array(U_BYTES)).to_array();
            let v0 = l0.shuffle_zeroing(u8x16::from_array(V_BYTES)).to_array();
            let v1 = l1.shuffle_zeroing(u8x16::from_array(V_BYTES)).to_array();
            u_plane[lum_pos0..lum_pos0 + 4].copy_from_slice(&u0[..4]);
            u_plane[lum_pos1..lum_pos1 + 4].copy_from_slice(&u1[..4]);
            v_plane[lum_pos0..lum_pos0 + 4].copy_from_slice(&v0[..4]);
            v_plane[lum_pos1..lum_pos1 + 4].copy_from_slice(&v1[..4]);
        }
        Kind::I420 | Kind::Nv12 => {
            let avg = chroma_avg(l0, l1);
            match kind {
                Kind::I420 => {
                    // R33: planar — C's `pack_ch_2plane` dword0
                    // `[u01, u23, v01, v23]`, split into the two u16 stores.
                    let w = avg
                        .shuffle_zeroing(u8x16::from_array(I420_CHROMA))
                        .to_array();
                    let u_plane = c1_plane;
                    let v_plane = c2_plane.expect("i420 needs three planes");
                    u_plane[chroma_pos..chroma_pos + 2].copy_from_slice(&w[..2]);
                    v_plane[chroma_pos..chroma_pos + 2].copy_from_slice(&w[2..4]);
                }
                Kind::Nv12 => {
                    // R34: interleaved — C's `pack_ch_1plane` dword0
                    // `[u01, v01, u23, v23]` at `chroma_pos`.
                    let w = avg
                        .shuffle_zeroing(u8x16::from_array(NV12_CHROMA))
                        .to_array();
                    c1_plane[chroma_pos..chroma_pos + 4].copy_from_slice(&w[..4]);
                }
                Kind::I444 => unreachable!(),
            }
        }
    }
}

/// The D-2 scalar tail of one row pair: the trailing partial group
/// (`width % 4 != 0` pixels). C processes a full group here — reading past
/// the input row and overrunning the output rows; this port clips to the
/// processed width and skips incomplete chroma pairs (the P2-04.1/.2
/// behaviour, kept byte-identical so the SIMD groups and the tail agree).
///
/// `row0` / `row1` are the INPUT row starts, `lum_pos0` / `lum_pos1` the LUMA
/// row starts, `chroma_row` the chroma row start; `x` the group's first
/// column and `width` the processed width. The writes index by the absolute
/// column (`uyvx` adds `c * 4` for the input).
#[allow(clippy::too_many_arguments)]
fn compress_tail(
    kind: Kind,
    input: &[u8],
    row0: usize,
    row1: usize,
    x: u32,
    width: u32,
    y_plane: &mut [u8],
    c1_plane: &mut [u8],
    mut c2_plane: Option<&mut [u8]>,
    lum_pos0: usize,
    lum_pos1: usize,
    chroma_row: usize,
) {
    // R31 luma (+ R35 I444 U/V): clip to the processed width.
    for (r, row) in [(lum_pos0, row0), (lum_pos1, row1)] {
        for j in 0..4u32 {
            let c = x.wrapping_add(j);
            if c >= width {
                // D-2: C would process the full 4-pixel group here (overrunning
                // rows whose width is not a multiple of 4); clip instead.
                break;
            }
            let c = c as usize;
            y_plane[r + c] = uyvx(input, row, c, 1);
            if matches!(kind, Kind::I444) {
                let v_plane = c2_plane.as_mut().expect("i444 needs three planes");
                c1_plane[r + c] = uyvx(input, row, c, 0);
                v_plane[r + c] = uyvx(input, row, c, 2);
            }
        }
    }
    if !matches!(kind, Kind::I444) {
        // R32: 2x2 chroma average, truncating >> 2 (never rounded). Each group
        // of 4 pixels holds two column pairs.
        for k in 0..2u32 {
            let c = x.wrapping_add(2 * k);
            if c >= width || c + 1 >= width {
                // D-2: the second column of the pair does not exist (width not
                // a multiple of 4) — C reads past the row here; skip the
                // sample instead.
                break;
            }
            let c = c as usize;
            let u = (uyvx(input, row0, c, 0) as u32
                + uyvx(input, row0, c + 1, 0) as u32
                + uyvx(input, row1, c, 0) as u32
                + uyvx(input, row1, c + 1, 0) as u32)
                >> 2;
            let v = (uyvx(input, row0, c, 2) as u32
                + uyvx(input, row0, c + 1, 2) as u32
                + uyvx(input, row1, c, 2) as u32
                + uyvx(input, row1, c + 1, 2) as u32)
                >> 2;
            match kind {
                // R33: planar — one sample per column pair.
                Kind::I420 => {
                    let k = (x / 2 + k) as usize;
                    c1_plane[chroma_row + k] = u as u8;
                    c2_plane.as_mut().expect("i420 needs three planes")[chroma_row + k] = v as u8;
                }
                // R34: NV12 — interleaved U V at byte 2k of the group.
                Kind::Nv12 => {
                    let pos = chroma_row + x as usize + 2 * k as usize;
                    c1_plane[pos] = u as u8;
                    c1_plane[pos + 1] = v as u8;
                }
                Kind::I444 => unreachable!(),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)] // mirrors the C signature (planes + strides)
fn compress(
    kind: Kind,
    input: &[u8],
    in_linesize: u32,
    start_y: u32,
    end_y: u32,
    y_plane: &mut [u8],
    c1_plane: &mut [u8],
    mut c2_plane: Option<&mut [u8]>,
    out_linesize: &[u32],
) {
    // R30 / Q-5: the input stride is in bytes, the luma output stride in
    // pixels; the processed width is their minimum.
    let width = in_linesize.min(out_linesize[0]);
    let ols0 = out_linesize[0];
    let ols1 = out_linesize[1];
    let mut y = start_y;
    while y < end_y {
        // Offsets the C computes in u32 (S-013 §2: they wrap modulo 2^32 and
        // MUST NOT be widened — S-013 §9: `wrapping_*`); in-contract they are
        // plane offsets far below 2^32.
        let y_pos = y.wrapping_mul(in_linesize);
        let chroma_y_pos = (y / 2).wrapping_mul(ols1);
        let lum_y_pos = y.wrapping_mul(ols0);
        let mut x = 0u32;
        // 4-pixel SIMD groups while the whole group fits the processed width
        // (D-2: the C loops `x += 4` unconditionally and overruns; this port
        // stops at the last full group).
        while width.wrapping_sub(x) >= 4 {
            let row0 = y_pos.wrapping_add(x.wrapping_mul(4)) as usize;
            let row1 = row0 + in_linesize as usize; // C: img + in_linesize
            let lum_pos0 = lum_y_pos.wrapping_add(x) as usize;
            let lum_pos1 = lum_pos0 + ols0 as usize;
            let chroma_pos = match kind {
                Kind::I420 => chroma_y_pos.wrapping_add(x / 2) as usize,
                Kind::Nv12 => chroma_y_pos.wrapping_add(x) as usize,
                Kind::I444 => 0,
            };
            compress_simd_group(
                kind,
                input,
                row0,
                row1,
                y_plane,
                c1_plane,
                c2_plane.as_deref_mut(),
                lum_pos0,
                lum_pos1,
                chroma_pos,
            );
            x = x.wrapping_add(4);
        }
        // D-2 tail: `width % 4 != 0` — the clipped scalar path. The tail
        // helpers take the ROW starts (input rows, luma rows) and the
        // absolute column — `uyvx` and the tail writes add `c * 4` / `c`
        // themselves (the P2-04.1/.2 convention).
        if x < width {
            let row0 = y_pos as usize;
            let row1 = row0 + in_linesize as usize;
            let lum_pos0 = lum_y_pos as usize;
            let lum_pos1 = lum_pos0 + ols0 as usize;
            compress_tail(
                kind,
                input,
                row0,
                row1,
                x,
                width,
                y_plane,
                c1_plane,
                c2_plane.as_deref_mut(),
                lum_pos0,
                lum_pos1,
                chroma_y_pos as usize,
            );
        }
        y = y.wrapping_add(2);
    }
}

/// `compress_uyvx_to_i420` (S-013 R30–R33): UYVX → I420.
///
/// Luma rows `y, y+1` (pair from `start_y`, step 2, while `y < end_y`) are
/// copied from byte 1; each 2x2 block's U and V go to planes 1 and 2 at
/// column `x/2 + k` of chroma row `y/2` (truncating 2x2 average, R32).
/// `out_linesize` is `[luma, u, v]` strides, but `out_linesize[2]` is
/// IGNORED — V uses the U stride (the C derives `chroma_y_pos` from
/// `out_linesize[1]` and passes it to both planes; like Q-3 for i444); the
/// processed width is `min(in_linesize, out_linesize[0])` (R30/Q-5).
#[allow(clippy::too_many_arguments)] // mirrors the C signature (planes + strides)
pub fn compress_uyvx_to_i420(
    input: &[u8],
    in_linesize: u32,
    start_y: u32,
    end_y: u32,
    y_plane: &mut [u8],
    u_plane: &mut [u8],
    v_plane: &mut [u8],
    out_linesize: [u32; 3],
) {
    compress(
        Kind::I420,
        input,
        in_linesize,
        start_y,
        end_y,
        y_plane,
        u_plane,
        Some(v_plane),
        &out_linesize,
    );
}

/// `compress_uyvx_to_nv12` (S-013 R30–R34): UYVX → NV12.
///
/// Like [`compress_uyvx_to_i420`] but the chroma is interleaved `U V U V ...`
/// in plane 1 (R34); `out_linesize` is `[luma, chroma]`.
pub fn compress_uyvx_to_nv12(
    input: &[u8],
    in_linesize: u32,
    start_y: u32,
    end_y: u32,
    y_plane: &mut [u8],
    chroma_plane: &mut [u8],
    out_linesize: [u32; 2],
) {
    let ols3 = [out_linesize[0], out_linesize[1], 0];
    compress(
        Kind::Nv12,
        input,
        in_linesize,
        start_y,
        end_y,
        y_plane,
        chroma_plane,
        None,
        &ols3,
    );
}

/// `convert_uyvx_to_i444` (S-013 R30, R31, R35): UYVX → I444.
///
/// No averaging: U (byte 0) and V (byte 2) are written per pixel with the
/// **luma** stride — `out_linesize[1]` and `out_linesize[2]` are ignored
/// (QUIRK Q-3; callers must pass equal strides). `out_linesize` is the three
/// strides, of which only `[0]` is read.
#[allow(clippy::too_many_arguments)] // mirrors the C signature (planes + strides)
pub fn convert_uyvx_to_i444(
    input: &[u8],
    in_linesize: u32,
    start_y: u32,
    end_y: u32,
    y_plane: &mut [u8],
    u_plane: &mut [u8],
    v_plane: &mut [u8],
    out_linesize: [u32; 3],
) {
    compress(
        Kind::I444,
        input,
        in_linesize,
        start_y,
        end_y,
        y_plane,
        u_plane,
        Some(v_plane),
        &out_linesize,
    );
}

/// Builds the four 420/NV12 output words of one chroma-sample pair from the
/// spread chroma bytes (`uv`) and the four luma bytes (`yv`); Q-1 byte order
/// is fixed by the caller's `uv` construction (`V U` for 420, `U V` for
/// NV12). Written as one 16-byte store (the C writes four u32s — same bytes,
/// little-endian, no alignment requirement: vector `24`).
#[inline]
fn pack_pixel_pair(uv: u8x16, yv: u8x16) -> [u8; 16] {
    (uv | yv).to_array()
}

/// `decompress_420` (S-013 R37): I420 → packed 32-bit pixels, memory bytes
/// **`V U Y 0`** (QUIRK Q-1 — not the `U Y V X` order the compressors read).
///
/// `input` is `[luma, u, v]`, `in_linesize` the three plane strides. The
/// width in pixels is `in_linesize[0] / 2` chroma samples (an odd
/// `in_linesize[0]` ignores the last luma column); the output stride does
/// **not** limit the width. Chroma rows run `start_y / 2 .. end_y / 2`
/// (integer division: odd `start_y` rounds down, odd `end_y` drops the last
/// incomplete pair — vector `21`). Each output word is
/// `(Y << 16) | (U << 8) | V`, written little-endian; no alignment
/// requirement (vector `24`).
pub fn decompress_420(
    input: [&[u8]; 3],
    in_linesize: [u32; 3],
    start_y: u32,
    end_y: u32,
    output: &mut [u8],
    out_linesize: u32,
) {
    let pairs = in_linesize[0] / 2;
    let mut yc = start_y / 2;
    let height_d2 = end_y / 2;
    while yc < height_d2 {
        // 32-bit wrapping row offsets (C: `y * in_linesize[i]`,
        // `y * 2 * in_linesize[0]`, `y * 2 * out_linesize` — S-013 §2/§9).
        let cu_off = yc.wrapping_mul(in_linesize[1]) as usize;
        let cv_off = yc.wrapping_mul(in_linesize[2]) as usize;
        let lum0_off = yc.wrapping_mul(2).wrapping_mul(in_linesize[0]) as usize;
        let lum1_off = lum0_off + in_linesize[0] as usize; // C: lum0 + in_linesize[0]
        let out0_off = yc.wrapping_mul(2).wrapping_mul(out_linesize) as usize;
        let out1_off = out0_off + out_linesize as usize; // C: output0 + out_linesize
        let chroma_u = &input[1][cu_off..];
        let chroma_v = &input[2][cv_off..];
        let mut x = 0u32;
        // Two chroma samples = four pixels = 16 output bytes per row: one
        // u8x16 group per row (the C loops one sample at a time; the pair
        // shares the `out` chroma word across both rows, as the C does).
        while pairs.wrapping_sub(x) >= 2 {
            let xv = x as usize;
            // Q-1: memory bytes V U — the sample pair's chroma bytes, spread
            // over the two pixels each covers (UV_PAIR_420).
            let uv = u8x16::from([
                chroma_v[xv],
                chroma_u[xv],
                chroma_v[xv + 1],
                chroma_u[xv + 1],
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
            ])
            .shuffle_zeroing(u8x16::from_array(UV_PAIR_420));
            for (lum_off, out_off) in [(lum0_off, out0_off), (lum1_off, out1_off)] {
                let lum = &input[0][lum_off..];
                let out_row = &mut output[out_off..];
                let yv = u8x16::from(&lum[2 * xv..2 * xv + 4])
                    .shuffle_zeroing(u8x16::from_array(Y_INTERLEAVE_420));
                out_row[8 * xv..8 * xv + 16].copy_from_slice(&pack_pixel_pair(uv, yv));
            }
            x = x.wrapping_add(2);
        }
        if x < pairs {
            // Scalar tail: the last sample (odd sample count) — the same
            // word formula the C uses per sample.
            let xv = x as usize;
            let u = chroma_u[xv];
            let v = chroma_v[xv];
            for (lum_off, out_off) in [(lum0_off, out0_off), (lum1_off, out1_off)] {
                let lum = &input[0][lum_off..];
                let out_row = &mut output[out_off..];
                for j in 0..2usize {
                    let y = lum[2 * xv + j];
                    let word = (y as u32) << 16 | (u as u32) << 8 | v as u32;
                    out_row[8 * xv + 4 * j..][..4].copy_from_slice(&word.to_le_bytes());
                }
            }
        }
        yc += 1;
    }
}

/// `decompress_nv12` (S-013 R38): NV12 → packed 32-bit pixels, memory bytes
/// **`Y U V 0`** (QUIRK Q-1 — the other order from [`decompress_420`]).
///
/// `input` is `[luma, chroma]`, `in_linesize` the two plane strides
/// (`in_linesize[1]` is the interleaved UV stride; there is no third plane).
/// The width in pixels is `min(in_linesize[0], out_linesize) / 2`; the chroma
/// sample is the little-endian `u16` at `in[1][yc*ils[1] + 2x]` (U in the low
/// byte, V in the high byte). Each output word is `Y | (uv << 8)`, written
/// little-endian; no alignment requirement (vector `24`).
pub fn decompress_nv12(
    input: [&[u8]; 2],
    in_linesize: [u32; 2],
    start_y: u32,
    end_y: u32,
    output: &mut [u8],
    out_linesize: u32,
) {
    let pairs = in_linesize[0].min(out_linesize) / 2;
    let mut yc = start_y / 2;
    let height_d2 = end_y / 2;
    while yc < height_d2 {
        // 32-bit wrapping row offsets (C: as `decompress_420`, no third plane).
        let chroma_off = yc.wrapping_mul(in_linesize[1]) as usize;
        let lum0_off = yc.wrapping_mul(2).wrapping_mul(in_linesize[0]) as usize;
        let lum1_off = lum0_off + in_linesize[0] as usize;
        let out0_off = yc.wrapping_mul(2).wrapping_mul(out_linesize) as usize;
        let out1_off = out0_off + out_linesize as usize;
        let chroma = &input[1][chroma_off..];
        let mut x = 0u32;
        while pairs.wrapping_sub(x) >= 2 {
            let xv = x as usize;
            // Q-1: memory bytes Y U V — the interleaved UV bytes are already
            // in U V order (little-endian u16: U low, V high); they go to
            // bytes 1-2 of each word (UV_PAIR_NV12).
            let uv = u8x16::from(&chroma[2 * xv..2 * xv + 4])
                .shuffle_zeroing(u8x16::from_array(UV_PAIR_NV12));
            for (lum_off, out_off) in [(lum0_off, out0_off), (lum1_off, out1_off)] {
                let lum = &input[0][lum_off..];
                let out_row = &mut output[out_off..];
                let yv = u8x16::from(&lum[2 * xv..2 * xv + 4])
                    .shuffle_zeroing(u8x16::from_array(Y_INTERLEAVE_NV12));
                out_row[8 * xv..8 * xv + 16].copy_from_slice(&pack_pixel_pair(uv, yv));
            }
            x = x.wrapping_add(2);
        }
        if x < pairs {
            // Scalar tail: the last sample (odd sample count).
            let xv = x as usize;
            // Little-endian u16: U in the low byte, V in the high byte.
            let uv = u16::from_le_bytes([chroma[2 * xv], chroma[2 * xv + 1]]);
            for (lum_off, out_off) in [(lum0_off, out0_off), (lum1_off, out1_off)] {
                let lum = &input[0][lum_off..];
                let out_row = &mut output[out_off..];
                for j in 0..2usize {
                    let y = lum[2 * xv + j];
                    let word = y as u32 | (uv as u32) << 8;
                    out_row[8 * xv + 4 * j..][..4].copy_from_slice(&word.to_le_bytes());
                }
            }
        }
        yc += 1;
    }
}

/// `decompress_422` (S-013 R39): packed 4:2:2 (YUY2 / UYVY word order) →
/// packed 32-bit pixels, two output words per input word.
///
/// QUIRK Q-4: the word count per row is `min(in_linesize, out_linesize) / 2`
/// and the same `in_linesize` is the **byte stride** of the input rows — for
/// a real YUY2/UYVY row this reads twice the row, so the function is only
/// meaningful for single-row calls or when callers pass `in_linesize` = pixel
/// count with rows that overlap (vector `25` exercises both). For each input
/// word `dw` (little-endian, bytes `b0 b1 b2 b3`) the output words are
/// `dw` and:
///
/// - `leading_lum = true` (YUY2 / YVYU — `Y0 U Y1 V`): `(dw & 0xFFFFFF00) |
///   b2`, i.e. bytes `b2 b1 b2 b3` — `[Y0 U Y1 V] [Y1 U Y1 V]`;
/// - `leading_lum = false` (UYVY — `U Y0 V Y1`): `(dw & 0xFFFF00FF) | (b3 <<
///   8)`, i.e. bytes `b0 b3 b2 b3` — `[U Y0 V Y1] [U Y1 V Y1]`.
///
/// Nothing is clipped or sign-extended (vector `25`). The SIMD path builds
/// two words' worth of output (16 bytes) per iteration with one byte
/// shuffle; the second-word formulae are the [`LEAD_422`] / [`TRAIL_422`]
/// index vectors.
pub fn decompress_422(
    input: &[u8],
    in_linesize: u32,
    start_y: u32,
    end_y: u32,
    output: &mut [u8],
    out_linesize: u32,
    leading_lum: bool,
) {
    let words = in_linesize.min(out_linesize) / 2;
    let second_idx = u8x16::from_array(if leading_lum { LEAD_422 } else { TRAIL_422 });
    let mut y = start_y;
    while y < end_y {
        // 32-bit wrapping row offsets (C: `y * in_linesize`, `y * out_linesize`).
        let row_off = y.wrapping_mul(in_linesize) as usize;
        let out_off = y.wrapping_mul(out_linesize) as usize;
        let row = &input[row_off..];
        let out_row = &mut output[out_off..];
        let mut w = 0u32;
        // Two input words = 16 output bytes per iteration (the C writes two
        // u32s per input word; the shuffle reproduces both bytes-for-bytes).
        while words.wrapping_sub(w) >= 2 {
            let wv = w as usize;
            let out16 = u8x16::from(&row[4 * wv..4 * wv + 8])
                .shuffle_zeroing(second_idx)
                .to_array();
            out_row[8 * wv..8 * wv + 16].copy_from_slice(&out16);
            w = w.wrapping_add(2);
        }
        if w < words {
            // Scalar tail: the last word (odd word count).
            let wv = w as usize;
            let dw = u32::from_le_bytes([
                row[4 * wv],
                row[4 * wv + 1],
                row[4 * wv + 2],
                row[4 * wv + 3],
            ]);
            out_row[8 * wv..][..4].copy_from_slice(&dw.to_le_bytes());
            let second = if leading_lum {
                // C: dw &= 0xFFFFFF00; dw |= (uint8_t)(dw >> 16);
                (dw & 0xFFFF_FF00) | ((dw >> 16) & 0xFF)
            } else {
                // C: dw &= 0xFFFF00FF; dw |= (dw >> 16) & 0xFF00;
                (dw & 0xFFFF_00FF) | ((dw >> 16) & 0xFF00)
            };
            out_row[8 * wv + 4..][..4].copy_from_slice(&second.to_le_bytes());
        }
        y += 1;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    // ------------------------------------------------------ mini script runner
    //
    // Replays the converter commands of the committed mediaconv scripts
    // (test/conformance/scripts/mediaconv/) through the port and formats the
    // output exactly like the C reference runner
    // (test/conformance/gen/mediaconv_runner.c): the tests below diff the
    // result against the committed .expected vectors. Only the `compress`,
    // `decompress` and `decompress422` commands are implemented (scripts
    // 10/11/12/13/14 and 20/21/22/23/24/25 — every converter vector; 10/12/
    // 22 were added with the P2-04.3 SIMD port).

    const VECTOR_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/conformance");
    /// The runner's guard size around every buffer (harness `GUARD`).
    const GUARD: usize = 64;

    fn read_file(path: String) -> String {
        std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("reading {path}: {e} (the conformance vectors are committed to the repo)")
        })
    }

    /// The committed input script (`scripts/mediaconv/<name>.script`).
    fn read_script(name: &str) -> String {
        read_file(format!("{VECTOR_DIR}/scripts/mediaconv/{name}.script"))
    }

    /// The committed C output vector (`vectors/mediaconv/<name>.expected`).
    fn read_expected(name: &str) -> String {
        read_file(format!("{VECTOR_DIR}/vectors/mediaconv/{name}.expected"))
    }

    /// C `uval` (strtoull base 0) truncated to u32, as the runner does.
    /// An unparseable token (the scripts use `-` as a "no offset" hex-style
    /// token) yields 0, exactly like `strtoull`'s failure return.
    fn uval(tok: &str) -> u32 {
        let (tok, radix) = match tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
            Some(rest) => (rest, 16),
            None => (tok, 10),
        };
        u64::from_str_radix(tok, radix).unwrap_or(0) as u32
    }

    /// Tokenises one script line like `script_tokenize` (whitespace
    /// separated; a token starting with `#` ends the line — the scripts only
    /// use whole-line comments).
    fn tokenize(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        for tok in line.split_whitespace() {
            if tok.starts_with('#') {
                break;
            }
            out.push(tok.to_string());
        }
        out
    }

    /// C `script_parse_hex` ("-" = empty).
    fn parse_hex(s: &str) -> Vec<u8> {
        if s == "-" {
            return Vec::new();
        }
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("hex"))
            .collect()
    }

    /// The runner's `abuf_alloc`: `size` payload bytes at byte `offset` of a
    /// 32-byte-rounded allocation of `size + offset + 2*GUARD` bytes, every
    /// byte initialised to `fill` (the payload is then overwritten by the
    /// caller). Returns the whole allocation; the guard region is
    /// `[offset+size, offset+size+GUARD)`.
    fn abuf(size: usize, fill: u8, offset: usize) -> Vec<u8> {
        let total = (size + offset + 2 * GUARD + 31) & !31;
        vec![fill; total]
    }

    /// The runner's `guard_ok`: the GUARD bytes after the payload are still
    /// the fill value.
    fn guard_ok(buf: &[u8], offset: usize, size: usize, fill: u8) -> bool {
        buf[offset + size..][..GUARD].iter().all(|&b| b == fill)
    }

    fn guard_str(ok: bool) -> &'static str {
        if ok { "intact" } else { "overrun" }
    }

    /// C `print_rows`: `rows` rows of `ls` bytes, space-separated; an empty
    /// row prints "-" (`script_print_hex`).
    fn hex_rows(data: &[u8], ls: usize, rows: u32) -> String {
        let mut out = String::new();
        for r in 0..rows {
            if r > 0 {
                out.push(' ');
            }
            if ls == 0 {
                out.push('-');
                continue;
            }
            let row = &data[r as usize * ls..][..ls];
            for b in row {
                out.push_str(&format!("{b:02x}"));
            }
        }
        out
    }

    /// Runs one converter command, appending its runner output to `out`.
    fn exec(argv: &[String], out: &mut String) {
        match argv[0].as_str() {
            // compress FN START END ILS OLS0 OLS1 OLS2 H0 H1 H2 INHEX [OFF]
            "compress" => {
                let fn_ = &argv[1];
                let start = uval(&argv[2]);
                let end = uval(&argv[3]);
                let ils = uval(&argv[4]);
                let ols = [uval(&argv[5]), uval(&argv[6]), uval(&argv[7])];
                let hs = [uval(&argv[8]), uval(&argv[9]), uval(&argv[10])];
                let off = if argv.len() > 12 {
                    uval(&argv[12]) as usize
                } else {
                    0
                };
                let inp = parse_hex(&argv[11]);
                let mut inbuf = abuf(inp.len(), 0, off);
                inbuf[off..][..inp.len()].copy_from_slice(&inp);
                // The runner's allocation is zero-filled beyond the hex data
                // (and rounded up + guarded), and C's converters may read
                // into that padding (the committed vectors rely on it: e.g.
                // script 23's chroma-stride-6 line reads past the 6-byte
                // hex). Hand the port the zero-filled remainder, as C does.
                let input = &inbuf[off..];
                let mut outs: [Vec<u8>; 3] = [
                    abuf(ols[0] as usize * hs[0] as usize, 0xEE, 0),
                    abuf(ols[1] as usize * hs[1] as usize, 0xEE, 0),
                    abuf(ols[2] as usize * hs[2] as usize, 0xEE, 0),
                ];
                match fn_.as_str() {
                    "i420" => {
                        let [y, u, v] = &mut outs;
                        compress_uyvx_to_i420(input, ils, start, end, y, u, v, ols);
                    }
                    "nv12" => {
                        let [y, chroma, _] = &mut outs;
                        compress_uyvx_to_nv12(input, ils, start, end, y, chroma, [ols[0], ols[1]]);
                    }
                    "i444" => {
                        let [y, u, v] = &mut outs;
                        convert_uyvx_to_i444(input, ils, start, end, y, u, v, ols);
                    }
                    other => panic!("script: unknown converter {other}"),
                }
                out.push_str(&format!("compress {fn_}\n"));
                for i in 0..3 {
                    if hs[i] == 0 {
                        continue;
                    }
                    out.push_str(&format!(
                        "  plane {i} ls={} rows={} guard={}: ",
                        ols[i],
                        hs[i],
                        guard_str(guard_ok(
                            &outs[i],
                            0,
                            ols[i] as usize * hs[i] as usize,
                            0xEE
                        ))
                    ));
                    out.push_str(&hex_rows(&outs[i], ols[i] as usize, hs[i]));
                    out.push('\n');
                }
            }
            // decompress FN START END ILS0 ILS1 ILS2 OLS OH P0 P1 P2 [OFF]
            "decompress" => {
                let fn_ = &argv[1];
                let start = uval(&argv[2]);
                let end = uval(&argv[3]);
                let ils = [uval(&argv[4]), uval(&argv[5]), uval(&argv[6])];
                let ols = uval(&argv[7]);
                let oh = uval(&argv[8]);
                let off = if argv.len() > 12 {
                    uval(&argv[12]) as usize
                } else {
                    0
                };
                let mut inbufs: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
                for i in 0..3 {
                    let hex = parse_hex(&argv[9 + i]);
                    inbufs[i] = abuf(hex.len(), 0, off);
                    inbufs[i][off..][..hex.len()].copy_from_slice(&hex);
                }
                // Same zero-filled-remainder rule as the compress command:
                // the decoders may read padding the C runner zero-fills.
                let planes: [&[u8]; 3] = [&inbufs[0][off..], &inbufs[1][off..], &inbufs[2][off..]];
                let mut outbuf = abuf(ols as usize * oh as usize, 0xEE, 0);
                match fn_.as_str() {
                    "420" => decompress_420(planes, ils, start, end, &mut outbuf, ols),
                    "nv12" => decompress_nv12(
                        [planes[0], planes[1]],
                        [ils[0], ils[1]],
                        start,
                        end,
                        &mut outbuf,
                        ols,
                    ),
                    other => panic!("script: unknown converter {other}"),
                }
                out.push_str(&format!(
                    "decompress {fn_} ols={ols} rows={oh} guard={}: ",
                    guard_str(guard_ok(&outbuf, 0, ols as usize * oh as usize, 0xEE))
                ));
                out.push_str(&hex_rows(&outbuf, ols as usize, oh));
                out.push('\n');
            }
            // decompress422 lead|trail START END ILS OLS OH INHEX [OFF]
            "decompress422" => {
                let kind = &argv[1];
                let start = uval(&argv[2]);
                let end = uval(&argv[3]);
                let ils = uval(&argv[4]);
                let ols = uval(&argv[5]);
                let oh = uval(&argv[6]);
                let off = if argv.len() > 8 {
                    uval(&argv[8]) as usize
                } else {
                    0
                };
                let inp = parse_hex(&argv[7]);
                let mut inbuf = abuf(inp.len(), 0, off);
                inbuf[off..][..inp.len()].copy_from_slice(&inp);
                let mut outbuf = abuf(ols as usize * oh as usize, 0xEE, 0);
                decompress_422(
                    &inbuf[off..],
                    ils,
                    start,
                    end,
                    &mut outbuf,
                    ols,
                    kind == "lead",
                );
                out.push_str(&format!(
                    "decompress422 {kind} ols={ols} rows={oh} guard={}: ",
                    guard_str(guard_ok(&outbuf, 0, ols as usize * oh as usize, 0xEE))
                ));
                out.push_str(&hex_rows(&outbuf, ols as usize, oh));
                out.push('\n');
            }
            other => panic!("script: unsupported command '{other}'"),
        }
    }

    /// Replays a script end to end and returns the runner output.
    fn replay(script_name: &str) -> String {
        let mut out = String::new();
        for line in read_script(script_name).lines() {
            let argv = tokenize(line);
            if argv.is_empty() {
                continue;
            }
            exec(&argv, &mut out);
        }
        out
    }

    fn assert_replays(script_name: &str) {
        let got = replay(script_name);
        let want = read_expected(script_name);
        assert_eq!(got, want, "script {script_name} diverges from the C vector");
    }

    // ------------------------------------------------------------- the tests

    /// P2-04.1 Done-when: the compressors (R31 luma copy, R32 truncating
    /// 2x2 chroma average, R33/R34 plane/chroma-row writes, Q-5 width) are
    /// byte-exact vs the C vector.
    #[test]
    fn compress_matches_vector_11() {
        assert_replays("11-compress-rounding");
    }

    /// R36: slices write only their rows/chroma rows; empty ranges do
    /// nothing.
    #[test]
    fn compress_slices_match_vector_13() {
        assert_replays("13-compress-slices");
    }

    /// R30/Q-5 cropping + R35/Q-3 (i444 uses the luma stride for U and V).
    #[test]
    fn compress_strides_match_vector_14() {
        assert_replays("14-compress-strides");
    }

    /// P2-04.2 Done-when: decompress_420 (R37, Q-1 `V U Y 0` byte order) is
    /// byte-exact vs the C vector.
    #[test]
    fn decompress_420_matches_vector_20() {
        assert_replays("20-decompress-420");
    }

    /// R37: chroma-row ranges — odd START rounds down, odd END drops the
    /// last incomplete pair.
    #[test]
    fn decompress_420_ranges_match_vector_21() {
        assert_replays("21-decompress-420-ranges");
    }

    /// R38: decompress_nv12 (Q-1 `Y U V 0` byte order) is byte-exact vs the
    /// C vector.
    #[test]
    fn decompress_nv12_matches_vector_23() {
        assert_replays("23-decompress-nv12");
    }

    /// R37–R39: the decoders have no alignment requirement (arbitrary input
    /// plane offsets give the same bytes).
    #[test]
    fn decompress_alignment_matches_vector_24() {
        assert_replays("24-decompress-alignment");
    }

    /// R39/Q-4: decompress_422 lead/trail layouts and the linesize-as-word-
    /// count quirk are byte-exact vs the C vector.
    #[test]
    fn decompress_422_matches_vector_25() {
        assert_replays("25-decompress-422");
    }

    /// D-2: with `out_linesize[0]` not a multiple of 4 the C overruns the
    /// output rows (it processes groups of 4 pixels); this port must clip to
    /// the processed width and write nothing outside the planes (S-013 §8:
    /// "MUST NOT write outside [0, rows*ols)").
    #[test]
    fn compress_clips_non_multiple_of_4_width() {
        // 6-pixel rows (in_linesize 24 = 6 pixels * 4 bytes), ols0 = 6.
        // Pixel c of row r: U = input[r*24 + 4c], Y = +1, V = +2.
        let input: Vec<u8> = (0..48u8).collect();
        let mut y = vec![0xEE; 12]; // 2 rows of 6 bytes
        let mut u = vec![0xEE; 3];
        let mut v = vec![0xEE; 3];
        compress_uyvx_to_i420(&input, 24, 0, 2, &mut y, &mut u, &mut v, [6, 3, 3]);
        // Luma: exactly 6 bytes per row, byte 1 of each pixel.
        for r in 0..2 {
            for c in 0..6 {
                assert_eq!(y[r * 6 + c], input[r * 24 + 4 * c + 1], "luma r={r} c={c}");
            }
        }
        // Chroma: all three 2x2 pairs are complete (6 pixels = 3 pairs), so
        // every sample is written — with the truncating >> 2 average. Pixel
        // (r, c) lives at byte r*24 + 4c; U is +0, V is +2.
        for (k, (&uu, &vv)) in u.iter().zip(v.iter()).enumerate().take(3) {
            let c = 2 * k;
            let sum_u = input[4 * c] as u32
                + input[4 * c + 4] as u32
                + input[24 + 4 * c] as u32
                + input[24 + 4 * c + 4] as u32;
            let sum_v = input[4 * c + 2] as u32
                + input[4 * c + 6] as u32
                + input[24 + 4 * c + 2] as u32
                + input[24 + 4 * c + 6] as u32;
            assert_eq!(uu, (sum_u >> 2) as u8, "u k={k}");
            assert_eq!(vv, (sum_v >> 2) as u8, "v k={k}");
        }
        // Nothing beyond the planes was touched (the slices end exactly at
        // the rows*ols boundary; a C-style group overrun would have written
        // bytes 6..8 of row 0 — outside these slices).
        assert_eq!(y.len(), 12);
        assert_eq!(u.len(), 3);
        assert_eq!(v.len(), 3);
    }

    /// D-2 tail: an odd processed width (7 pixels, ols0 = 7) leaves the last
    /// chroma sample unwritten — the pair (6, 7) is incomplete, so the port
    /// skips it instead of reading past the row like C does.
    #[test]
    fn compress_skips_incomplete_chroma_pair() {
        let mut input = vec![0u8; 2 * 28]; // 2 rows of 7 pixels
        for c in 0..7 {
            input[4 * c] = 100; // U of row-0 pixel c
            input[28 + 4 * c] = 20; // U of row-1 pixel c
        }
        let mut y = vec![0xEE; 14];
        let mut u = vec![0xEE; 4]; // H(7) = 4 chroma samples per row
        let mut v = vec![0xEE; 4];
        compress_uyvx_to_i420(&input, 28, 0, 2, &mut y, &mut u, &mut v, [7, 4, 4]);
        // Pairs (0,1), (2,3), (4,5) are complete: u = (100+100+20+20)>>2 = 60.
        for (k, &uu) in u.iter().enumerate().take(3) {
            assert_eq!(uu, 60, "u k={k}");
        }
        // Pair (6,7): column 7 does not exist — C would read the next row's
        // first pixel here; the port leaves the sample untouched.
        assert_eq!(u[3], 0xEE);
        assert_eq!(v[3], 0xEE);
    }

    /// The decoders never write outside the output buffer they are given:
    /// an output plane sized exactly `ols * rows` accepts every vector line
    /// above without a bounds panic, and the runner's guard check passes.
    #[test]
    fn decompress_420_strides_match_vector_22() {
        assert_replays("22-decompress-420-strides");
    }

    #[test]
    fn compress_matches_vector_10() {
        assert_replays("10-compress-basic");
    }

    #[test]
    fn compress_16x2_matches_vector_12() {
        assert_replays("12-compress-16x2");
    }

    #[test]
    fn decompress_writes_within_output_buffer() {
        let lum = [0x01u8, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
        let u = [0xAAu8, 0xBB];
        let v = [0xCCu8, 0xDD];
        let mut out = [0xEEu8; 32]; // 4 pixels x 2 rows
        decompress_420([&lum, &u, &v], [4, 2, 2], 0, 2, &mut out, 16);
        assert_eq!(
            out,
            [
                0xCC, 0xAA, 0x01, 0x00, 0xCC, 0xAA, 0x02, 0x00, 0xDD, 0xBB, 0x03, 0x00, 0xDD, 0xBB,
                0x04, 0x00, 0xCC, 0xAA, 0x05, 0x00, 0xCC, 0xAA, 0x06, 0x00, 0xDD, 0xBB, 0x07, 0x00,
                0xDD, 0xBB, 0x08, 0x00,
            ]
        );
    }

    /// D-2: the compressors accept **any alignment** — C faults on unaligned
    /// 16-byte loads (`_mm_load_si128`). An input buffer at a non-16-byte
    /// offset must give byte-identical output (script `12` exercises the same
    /// through the runner's offset allocations; this pins the SIMD load path
    /// at odd offsets directly).
    #[test]
    fn compress_accepts_unaligned_input() {
        // Two rows of 8 pixels (two full SIMD groups per row), distinct bytes.
        let input64: Vec<u8> = (0..64u32).map(|i| i as u8).collect();
        // The same 64 input bytes at three different buffer offsets — only
        // the address of the slice changes, never its content.
        let mut big = [0xAAu8; 64 + 16];
        let mut run = |off: usize| {
            big[off..off + 64].copy_from_slice(&input64);
            let slice = &big[off..off + 64];
            let mut y = vec![0xEE; 16];
            let mut u = vec![0xEE; 8];
            let mut v = vec![0xEE; 8];
            compress_uyvx_to_i420(slice, 32, 0, 2, &mut y, &mut u, &mut v, [8, 4, 4]);
            let mut i444 = [0xEEu8; 48];
            let (fa, rest) = i444.split_at_mut(16);
            let (u444, v444) = rest.split_at_mut(16);
            convert_uyvx_to_i444(slice, 32, 0, 2, fa, u444, v444, [8, 8, 8]);
            (y, u, v, i444)
        };
        let base = run(0);
        for off in [1usize, 7, 15] {
            let got = run(off);
            assert_eq!(base.0, got.0, "i420 luma, offset {off}");
            assert_eq!(base.1, got.1, "i420 u, offset {off}");
            assert_eq!(base.2, got.2, "i420 v, offset {off}");
            assert_eq!(base.3, got.3, "i444, offset {off}");
        }
    }

    /// D-2 tail **after** multiple full SIMD groups: width 11 = two full
    /// groups (x = 0, 4) + a 3-pixel tail. Luma clips to 11 bytes per row;
    /// the complete pair (8, 9) is written, the incomplete pair (10, 11) is
    /// skipped — the SIMD groups and the clipped tail must agree.
    #[test]
    fn compress_tail_after_multiple_groups() {
        // Two rows of 11 pixels (44 bytes per row), distinct bytes.
        let input: Vec<u8> = (0..88u32).map(|i| i as u8).collect();
        let mut y = vec![0xEE; 22]; // 2 rows x 11 bytes
        let mut u = vec![0xEE; 6]; // one chroma row, ceil(11/2) = 6 samples
        let mut v = vec![0xEE; 6];
        compress_uyvx_to_i420(&input, 44, 0, 2, &mut y, &mut u, &mut v, [11, 6, 6]);
        // Luma: byte 1 of each of the 11 pixels, both rows.
        for r in 0..2u32 {
            for c in 0..11u32 {
                assert_eq!(
                    y[r as usize * 11 + c as usize],
                    input[r as usize * 44 + 4 * c as usize + 1],
                    "luma r={r} c={c}"
                );
            }
        }
        // Chroma: pairs (0,1), (2,3), (4,5), (6,7), (8,9) complete -> written
        // with the truncating >> 2 average; pair (10, 11) incomplete -> skipped.
        for (k, (&uu, &vv)) in u.iter().zip(v.iter()).enumerate().take(5) {
            let c = 2 * k;
            let sum_u = input[4 * c] as u32
                + input[4 * c + 4] as u32
                + input[44 + 4 * c] as u32
                + input[44 + 4 * c + 4] as u32;
            let sum_v = input[4 * c + 2] as u32
                + input[4 * c + 6] as u32
                + input[44 + 4 * c + 2] as u32
                + input[44 + 4 * c + 6] as u32;
            assert_eq!(uu, (sum_u >> 2) as u8, "u k={k}");
            assert_eq!(vv, (sum_v >> 2) as u8, "v k={k}");
        }
        assert_eq!(u[5], 0xEE, "incomplete pair (10, 11) must be skipped");
        assert_eq!(v[5], 0xEE, "incomplete pair (10, 11) must be skipped");
    }
}
