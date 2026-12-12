//! Video frame layout and allocation (P2-03.3).
//!
//! Ported from the pinned OBS 33.0.1 checkout:
//! `libobs/media-io/video-frame.c` + `video-frame.h` (spec S-013 R20–R26).
//!
//! Ported surface: [`video_frame_get_linesizes`] (R20, not in the public
//! header but an exported symbol of `video-frame.c`),
//! [`video_frame_get_plane_heights`] (R22), [`video_frame_init`] (R23, one
//! 32-byte-aligned block holding the planes back to back),
//! [`video_frame_free`] (R25) and [`video_frame_copy`] (R26). The inline
//! `video_frame_create`/`video_frame_destroy` helpers of the header have no
//! separate port — a [`VideoFrame`] plus these functions is the Rust
//! equivalent; a C-ABI wrapper (later subtask) exposes them.
//!
//! `format` arguments are **raw integers**, not the crate enums: the C ABI
//! accepts values outside the enumerators and R20/R22 pin their behaviour
//! (the C switch's `default` arm — nothing is written, which for
//! [`video_frame_init`] is the zero-size path, D-1). Unknown values behave
//! like [`VideoFormat::None`] (vectors `mediaconv/04`/`05` probe 26 and 99).
//!
//! Pitfalls pinned here:
//!
//! - **R21 / Q-2 (V210):** `a = (w + 47) & ~47` evaluated on `u32`
//!   (`~47 = 0xFFFFFFD0` clears bits 0-3 **and bit 5** — it is *not* a round
//!   up to a multiple of 48); `linesize[0] = ((a + 5) / 6) * 16`. The result
//!   can be **smaller** than a real V210 row (`w=49 -> 176`, a real row needs
//!   256). The expression is reproduced exactly — "fixing" it changes the
//!   plane offsets seen by C plugins.
//! - **32-bit wrap (vector `04`):** every linesize product is C `uint32`
//!   arithmetic and wraps modulo 2^32 (`w=0x40000000`, RGBA → `*4` wraps to
//!   0). The port uses explicit `wrapping_*` — the products must not be
//!   widened (S-013 §2).
//! - **D-1 / R24 (zero size):** the reference calls the allocator with 0
//!   bytes when the total frame size is 0 (NONE/unknown format, `w == 0` or
//!   `h == 0`), which aborts the process. This port MUST NOT abort:
//!   [`video_frame_init`] returns [`Err(ZeroFrameSize)`](ZeroFrameSize) and
//!   leaves the frame zeroed (data NULL, linesize 0); the conformance runner
//!   prints `result crash` for those inputs (vector `06`, last five lines).
//!
//! Allocation: one block of `sum(align32(linesize_i * height_i))` bytes via
//! [`std::alloc::alloc`] with `Layout::from_size_align(size, 32)` (S-013 §9,
//! S-001's 32-byte alignment); `data[0]` is 32-byte aligned and the planes
//! sit back to back at the aligned cumulative offsets (R23). [`video_frame_free`]
//! recovers the layout from a 32-byte bookkeeping header in front of the
//! block (the same pattern as `obs-util`'s S-001 allocator — this crate
//! stays dependency-free); the block itself is **uninitialised**, as in C.
//!
//! Verification: the unit tests below replay the committed conformance
//! vectors `mediaconv/04-linesizes`, `05-plane-heights`, `06-frame-init`,
//! `07-frame-copy` and `08-frame-free` (script → port → diff against the
//! `.expected` files) — the Done-when "size table equal for all formats"
//! plus the init/copy/free semantics.

use std::alloc::{Layout, alloc, dealloc};
use std::mem::{offset_of, size_of};

use crate::enums::{MAX_AV_PLANES, VideoFormat};

/// C `struct video_frame` (`video-frame.h`): the plane pointers and the
/// bytes-per-row of a video frame.
///
/// Byte-exact LP64 mirror (asserted below against the conformance vector
/// `mediaconv/01-enums-layouts`: size 96, `data` at 0, `linesize` at 64 —
/// exactly the first 96 bytes of `video_data`). `data[i]` is NULL or a
/// pointer into the single block [`video_frame_init`] allocated for the
/// frame; a default (zeroed) frame owns nothing.
///
/// The struct mirrors C's memcpy-able layout (the video ring of S-044
/// shallow-copies `video_data`-shaped slots), hence `Copy`. Dropping a
/// `VideoFrame` does **not** release its block — call [`video_frame_free`]
/// first (the C struct has no destructor either).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VideoFrame {
    /// C `uint8_t *data[MAX_AV_PLANES]` (offset 0). Plane `i` is NULL unless
    /// the frame's format uses it (R23).
    pub data: [*mut u8; MAX_AV_PLANES],
    /// C `uint32_t linesize[MAX_AV_PLANES]` (offset 64): bytes per row of
    /// each plane (R20); 0 for unused planes.
    pub linesize: [u32; MAX_AV_PLANES],
}

// LP64 layout assertions (conformance vector `mediaconv/01-enums-layouts`,
// `sizeof(struct video_frame)=96`, `offsetof(...,data)=0`,
// `offsetof(...,linesize)=64`).
const _: () = {
    assert!(size_of::<VideoFrame>() == 96);
    assert!(offset_of!(VideoFrame, data) == 0);
    assert!(offset_of!(VideoFrame, linesize) == 64);
};

/// Error of [`video_frame_init`] (S-013 D-1 / R24): the total frame size is
/// 0 (NONE/unknown format, `width == 0` or `height == 0`).
///
/// The C reference calls the allocator with 0 bytes here, which aborts the
/// process (the conformance vectors print `result crash`). This port returns
/// the error instead and leaves the frame zeroed — the documented deviation
/// (D-1: "MUST NOT abort").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZeroFrameSize;

// ------------------------------------------------------------- block memory
//
// One 32-byte-aligned block per frame, planes back to back (R23). The block
// carries a 32-byte header holding the plane-byte size so that
// [`video_frame_free`] can recover the `Layout` from `data[0]` alone — the
// S-001 bmem pattern (`obs-util/src/bmem.rs`), kept crate-local because
// `obs-media-io` has no dependencies. A future C-ABI wrapper routes the
// block through the shared allocator (S-001) when frames cross the boundary.

/// Bytes reserved in front of the plane block for the size header. 32 keeps
/// `data[0]` (= block + [`FRAME_HEADER`]) 32-byte aligned, since the block
/// itself is 32-aligned.
const FRAME_HEADER: usize = 32;

/// C `base_get_alignment()` (S-001-R10): 32 on every platform; the frame
/// alignment and the per-plane size rounding of R23.
const FRAME_ALIGNMENT: usize = 32;

/// Allocates a frame block for `size` plane bytes and returns the plane
/// pointer (`block + FRAME_HEADER`, 32-byte aligned). The block is
/// **uninitialised** (R23).
///
/// # Safety
/// `size` must be > 0 (the D-1 check happens in [`video_frame_init`]). The
/// returned pointer must be freed exactly once via [`frame_block_free`].
///
/// Panics on a null allocation (OOM is fatal, as in C's `bmalloc`, S-001-R03;
/// this crate has no crash hook yet).
///
/// # Panics
/// When the global allocator returns null.
unsafe fn frame_block_alloc(size: usize) -> *mut u8 {
    // SAFETY: size > 0 (caller contract) ⇒ FRAME_HEADER + size ≥ 1, and
    // FRAME_ALIGNMENT is a power of two ⇒ the layout is valid.
    let layout = Layout::from_size_align(FRAME_HEADER.wrapping_add(size), FRAME_ALIGNMENT)
        .expect("valid layout");
    // SAFETY: layout is valid; the global allocator either returns a
    // 32-aligned block of at least FRAME_HEADER + size bytes or (System)
    // aborts on OOM.
    let block = unsafe { alloc(layout) };
    assert!(!block.is_null(), "out of memory allocating a video frame");
    // SAFETY: `block` is a fresh block of at least FRAME_HEADER + size bytes;
    // FRAME_HEADER ≥ size_of::<usize>() and the block is usize-aligned, so
    // the header word is valid for one usize write.
    unsafe { (block as *mut usize).write(size) };
    // SAFETY: FRAME_HEADER is within the fresh block (size ≥ 1 ⇒ the block is
    // at least FRAME_HEADER + 1 bytes); the block is 32-aligned, so
    // block + FRAME_HEADER is too.
    unsafe { block.add(FRAME_HEADER) }
}

/// Releases a block returned by [`frame_block_alloc`]; NULL is a no-op
/// (R25: freeing an uninitialised/zeroed frame).
///
/// # Safety
/// `ptr` must be NULL or the live `data[0]` of a frame that has not been
/// freed yet (the [`VideoFrame`] invariant).
unsafe fn frame_block_free(ptr: *mut u8) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: caller contract — `ptr` is a live `data[0]` from
    // frame_block_alloc, which stored the size at ptr - FRAME_HEADER.
    let block = unsafe { ptr.sub(FRAME_HEADER) };
    // SAFETY: the header word is valid for a usize read (live block, see
    // frame_block_alloc).
    let size = unsafe { (block as *const usize).read() };
    // SAFETY: the layout matches the allocation-time layout — the size was
    // recovered from the header and the alignment is the constant 32.
    unsafe {
        dealloc(
            block,
            Layout::from_size_align(FRAME_HEADER.wrapping_add(size), FRAME_ALIGNMENT)
                .expect("valid layout"),
        );
    }
}

// ------------------------------------------------------------------- tables

/// C `HALF(size)` (`video-frame.c`): `(size + 1) / 2` in `uint32` — wraps
/// for `size == u32::MAX`, as in C.
#[must_use]
fn half(size: u32) -> u32 {
    size.wrapping_add(1) / 2
}

/// C `video_frame_get_linesizes` (`video-frame.c`, S-013 R20): fills the
/// bytes-per-row of the planes the format uses.
///
/// The caller supplies a zeroed array and **entries the format does not use
/// are not touched** (the C contract — "assumes already-zeroed array").
/// `NONE` and every value outside the enumerators write nothing (the C
/// switch's `default` arm; vectors `04` probe 26/99). All arithmetic is
/// 32-bit wrapping, exactly as the C `uint32` expressions (Q-2 / vector `04`:
/// `w=0x40000000` RGBA → `4w` wraps to 0).
pub fn video_frame_get_linesizes(linesize: &mut [u32; MAX_AV_PLANES], format: i32, width: u32) {
    match VideoFormat::try_from(format) {
        Ok(VideoFormat::Bgr3) => {
            // One plane: triple width.
            linesize[0] = width.wrapping_mul(3);
        }
        Ok(
            VideoFormat::Rgba
            | VideoFormat::Bgra
            | VideoFormat::Bgrx
            | VideoFormat::Ayuv
            | VideoFormat::R10l,
        ) => {
            // One plane: quadruple width.
            linesize[0] = width.wrapping_mul(4);
        }
        Ok(VideoFormat::P416) => {
            // Two planes: double width, quadruple width.
            linesize[0] = width.wrapping_mul(2);
            linesize[1] = width.wrapping_mul(4);
        }
        Ok(VideoFormat::I420 | VideoFormat::I422) => {
            // Three planes: full width, half width, half width.
            linesize[0] = width;
            linesize[1] = half(width);
            linesize[2] = half(width);
        }
        Ok(VideoFormat::I210 | VideoFormat::I010) => {
            // Three planes: double width, full width, full width.
            linesize[0] = width.wrapping_mul(2);
            linesize[1] = width;
            linesize[2] = width;
        }
        Ok(VideoFormat::I40a | VideoFormat::I42a) => {
            // Four planes: full width, half width, half width, full width.
            linesize[0] = width;
            linesize[1] = half(width);
            linesize[2] = half(width);
            linesize[3] = width;
        }
        Ok(VideoFormat::Yvyu | VideoFormat::Yuy2 | VideoFormat::Uyvy) => {
            // One plane: double width.
            linesize[0] = width.wrapping_mul(2);
        }
        Ok(VideoFormat::P010 | VideoFormat::P216) => {
            // Two planes: all double width.
            linesize[0] = width.wrapping_mul(2);
            linesize[1] = width.wrapping_mul(2);
        }
        Ok(VideoFormat::I412) => {
            // Three planes: all double width.
            linesize[0] = width.wrapping_mul(2);
            linesize[1] = width.wrapping_mul(2);
            linesize[2] = width.wrapping_mul(2);
        }
        Ok(VideoFormat::Ya2l) => {
            // Four planes: all double width.
            linesize[0] = width.wrapping_mul(2);
            linesize[1] = width.wrapping_mul(2);
            linesize[2] = width.wrapping_mul(2);
            linesize[3] = width.wrapping_mul(2);
        }
        Ok(VideoFormat::Y800) => {
            // One plane: full width.
            linesize[0] = width;
        }
        Ok(VideoFormat::Nv12) => {
            // Two planes: all full width.
            linesize[0] = width;
            linesize[1] = width;
        }
        Ok(VideoFormat::I444) => {
            // Three planes: all full width.
            linesize[0] = width;
            linesize[1] = width;
            linesize[2] = width;
        }
        Ok(VideoFormat::Yuva) => {
            // Four planes: all full width.
            linesize[0] = width;
            linesize[1] = width;
            linesize[2] = width;
            linesize[3] = width;
        }
        Ok(VideoFormat::V210) => {
            // One plane, Little-Endian compressed (R21 / Q-2): the C
            // "aligns" the width with `a = (w + 47) & ~47` in u32 —
            // `~47 = 0xFFFFFFD0` clears bits 0-3 AND bit 5, so this is NOT a
            // round up to a multiple of 48 — then `((a + 5) / 6) * 16`. The
            // result can be smaller than a real V210 row (w=49 → 176, a real
            // row needs 256); reproduce the expression exactly.
            let a = width.wrapping_add(47) & !47u32;
            // `(a + 5) / 6 * 16` in C `uint32_t` wraps mod 2^32; the `* 16`
            // overflows u32 for a >= 0x60000000, so use wrapping_mul to match
            // C (a debug build would otherwise panic where C wraps).
            linesize[0] = (a.wrapping_add(5) / 6).wrapping_mul(16);
        }
        // C `default: case VIDEO_FORMAT_NONE: break;` — nothing is written.
        Ok(VideoFormat::None) | Err(_) => {}
    }
}

/// C `video_frame_get_plane_heights` (`video-frame.c`, S-013 R22): fills the
/// row counts of the planes the format uses.
///
/// Same contract as [`video_frame_get_linesizes`]: zeroed array in, unused
/// entries untouched, `NONE`/unknown write nothing. Only I420/I010/NV12/
/// P010/I40A subsample vertically (`HALF`); the 4:2:2 formats keep full
/// height.
pub fn video_frame_get_plane_heights(heights: &mut [u32; MAX_AV_PLANES], format: i32, height: u32) {
    match VideoFormat::try_from(format) {
        Ok(VideoFormat::I420 | VideoFormat::I010) => {
            // Three planes: full height, half height, half height.
            heights[0] = height;
            heights[1] = half(height);
            heights[2] = half(height);
        }
        Ok(VideoFormat::Nv12 | VideoFormat::P010) => {
            // Two planes: full height, half height.
            heights[0] = height;
            heights[1] = half(height);
        }
        Ok(
            VideoFormat::Y800
            | VideoFormat::Yvyu
            | VideoFormat::Yuy2
            | VideoFormat::Uyvy
            | VideoFormat::Rgba
            | VideoFormat::Bgra
            | VideoFormat::Bgrx
            | VideoFormat::Bgr3
            | VideoFormat::Ayuv
            | VideoFormat::V210
            | VideoFormat::R10l,
        ) => {
            // One plane: full height.
            heights[0] = height;
        }
        Ok(VideoFormat::I444 | VideoFormat::I422 | VideoFormat::I210 | VideoFormat::I412) => {
            // Three planes: all full height.
            heights[0] = height;
            heights[1] = height;
            heights[2] = height;
        }
        Ok(VideoFormat::I40a) => {
            // Four planes: full height, half height, half height, full height.
            heights[0] = height;
            heights[1] = half(height);
            heights[2] = half(height);
            heights[3] = height;
        }
        Ok(VideoFormat::I42a | VideoFormat::Yuva | VideoFormat::Ya2l) => {
            // Four planes: all full height.
            heights[0] = height;
            heights[1] = height;
            heights[2] = height;
            heights[3] = height;
        }
        Ok(VideoFormat::P216 | VideoFormat::P416) => {
            // Two planes: all full height.
            heights[0] = height;
            heights[1] = height;
        }
        // C `default: case VIDEO_FORMAT_NONE: return;` — nothing is written.
        Ok(VideoFormat::None) | Err(_) => {}
    }
}

// ------------------------------------------------------------ init / free

/// C `video_frame_init` (`video-frame.c`, S-013 R23): allocates the frame.
///
/// Zeroes `frame` first (the C `memset`), computes the linesizes (R20) and
/// plane heights (R22), then allocates **one** block of
/// `sum(align32(linesize_i * height_i))` bytes over the planes with a
/// non-zero linesize **and** a non-zero height. `data[0]` is the 32-byte-
/// aligned block (uninitialised), `data[i] = data[0] + sum_{j<i}
/// align32(size_j)`, and the listed planes carry their linesizes; every
/// other `data[]` stays NULL and every other `linesize[]` 0.
///
/// `format` is a raw integer (see the module docs). Returns
/// [`Err(ZeroFrameSize)`](ZeroFrameSize) without allocating when the total
/// size is 0 (D-1 / R24 — the C aborts the allocator here); the frame is
/// left zeroed. The C NULL-frame no-op lives in the future C-ABI wrapper
/// (`&mut VideoFrame` is never NULL here).
///
/// # Errors
/// [`ZeroFrameSize`] when the frame size is 0 (NONE/unknown format, zero
/// width or zero height); the frame is zeroed, nothing is allocated.
pub fn video_frame_init(
    frame: &mut VideoFrame,
    format: i32,
    width: u32,
    height: u32,
) -> Result<(), ZeroFrameSize> {
    // C: memset(frame, 0, sizeof(struct video_frame)) — also the state the
    // frame is left in on the D-1 error path.
    *frame = VideoFrame::default();

    let mut linesizes = [0u32; MAX_AV_PLANES];
    let mut heights = [0u32; MAX_AV_PLANES];
    video_frame_get_linesizes(&mut linesizes, format, width);
    video_frame_get_plane_heights(&mut heights, format, height);

    // C: size = sum over listed planes of align32(linesize * height), in
    // size_t; offsets[i] = the cumulative size after plane i (the C stores
    // it there and reads offsets[i - 1] for plane i).
    let mut size = 0usize;
    let mut offsets = [0usize; MAX_AV_PLANES];
    for i in 0..MAX_AV_PLANES {
        if linesizes[i] == 0 || heights[i] == 0 {
            continue;
        }
        // C: (size_t)linesizes[i] * (size_t)heights[i] — a 64-bit product of
        // two u32 (exact on the LP64 target of S-013 §2), rounded up to the
        // allocator alignment.
        let plane_size = (linesizes[i] as usize) * (heights[i] as usize);
        let plane_size = (plane_size + FRAME_ALIGNMENT - 1) & !(FRAME_ALIGNMENT - 1);
        size = size.wrapping_add(plane_size);
        offsets[i] = size;
    }

    if size == 0 {
        // D-1 / R24: the reference calls the allocator with 0 bytes (fatal);
        // this port returns the error and leaves the frame zeroed.
        return Err(ZeroFrameSize);
    }

    // SAFETY: size > 0 (checked above), so frame_block_alloc's precondition
    // holds; the returned block is live and 32-byte aligned.
    let block = unsafe { frame_block_alloc(size) };
    frame.data[0] = block;
    frame.linesize[0] = linesizes[0];

    for i in 1..MAX_AV_PLANES {
        if linesizes[i] == 0 || heights[i] == 0 {
            continue;
        }
        // SAFETY: offsets[i - 1] is the sum of the aligned sizes of planes
        // 0..i-1, hence ≤ size - align32(plane_size_i) < size, so
        // block + offsets[i - 1] is inside the allocation.
        frame.data[i] = unsafe { block.add(offsets[i - 1]) };
        frame.linesize[i] = linesizes[i];
    }
    Ok(())
}

/// C `video_frame_free` (`video-frame.h` inline, S-013 R25): releases the
/// block (`data[0]`) and zeroes the whole struct. A zeroed frame (NULL
/// `data[0]`) stays zeroed — the C `bfree(NULL)` no-op. The C NULL-frame
/// case lives in the future C-ABI wrapper (`&mut VideoFrame` is never NULL
/// here); vector `08` pins `frame_free zeroed=1` plus the NULL no-ops.
pub fn video_frame_free(frame: &mut VideoFrame) {
    // SAFETY: frame.data[0] is NULL or the live block of a frame that has
    // not been freed yet (the VideoFrame invariant); frame_block_free(NULL)
    // is a no-op.
    unsafe { frame_block_free(frame.data[0]) };
    *frame = VideoFrame::default();
}

/// C `video_frame_copy` (`video-frame.c`, S-013 R26): copies the planes of
/// `format`/`height` from `src` to `dst`.
///
/// The plane set depends **only** on `format` and `height` (R22 heights),
/// not on what the frames were created for (vector `07` case 8). For every
/// plane `i` with `heights[i] != 0`:
///
/// - `src.linesize[i] == dst.linesize[i]`: one block copy of
///   `src.linesize[i] * heights[i]` bytes (the C `uint32` product — wrapping,
///   as in C);
/// - otherwise row by row: `min(src.linesize[i], dst.linesize[i])` bytes per
///   row from `src.data[i] + y * src.linesize[i]` to `dst.data[i] + y *
///   dst.linesize[i]` — destination bytes beyond that count are not touched.
///
/// `height == 0` copies nothing.
///
/// # Preconditions (the C contract — out-of-contract use is not specified,
/// like D-2)
/// Both frames' plane `i` must cover `heights[i]` rows at their own
/// linesizes (i.e. the frames were initialised for at least this geometry),
/// and `dst` and `src` must not alias (C `memcpy`). Planes with a zero
/// linesize copy zero bytes and are skipped.
pub fn video_frame_copy(dst: &mut VideoFrame, src: &VideoFrame, format: i32, height: u32) {
    let mut heights = [0u32; MAX_AV_PLANES];
    video_frame_get_plane_heights(&mut heights, format, height);

    for (i, &rows) in heights.iter().enumerate() {
        if rows == 0 {
            continue;
        }
        let (src_ls, dst_ls) = (src.linesize[i], dst.linesize[i]);
        if src_ls == dst_ls {
            // C: memcpy(dst, src, src->linesize[i] * heights[i]) — the
            // product is uint32 (wraps), one block.
            let n = src_ls.wrapping_mul(rows) as usize;
            if n == 0 {
                // C copies zero bytes (also covers the NULL-plane case).
                continue;
            }
            // SAFETY: precondition — both planes cover `heights[i]` rows at
            // linesize `src_ls`, so `n = src_ls * heights[i]` bytes are valid
            // to read from `src` and write to `dst`; dst and src do not
            // alias (precondition, C memcpy contract).
            unsafe { std::ptr::copy_nonoverlapping(src.data[i], dst.data[i], n) };
        } else {
            // Linesizes differ: row-by-row, min(src, dst) bytes per row; the
            // C multiplies the row offsets in size_t.
            let n = src_ls.min(dst_ls) as usize;
            if n == 0 {
                // C copies zero bytes per row (also covers the NULL case).
                continue;
            }
            for y in 0..rows {
                // SAFETY: precondition — each plane covers `heights[i]` rows
                // at its own linesize, and the copy stays within min(src,
                // dst) bytes of each row; the row offsets
                // linesize * y < size_t are inside the planes (precondition).
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        src.data[i].add(src_ls as usize * y as usize),
                        dst.data[i].add(dst_ls as usize * y as usize),
                        n,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ------------------------------------------------------ mini script runner
    //
    // Replays the frame-related commands of the committed mediaconv scripts
    // (test/conformance/scripts/mediaconv/) through the port and formats the
    // output exactly like the C reference runner
    // (test/conformance/gen/mediaconv_runner.c): the tests below diff the
    // result against the committed .expected vectors. Only the commands used
    // by scripts 04–08 are implemented (linesizes, heights, frame_init,
    // frame_fill, frame_copy, frame_dump, frame_free, plus the `forked`
    // prefix: a command whose result is `Err` prints `result crash`, the
    // vector form of the C allocator abort — D-1).

    const VECTOR_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/conformance");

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
    fn uval(tok: &str) -> u32 {
        let (tok, radix) = match tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
            Some(rest) => (rest, 16),
            None => (tok, 10),
        };
        u64::from_str_radix(tok, radix).expect("uval") as u32
    }

    /// C `ival` (strtoll base 0) truncated to i32, as the runner does.
    fn ival(tok: &str) -> i32 {
        let (tok, radix) = match tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
            Some(rest) => (rest, 16),
            None => (tok, 10),
        };
        i64::from_str_radix(tok, radix).expect("ival") as i32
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

    fn hex_rows(data: &[u8], linesize: usize, rows: u32) -> String {
        let mut out = String::new();
        for r in 0..rows {
            if r > 0 {
                out.push(' ');
            }
            // C script_print_hex: an empty row prints "-".
            if linesize == 0 {
                out.push('-');
                continue;
            }
            let row = &data[r as usize * linesize..][..linesize];
            for b in row {
                out.push_str(&format!("{b:02x}"));
            }
        }
        out
    }

    /// Runs one frame-related command, appending its runner output to `out`.
    /// Returns `Err(())` for the D-1 crash path (zero-size init — only the
    /// `forked` lines use it; see [`replay`]).
    fn exec(frames: &mut [VideoFrame; 8], argv: &[String], out: &mut String) -> Result<(), ()> {
        let cmd = argv[0].as_str();
        match cmd {
            "linesizes" => {
                let mut ls = [0u32; MAX_AV_PLANES];
                video_frame_get_linesizes(&mut ls, ival(&argv[1]), uval(&argv[2]));
                out.push_str(&format!("linesizes fmt={} w={}:", argv[1], argv[2]));
                for v in ls {
                    out.push_str(&format!(" {v}"));
                }
                out.push('\n');
            }
            "heights" => {
                let mut h = [0u32; MAX_AV_PLANES];
                video_frame_get_plane_heights(&mut h, ival(&argv[1]), uval(&argv[2]));
                out.push_str(&format!("heights fmt={} h={}:", argv[1], argv[2]));
                for v in h {
                    out.push_str(&format!(" {v}"));
                }
                out.push('\n');
            }
            "frame_init" => {
                let id: usize = argv[1].parse().expect("frame id");
                let fmt = ival(&argv[2]);
                let w = uval(&argv[3]);
                let h = uval(&argv[4]);
                match video_frame_init(&mut frames[id], fmt, w, h) {
                    Ok(()) => print_frame_init(id, &frames[id], out),
                    // D-1: the C child aborts in the allocator; the runner
                    // reports `result crash` (vector 06, last five lines).
                    Err(ZeroFrameSize) => {
                        out.push_str("result crash\n");
                        return Err(());
                    }
                }
            }
            "frame_fill" => {
                let id: usize = argv[1].parse().expect("frame id");
                let fmt = ival(&argv[2]);
                let h = uval(&argv[3]);
                let seq = argv[4] == "seq";
                let v: u32 = uval(&argv[5]);
                let mut heights = [0u32; MAX_AV_PLANES];
                video_frame_get_plane_heights(&mut heights, fmt, h);
                for (p, &rows) in heights.iter().enumerate() {
                    if rows == 0 || frames[id].data[p].is_null() {
                        continue;
                    }
                    let n = (frames[id].linesize[p] as usize) * (rows as usize);
                    // SAFETY: the runner contract (vector 07) — every filled
                    // plane covers `rows` rows at its linesize (the frame
                    // was initialised for at least this geometry); the fill
                    // writes exactly linesize * rows bytes, as the C runner
                    // does.
                    let plane = unsafe { std::slice::from_raw_parts_mut(frames[id].data[p], n) };
                    for (i, b) in plane.iter_mut().enumerate() {
                        // C: (uint8_t)(seq ? v + p * 64 + i : v) — unsigned
                        // arithmetic, truncated to u8.
                        *b = if seq {
                            v.wrapping_add((p as u32).wrapping_mul(64))
                                .wrapping_add(i as u32) as u8
                        } else {
                            v as u8
                        };
                    }
                }
            }
            "frame_dump" => {
                let id: usize = argv[1].parse().expect("frame id");
                let fmt = ival(&argv[2]);
                let h = uval(&argv[3]);
                let mut heights = [0u32; MAX_AV_PLANES];
                video_frame_get_plane_heights(&mut heights, fmt, h);
                for (p, &rows) in heights.iter().enumerate() {
                    if rows == 0 || frames[id].data[p].is_null() {
                        continue;
                    }
                    let ls = frames[id].linesize[p] as usize;
                    let n = ls * (rows as usize);
                    // SAFETY: same runner contract as frame_fill — the plane
                    // covers `rows` rows at linesize ls.
                    let plane = unsafe { std::slice::from_raw_parts(frames[id].data[p], n) };
                    out.push_str(&format!(
                        "frame {id} plane {p} ls={} rows={}: ",
                        frames[id].linesize[p], rows
                    ));
                    out.push_str(&hex_rows(plane, ls, rows));
                    out.push('\n');
                }
            }
            "frame_copy" => {
                let dst: usize = argv[1].parse().expect("frame id");
                let src: usize = argv[2].parse().expect("frame id");
                let fmt = ival(&argv[3]);
                let h = uval(&argv[4]);
                // Snapshot the source (VideoFrame is Copy) so the borrow
                // checker accepts dst == src; the scripts never alias, and
                // the snapshot matches C's memcpy-from-self semantics.
                let src_frame = frames[src];
                video_frame_copy(&mut frames[dst], &src_frame, fmt, h);
                out.push_str("frame_copy done\n");
            }
            "frame_free" => {
                let id: usize = argv[1].parse().expect("frame id");
                video_frame_free(&mut frames[id]);
                let clean = (0..MAX_AV_PLANES)
                    .all(|i| frames[id].data[i].is_null() && frames[id].linesize[i] == 0);
                out.push_str(&format!("frame_free zeroed={}\n", usize::from(clean)));
                // The C runner also exercises video_frame_free(NULL) and
                // video_frame_init(NULL, ...) here ("null-frame ok"). The
                // Rust safe API has no NULL frame; that no-op belongs to the
                // future C-ABI wrapper (documented on video_frame_init/free).
                out.push_str("null-frame ok\n");
            }
            other => panic!("script: unsupported command '{other}'"),
        }
        Ok(())
    }

    fn print_frame_init(id: usize, frame: &VideoFrame, out: &mut String) {
        let aligned32 = if frame.data[0].is_null() {
            -1
        } else {
            i32::from((frame.data[0] as usize & 31) == 0)
        };
        out.push_str(&format!("frame {id} aligned32={aligned32} linesize:"));
        for v in frame.linesize {
            out.push_str(&format!(" {v}"));
        }
        out.push_str(" offsets:");
        for i in 0..MAX_AV_PLANES {
            match frame.data[i] {
                // C: (long long)(data[i] - data[0]) — the byte offset.
                ptr if !ptr.is_null() => {
                    out.push_str(&format!(" {}", (ptr as usize) - (frame.data[0] as usize)))
                }
                _ => out.push_str(" -"),
            }
        }
        out.push('\n');
    }

    /// Replays a script end to end and returns the runner output.
    ///
    /// A `forked` command whose result is `Err` prints `result crash` and the
    /// script continues (the C runner's fork/crash handling — the D-1 lines
    /// of script 06). A **non-forked** `Err` would abort the C process (the
    /// allocator crash kills the runner); no committed script uses one, and
    /// the port panics here to keep that faithful.
    fn replay(script_name: &str) -> String {
        let script = read_script(script_name);
        let mut frames: [VideoFrame; 8] = [VideoFrame::default(); 8];
        let mut out = String::new();
        for line in script.lines() {
            let argv = tokenize(line);
            if argv.is_empty() {
                continue;
            }
            let (forked, argv) = match argv[0].as_str() {
                "forked" => (true, argv[1..].to_vec()),
                _ => (false, argv),
            };
            if let Err(()) = exec(&mut frames, &argv, &mut out) {
                assert!(
                    forked,
                    "line '{line}': a non-forked zero-size init would abort the C process — no committed script does this"
                );
            }
        }
        out
    }

    fn assert_replays(script_name: &str) {
        let got = replay(script_name);
        let want = read_expected(script_name);
        assert_eq!(got, want, "script {script_name} diverges from the C vector");
    }

    // ------------------------------------------------------------- the tests

    /// Done-when (P2-03.3): the linesize table (R20, incl. the Q-2 V210
    /// expression and the 32-bit wrap probes) equals the C vector for every
    /// format the script probes (0..26 + 99; widths 6, 5, 0 and the V210
    /// sweep 0..1920).
    #[test]
    fn linesizes_match_vector_04() {
        assert_replays("04-linesizes");
    }

    /// Done-when (P2-03.3): the plane-height table (R22) equals the C
    /// vector for every format (0..26 + 99; heights 4, 5, 0, 1).
    #[test]
    fn plane_heights_match_vector_05() {
        assert_replays("05-plane-heights");
    }

    /// R23/R24: the init layout (linesizes, 32-byte-aligned single block,
    /// cumulative plane offsets) and the D-1 `result crash` cases equal the
    /// C vector.
    #[test]
    fn frame_init_matches_vector_06() {
        assert_replays("06-frame-init");
    }

    /// R26: the copy semantics (block copy on equal linesizes, row-wise
    /// min-linesize otherwise, height-driven plane set, `h == 0` no-op)
    /// equal the C vector.
    #[test]
    fn frame_copy_matches_vector_07() {
        assert_replays("07-frame-copy");
    }

    /// R25: free zeroes the whole struct (and the NULL no-ops are the
    /// wrapper's — see the runner comment).
    #[test]
    fn frame_free_matches_vector_08() {
        assert_replays("08-frame-free");
    }

    /// The `video_frame` layout mirror matches vector 01 (the compile-time
    /// asserts above pin it; this checks the same three lines of the
    /// committed vector, now that P2-03.3 owns the struct).
    #[test]
    fn video_frame_layout_matches_vector_01() {
        let v = read_expected("01-enums-layouts");
        let get = |key: &str| {
            v.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .unwrap_or_else(|| panic!("vector 01 has no '{key}=' line"))
                .parse::<usize>()
                .expect("decimal")
        };
        assert_eq!(size_of::<VideoFrame>(), get("sizeof(struct video_frame)"));
        assert_eq!(
            offset_of!(VideoFrame, data),
            get("offsetof(struct video_frame,data)")
        );
        assert_eq!(
            offset_of!(VideoFrame, linesize),
            get("offsetof(struct video_frame,linesize)")
        );
        assert_eq!(
            (
                size_of::<VideoFrame>(),
                offset_of!(VideoFrame, data),
                offset_of!(VideoFrame, linesize)
            ),
            (96, 0, 64)
        );
    }

    /// D-1 / R24 pinned directly: every zero-size combination returns
    /// `Err(ZeroFrameSize)` and leaves the frame zeroed (no abort, no
    /// allocation).
    #[test]
    fn zero_size_init_is_an_error_not_an_abort() {
        for (fmt, w, h) in [
            (0, 4, 4),  // NONE
            (26, 4, 4), // unknown enumerator
            (99, 4, 4), // unknown
            (1, 0, 4),  // zero width
            (1, 4, 0),  // zero height
            (6, 0, 0),  // RGBA, both zero
            (24, 0, 4), // V210, zero width
        ] {
            let mut frame = VideoFrame::default();
            // Pre-fill with a sentinel to prove init zeroes on the error path.
            frame.data[0] = std::ptr::NonNull::dangling().as_ptr();
            frame.linesize[3] = 7;
            let r = video_frame_init(&mut frame, fmt, w, h);
            assert_eq!(r, Err(ZeroFrameSize), "fmt {fmt} {w}x{h}");
            assert!(frame.data.iter().all(|p| p.is_null()), "fmt {fmt} {w}x{h}");
            assert!(frame.linesize.iter().all(|&v| v == 0), "fmt {fmt} {w}x{h}");
        }
    }

    /// R25 pinned directly: free on a zeroed frame is a no-op (NULL
    /// `data[0]`), free after init zeroes the struct.
    #[test]
    fn free_zeroes_and_tolerates_zeroed() {
        let mut frame = VideoFrame::default();
        video_frame_free(&mut frame); // zeroed frame: nothing to free
        assert!(frame.data.iter().all(|p| p.is_null()));
        assert!(frame.linesize.iter().all(|&v| v == 0));

        video_frame_init(&mut frame, 1, 8, 8).expect("I420 8x8 allocates");
        video_frame_free(&mut frame);
        assert!(frame.data.iter().all(|p| p.is_null()));
        assert!(frame.linesize.iter().all(|&v| v == 0));
    }

    /// R21 / Q-2 pinned directly (the vector 04 diff covers the same
    /// values; these make the pitfall explicit): `a = (w + 47) & ~47` in
    /// u32, `((a + 5) / 6) * 16` — and the wrap for huge widths.
    #[test]
    fn v210_linesize_quirk() {
        let ls = |w: u32| {
            let mut out = [0u32; MAX_AV_PLANES];
            video_frame_get_linesizes(&mut out, 24, w);
            out[0]
        };
        assert_eq!(ls(0), 0);
        assert_eq!(ls(1), 48); // a = (1+47) & ~47 = 48 & 0xFFFFFFD0 = 16
        assert_eq!(ls(47), 224); // a = (47+47) & ~47 = 94 & 0xFFFFFFD0 = 80
        assert_eq!(ls(48), 224); // a = 95 & 0xFFFFFFD0 = 80
        assert_eq!(ls(49), 176); // a = 96 & 0xFFFFFFD0 = 64 — a real 49-px row needs 256
        assert_eq!(ls(96), 352); // a = 143 & 0xFFFFFFD0 = 128
        assert_eq!(ls(97), 384); // a = 144 & 0xFFFFFFD0 = 144
        assert_eq!(ls(1920), 5120); // a = 1920 (already aligned by the mask)
    }

    /// The 32-bit wrap of the linesize products (vector 04, last two
    /// lines): `0x40000000 * 4` wraps to 0, `0x3fffffff * 4` to 0xFFFFFFFC.
    #[test]
    fn linesize_products_wrap_in_u32() {
        let mut out = [0u32; MAX_AV_PLANES];
        video_frame_get_linesizes(&mut out, 6, 0x4000_0000);
        assert_eq!(out[0], 0);
        video_frame_get_linesizes(&mut out, 6, 0x3fff_ffff);
        assert_eq!(out[0], 4_294_967_292);
    }

    /// V210 linesize `((a + 5) / 6) * 16` (a = `(w + 47) & ~47`) is computed
    /// in C `uint32_t` and wraps mod 2^32; the `* 16` overflows u32 for
    /// a >= 0x60000000. A debug build must wrap, not panic (R21/Q-2).
    /// Witnesses verified against the C expression.
    #[test]
    fn v210_linesize_wraps_in_u32() {
        let mut out = [0u32; MAX_AV_PLANES];
        // a = 0x60000000, q = 2^28, q*16 = 2^32 -> 0 (C wraps).
        video_frame_get_linesizes(&mut out, 24, 0x6000_0000);
        assert_eq!(out[0], 0);
        // a = 0xFFFFFFD0, q = 715827875, q*16 = 11453246000 mod 2^32 = 2863311408.
        video_frame_get_linesizes(&mut out, 24, 0xFFFF_FFA1);
        assert_eq!(out[0], 2_863_311_408);
    }

    /// R20/R22 contract: unlisted entries are not touched (the caller
    /// supplies zeros; the C function writes only the format's planes).
    #[test]
    fn tables_do_not_touch_unlisted_entries() {
        let mut ls = [7u32; MAX_AV_PLANES]; // sentinel everywhere
        video_frame_get_linesizes(&mut ls, 1, 6); // I420: planes 0..2
        assert_eq!(ls, [6, 3, 3, 7, 7, 7, 7, 7]);
        let mut h = [9u32; MAX_AV_PLANES];
        video_frame_get_plane_heights(&mut h, 2, 4); // NV12: planes 0..1
        assert_eq!(h, [4, 2, 9, 9, 9, 9, 9, 9]);
        // NONE / unknown: nothing at all.
        video_frame_get_linesizes(&mut ls, 0, 6);
        assert_eq!(ls, [6, 3, 3, 7, 7, 7, 7, 7]);
        video_frame_get_linesizes(&mut ls, 99, 6);
        assert_eq!(ls, [6, 3, 3, 7, 7, 7, 7, 7]);
    }

    /// R23 pinned directly: the single block is 32-aligned and the planes
    /// sit at the cumulative aligned offsets (I420 6x5 → 30→32, 9→32,
    /// 9→32; offsets 0/32/64 — the spec's worked example).
    #[test]
    fn init_single_block_layout_i420_6x5() {
        let mut frame = VideoFrame::default();
        video_frame_init(&mut frame, 1, 6, 5).expect("allocates");
        assert_eq!(frame.data[0] as usize % 32, 0);
        assert_eq!(frame.linesize[..3], [6, 3, 3]);
        assert!(frame.linesize[3..].iter().all(|&v| v == 0));
        let base = frame.data[0] as usize;
        assert_eq!((frame.data[1] as usize) - base, 32);
        assert_eq!((frame.data[2] as usize) - base, 64);
        assert!(frame.data[3..].iter().all(|p| p.is_null()));
        video_frame_free(&mut frame);
    }
}
