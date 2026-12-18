//! P2-22.1 — the encoder packet (S-041 §3.3), ported from
//! `libobs/obs-encoder.h` (`struct encoder_packet`, `enum obs_encoder_type`)
//! and the refcount functions of `libobs/obs-encoder.c`
//! (`obs_encoder_packet_create_instance` / `_ref` / `_release`).
//!
//! # Layout (the P2-22.1 done-when)
//!
//! [`EncoderPacket`] is the `#[repr(C)]` mirror of `struct encoder_packet`;
//! its size and every field offset are pinned twice:
//!
//! - by the compile-time assertions at the bottom of this module (LP64), and
//! - by the C-generated conformance vector
//!   `test/conformance/vectors/nal/23-packet-layout.expected` (the nal
//!   runner's `layout` command: `sizeof` + all 14 `offsetof`s), which
//!   `tests/packet_layout.rs` compares field by field.
//!
//! # The reference-counted data block (S-041 §3.3)
//!
//! "`data` of packets handed to output callbacks is **reference counted**: a
//! block with a `long` counter in front". The C allocates
//! `bmalloc(size + sizeof(long))`, points `data` at the 8 bytes *after* the
//! block start (`dst->data = (void *)(p_refs + 1)`) and keeps the `long`
//! counter in front of it; `ref` increments the counter, `release` decrements
//! it and `bfree`s the block at zero, then zeroes the packet struct. The port
//! reproduces the block layout exactly ([`REFS_SIZE`] bytes of counter, then
//! the payload) on the S-001 bmem allocator ([`obs_util::bmem`]), so a block
//! built by either side is interchangeable at the `data`-pointer level:
//!
//! ```text
//!  bmalloc block:  [ long refs ][ payload: size bytes ]
//!                        ^               ^
//!   ((long *)data) - 1  |          packet->data
//! ```
//!
//! The safe owner is [`PacketData`] (clone = C `ref`, drop = C `release`);
//! the C-faithful raw-pointer functions ([`create_instance`], [`ref_packet`],
//! [`release_packet`]) back the P4-22 FFI surface.
//!
//! # Unsafe justification (ADR 0005 rule 1)
//!
//! `unsafe` is confined to this module and is bounded by the block invariant
//! ("`data` = block start + [`REFS_SIZE`], the counter is the [`REFS_SIZE`]
//! bytes in front, the block came from [`obs_util::bmem::bmalloc_raw`]"):
//! the C ABI takes and returns bare `struct encoder_packet *`s, so the raw
//! functions must too. Every dereference below relies only on that invariant
//! (stated per block); the safe [`PacketData`] API upholds it by construction
//! and is the recommended surface for crate-internal use.

use core::ffi::c_void;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::mem::{offset_of, size_of};

use obs_util::bmem::{bfree_raw, bmalloc_raw};

/// C: `enum obs_encoder_type` (obs-encoder.h) — a C enum, `int`-sized (4
/// bytes on the LP64 targets; pinned by the layout assertions + vector).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EncoderType {
    /// `OBS_ENCODER_AUDIO` — the encoder provides an audio codec.
    #[default]
    Audio = 0,
    /// `OBS_ENCODER_VIDEO` — the encoder provides a video codec.
    Video = 1,
}

/// C: `struct encoder_packet` (obs-encoder.h) — the encoder output packet.
///
/// Field order and types mirror the C struct exactly (the C field `type` is
/// `encoder_type` here — `type` is a Rust keyword). The struct itself holds
/// no refcount: the counter lives in the [`REFS_SIZE`] bytes in front of
/// [`EncoderPacket::data`] (see the module docs).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EncoderPacket {
    /// C: `uint8_t *data` — the packet payload. When the packet was created
    /// by [`create_instance`] (or is owned by a [`PacketData`]), this points
    /// at the payload of a reference-counted bmalloc block; otherwise it is
    /// an encoder-plugin-owned buffer (never freed by `release` semantics
    /// unless it is a refcount block — the C has the same split).
    pub data: *mut u8,
    /// C: `size_t size` — the packet size in bytes.
    pub size: usize,
    /// C: `int64_t pts` — the presentation timestamp.
    pub pts: i64,
    /// C: `int64_t dts` — the decode timestamp.
    pub dts: i64,
    /// C: `int32_t timebase_num` — the timebase numerator.
    pub timebase_num: i32,
    /// C: `int32_t timebase_den` — the timebase denominator (the only part
    /// `dts_us` uses — S-041 §6, Q-1).
    pub timebase_den: i32,
    /// C: `enum obs_encoder_type type` — the encoder type.
    pub encoder_type: EncoderType,
    /// C: `bool keyframe` — is a keyframe.
    pub keyframe: bool,
    /// C: `int64_t dts_usec` — DTS in microseconds (computed by
    /// [`crate::packet_path`] / [`crate::timestamps`], R08).
    pub dts_usec: i64,
    /// C: `int64_t sys_dts_usec` — system DTS in microseconds (R08).
    pub sys_dts_usec: i64,
    /// C: `int priority` — the packet priority.
    pub priority: i32,
    /// C: `int drop_priority` — the dropped-packet priority.
    pub drop_priority: i32,
    /// C: `size_t track_idx` — the audio/video track index (outputs).
    pub track_idx: usize,
    /// C: `obs_encoder_t *encoder` — the encoder the packet originated
    /// from. Opaque here (the encoder object is P4-22); carried along so the
    /// output can find the encoder index (`get_encoder_index`).
    pub encoder: *mut c_void,
}

/// The size of the reference counter in front of the payload — C:
/// `sizeof(long)`, 8 bytes on the LP64 reference targets (the S-041 §3.3
/// "8 bytes before `data`"). The block layout is pinned by
/// `tests/packet_layout.rs` (the `data - REFS_SIZE` round trip) and by the
/// §3.3 behaviour tests below.
pub const REFS_SIZE: usize = size_of::<usize>();

/// The reference-counted packet data block: a bmalloc block
/// `[long refs][payload]` (S-041 §3.3), the safe owner behind
/// [`EncoderPacket::data`].
///
/// - [`PacketData::new`] is `obs_encoder_packet_create_instance`'s
///   allocation (counter = 1, payload copied).
/// - [`Clone`] is `obs_encoder_packet_ref`'s counter increment (the struct
///   copy itself is the caller's `*dst = *src`).
/// - [`Drop`] is `obs_encoder_packet_release`'s decrement + free-at-zero.
pub struct PacketData {
    /// The bmalloc block start (`[refs][payload]`); `data` is
    /// `block + REFS_SIZE`.
    block: NonNull<u8>,
    size: usize,
}

// SAFETY: (module invariant) the block is refcounted through an
// `AtomicUsize`, so concurrent clone/drop is value-safe; the payload is
// immutable while the block is alive (the C hands the same guarantee — the
// buffer is only written before the first `create_instance`). Ownership
// transfer across threads is the design (the C moves packets between the
// video thread and the output under its mutexes).
unsafe impl Send for PacketData {}
// SAFETY: as above — shared access goes through the atomic counter and the
// immutable payload; no `&mut` aliasing exists inside the block.
unsafe impl Sync for PacketData {}

impl PacketData {
    /// Allocates a fresh block with counter = 1 and copies `bytes` into the
    /// payload (C: `obs_encoder_packet_create_instance`'s
    /// `bmalloc(src->size + sizeof(long))` + `*p_refs = 1` + `memcpy`).
    ///
    /// A zero-length payload is allowed (the block is still
    /// `REFS_SIZE + size` > 0 bytes, so `bmalloc`'s zero-size fatality
    /// (S-001 R02) is never hit — the C has the same shape).
    #[must_use]
    pub fn new(bytes: &[u8]) -> Self {
        let size = bytes.len();
        // SAFETY: `REFS_SIZE + size >= REFS_SIZE > 0`, so bmalloc_raw cannot
        // take its zero-size path; OOM is fatal by contract (S-001 R03) and
        // never returns NULL.
        let block = unsafe { bmalloc_raw(REFS_SIZE + size) };
        // SAFETY: `block` is a fresh, exclusively-owned live bmalloc block of
        // `REFS_SIZE + size` bytes; the first `REFS_SIZE` bytes are valid
        // `usize`-aligned storage for the counter, the rest is the payload
        // area. The counter write happens before any other thread can see
        // the block (it is not shared yet).
        unsafe {
            core::ptr::write(block as *mut AtomicUsize, AtomicUsize::new(1));
            if size > 0 {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), block.add(REFS_SIZE), size);
            }
        }
        // SAFETY: bmalloc_raw never returns NULL (OOM is fatal, S-001 R03).
        Self {
            block: NonNull::new(block).expect("bmalloc_raw never returns NULL"),
            size,
        }
    }

    /// The payload pointer — the value an [`EncoderPacket::data`] carries for
    /// a refcounted packet (C: `dst->data = (void *)(p_refs + 1)`).
    #[must_use]
    pub fn data_ptr(&self) -> *mut u8 {
        // SAFETY: the block invariant — the payload area starts at
        // `block + REFS_SIZE` and is `size` bytes long. The pointer is only
        // handed out for reading (`as_slice`) or as the `data` field value
        // (the C's split-ownership contract).
        unsafe { self.block.as_ptr().add(REFS_SIZE) }
    }

    /// The payload length in bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.size
    }

    /// True when the payload is empty (payload of length 0).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// The payload as a slice (immutable — the block is write-once at
    /// creation, shared afterwards).
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: the block invariant — `data_ptr()` is valid and aligned
        // for `usize` reads; the payload holds `size` initialized bytes for
        // the block's whole life (created by copy, never mutated).
        unsafe { core::slice::from_raw_parts(self.data_ptr(), self.size) }
    }

    /// The current reference counter (C: `*p_refs`) — a test/inspection
    /// hook; the value is only meaningful while at least one owner is alive.
    #[must_use]
    pub fn refs(&self) -> usize {
        // SAFETY: the block invariant — the counter is the `AtomicUsize` at
        // the block start; loading it is valid for any live block.
        unsafe { &*(self.block.as_ptr() as *const AtomicUsize) }.load(Ordering::Relaxed)
    }
}

impl Clone for PacketData {
    /// C: `obs_encoder_packet_ref` — increments the counter in front of the
    /// data (`os_atomic_inc_long(p_refs)`). The port uses `Relaxed`: the
    /// counter is a pure RMW (no other memory is ordered by it), the C's
    /// `os_atomic_inc_long` default ordering is not observable in the
    /// refcount value, and ownership transfer is serialized by the caller
    /// (the C holds `callbacks_mutex`/`interleaved_mutex` around fan-out).
    fn clone(&self) -> Self {
        // SAFETY: the block invariant — the counter is the `AtomicUsize` at
        // the block start of a live block.
        unsafe {
            (*(self.block.as_ptr() as *mut AtomicUsize)).fetch_add(1, Ordering::Relaxed);
        }
        Self {
            block: self.block,
            size: self.size,
        }
    }
}

impl Drop for PacketData {
    /// C: `obs_encoder_packet_release` — decrements the counter and
    /// `bfree`s the block at zero. (C's `os_atomic_dec_long` is
    /// `__atomic_sub_fetch` — it returns the NEW value; Rust's `fetch_sub`
    /// returns the OLD one, hence the `== 1` test below. `Relaxed` as in
    /// `Clone`.)
    fn drop(&mut self) {
        // SAFETY: the block invariant — the counter is the `AtomicUsize` at
        // the block start. An old value of 1 means this owner held the last
        // reference (RMWs are total-ordered per location, so the count
        // cannot be resurrected); the block is then exclusively owned and
        // `bfree_raw` accepts exactly the `bmalloc_raw` return value stored
        // in `self.block`. A double drop is impossible by construction (each
        // owner drops once), so the C's silent underflow has no counterpart
        // on this path (D-PKT-2 covers the raw `release_packet` API).
        unsafe {
            if (*(self.block.as_ptr() as *mut AtomicUsize)).fetch_sub(1, Ordering::Relaxed) == 1 {
                bfree_raw(self.block.as_ptr());
            }
        }
    }
}

/// C: `obs_encoder_packet_create_instance(dst, src)` (obs-encoder.c:1888).
///
/// Copies the struct (`*dst = *src`), allocates `src->size + sizeof(long)`
/// bytes with `bmalloc`, sets the counter to 1 and copies `src->size` bytes
/// from `src->data` into the payload (S-041 §3.3).
///
/// # Safety
///
/// - `dst` and `src` must be valid, aligned pointers to an [`EncoderPacket`]
///   (`dst` writable, `src` readable). The C overwrites `*dst` wholesale:
///   any previous `dst->data` reference is lost (the C leaks it the same
///   way — the caller must not hold one).
/// - If `src->data` is non-NULL, it must point at the payload of a live
///   reference-counted block created by this module (or an equivalent
///   `bmalloc` block with the same layout) and `src->size` bytes must be
///   readable there. A NULL `src->data` with `size == 0` is accepted (the
///   C's `memcpy(dst->data, NULL, 0)` is a no-op in practice; the port skips
///   the copy — documented deviation D-PKT-1).
pub unsafe fn create_instance(dst: *mut EncoderPacket, src: *const EncoderPacket) {
    // SAFETY: caller contract — `dst`/`src` are valid packet pointers.
    unsafe {
        // C: `*dst = *src;` (struct copy; `Copy` semantics in Rust).
        *dst = *src;
        // C: `p_refs = bmalloc(src->size + sizeof(long));`
        let p_refs = bmalloc_raw((*src).size + REFS_SIZE);
        // C: `dst->data = (void *)(p_refs + 1);` — the payload starts one
        // `long` after the block start.
        (*dst).data = p_refs.add(REFS_SIZE);
        // C: `*p_refs = 1;` — the fresh block is exclusively owned here.
        core::ptr::write(p_refs as *mut AtomicUsize, AtomicUsize::new(1));
        // C: `memcpy(dst->data, src->data, src->size);` (D-PKT-1: a NULL
        // source with size 0 skips the copy instead of the C's UB no-op).
        if (*src).size > 0 && !(*src).data.is_null() {
            core::ptr::copy_nonoverlapping((*src).data, (*dst).data, (*src).size);
        }
    }
}

/// C: `obs_encoder_packet_ref(dst, src)` (obs-encoder.c:1899).
///
/// A NULL `src` is a no-op (the C returns without writing `dst`). Otherwise
/// increments the counter of `src->data`'s block (when `src->data` is
/// non-NULL) and copies the struct (`*dst = *src`).
///
/// # Safety
///
/// - `src` may be NULL (no-op); when non-NULL, `dst` must be a valid,
///   writable [`EncoderPacket`] (the C dereferences it unconditionally after
///   the `src` check).
/// - If `src->data` is non-NULL it must point at the payload of a live
///   reference-counted block created by this module (or an equivalent
///   `bmalloc` block with the same layout).
pub unsafe fn ref_packet(dst: *mut EncoderPacket, src: *const EncoderPacket) {
    // C: `if (!src) return;`
    if src.is_null() {
        return;
    }
    // SAFETY: caller contract — `src` is a valid readable packet.
    let src = unsafe { &*src };
    if !src.data.is_null() {
        // C: `long *p_refs = ((long *)src->data) - 1; os_atomic_inc_long(p_refs);`
        // SAFETY: the block invariant — `data - REFS_SIZE` is the live
        // block's counter; the increment is an atomic RMW (Relaxed as
        // documented on `PacketData::clone`).
        unsafe {
            let p_refs = src.data.sub(REFS_SIZE) as *mut AtomicUsize;
            (*p_refs).fetch_add(1, Ordering::Relaxed);
        }
    }
    // SAFETY: caller contract — when `src` is non-NULL, `dst` is a valid
    // writable packet (the C writes `*dst = *src` unconditionally here).
    unsafe {
        *dst = *src;
    }
}

/// C: `obs_encoder_packet_release(pkt)` (obs-encoder.c:1912).
///
/// A NULL `pkt` is a no-op. Otherwise, when `pkt->data` is non-NULL,
/// decrements the block's counter and `bfree`s the block at zero; then
/// zeroes the whole struct (`memset(pkt, 0, sizeof(...))` — the C does this
/// even for a NULL-`data` packet, S-041 §3.3 "packets with `data == NULL`
/// are accepted").
///
/// # Safety
///
/// - `pkt` may be NULL (no-op); when non-NULL it must be a valid, writable
///   [`EncoderPacket`].
/// - If `pkt->data` is non-NULL it must point at the payload of a live
///   reference-counted block created by this module (or an equivalent
///   `bmalloc` block with the same layout), and the caller must own exactly
///   one reference to it (release consumes it — a double release is a
///   double free, exactly as in the C).
pub unsafe fn release_packet(pkt: *mut EncoderPacket) {
    // C: `if (!pkt) return;`
    if pkt.is_null() {
        return;
    }
    // SAFETY: caller contract — `pkt` is a valid writable packet.
    let pkt = unsafe { &mut *pkt };
    if !pkt.data.is_null() {
        // C: `long *p_refs = ((long *)pkt->data) - 1;`
        // SAFETY: the block invariant — `data - REFS_SIZE` is the live
        // block's counter.
        let p_refs = unsafe { pkt.data.sub(REFS_SIZE) as *mut AtomicUsize };
        // C: `if (os_atomic_dec_long(p_refs) == 0) bfree(p_refs);` —
        // `os_atomic_dec_long` is `__atomic_sub_fetch` (threading-posix.h),
        // which returns the NEW value; Rust's `fetch_sub` returns the OLD
        // one, so the free-at-zero test is `old == 1` here. A double release
        // (caller bug) is a wrap-and-leak in the port, as in the C: `old == 0`
        // never frees and the counter wraps (D-PKT-2).
        // SAFETY: the caller owns one reference (contract); the RMW is
        // total-ordered, so an old value of 1 means this was the last owner
        // and the block is exclusively owned here — `bfree_raw` takes exactly
        // the `bmalloc_raw` return value (`p_refs`).
        unsafe {
            if (*p_refs).fetch_sub(1, Ordering::Relaxed) == 1 {
                bfree_raw(p_refs as *mut u8);
            }
        }
    }
    // C: `memset(pkt, 0, sizeof(struct encoder_packet));` — the struct is
    // zeroed even when `data` was NULL. (The C's `pkt` may alias nothing
    // else; writing the default zeroes every field — the same bytes.)
    // SAFETY: caller contract — `pkt` is writable; `EncoderPacket` is `Copy`
    // with no drop glue, so the write cannot invalidate anything else.
    unsafe {
        core::ptr::write(pkt, EncoderPacket::default());
    }
}

/// The refcount of the block behind a raw `data` pointer (test/inspection
/// hook mirroring the C's `((long *)pkt->data) - 1` read).
///
/// # Safety
///
/// `data` must be NULL or point at the payload of a live reference-counted
/// block created by this module (or an equivalent `bmalloc` block with the
/// same layout).
#[must_use]
pub unsafe fn data_refs(data: *const u8) -> usize {
    if data.is_null() {
        return 0;
    }
    // SAFETY: caller contract — `data - REFS_SIZE` is the live block's
    // counter (the C reads it the same way in `ref`/`release`).
    unsafe { &*(data.sub(REFS_SIZE) as *const AtomicUsize) }.load(Ordering::Relaxed)
}

// LP64 layout assertions (S-041 §3.3; conformance vector
// `nal/23-packet-layout` — the C `layout` command). C enums are `int`
// (4 bytes), `bool` is 1 byte, `size_t`/pointers are 8 bytes on LP64.
const _: () = {
    assert!(size_of::<EncoderType>() == 4);
    assert!(size_of::<EncoderPacket>() == 88);
    assert!(offset_of!(EncoderPacket, data) == 0);
    assert!(offset_of!(EncoderPacket, size) == 8);
    assert!(offset_of!(EncoderPacket, pts) == 16);
    assert!(offset_of!(EncoderPacket, dts) == 24);
    assert!(offset_of!(EncoderPacket, timebase_num) == 32);
    assert!(offset_of!(EncoderPacket, timebase_den) == 36);
    assert!(offset_of!(EncoderPacket, encoder_type) == 40);
    assert!(offset_of!(EncoderPacket, keyframe) == 44);
    assert!(offset_of!(EncoderPacket, dts_usec) == 48);
    assert!(offset_of!(EncoderPacket, sys_dts_usec) == 56);
    assert!(offset_of!(EncoderPacket, priority) == 64);
    assert!(offset_of!(EncoderPacket, drop_priority) == 68);
    assert!(offset_of!(EncoderPacket, track_idx) == 72);
    assert!(offset_of!(EncoderPacket, encoder) == 80);
};

#[cfg(test)]
mod tests {
    use super::*;
    use obs_util::bmem::bnum_allocs;

    /// The block layout: `data == block + REFS_SIZE`, the counter is the
    /// `REFS_SIZE` bytes in front (S-041 §3.3 — the C's
    /// `((long *)data) - 1` round trip).
    #[test]
    fn refcount_block_layout() {
        let d = PacketData::new(&[0xaa, 0xbb, 0xcc]);
        let data = d.data_ptr();
        assert_eq!(d.as_slice(), &[0xaa, 0xbb, 0xcc]);
        assert_eq!(d.len(), 3);
        assert!(!d.is_empty());
        // SAFETY: test contract of `data_refs` — `data` is the payload of a
        // live block created by `PacketData::new` above.
        assert_eq!(unsafe { data_refs(data) }, 1);
        // The counter words sit exactly REFS_SIZE bytes before `data`.
        // SAFETY: same block invariant — the counter is at `data - REFS_SIZE`
        // (a live block; the reference is used only for this load).
        let counter =
            unsafe { &*(data.sub(REFS_SIZE) as *const AtomicUsize) }.load(Ordering::Relaxed);
        assert_eq!(counter, 1);
    }

    /// `PacketData::clone` = C `ref` (counter++), `Drop` = C `release`
    /// (counter--, free at 0) — observed through the bmem live-block counter
    /// (no leak, no double free).
    #[test]
    fn refcount_clone_drop_matches_c_ref_release() {
        let base = bnum_allocs();
        let a = PacketData::new(&[1, 2, 3, 4]);
        assert_eq!(bnum_allocs(), base + 1);
        assert_eq!(a.refs(), 1);

        let b = a.clone(); // C ref: counter 1 -> 2, no new block.
        assert_eq!(bnum_allocs(), base + 1);
        assert_eq!(a.refs(), 2);
        assert_eq!(b.refs(), 2);

        let c = b.clone(); // counter 2 -> 3.
        assert_eq!(a.refs(), 3);

        drop(c); // counter 3 -> 2, block alive.
        assert_eq!(bnum_allocs(), base + 1);
        drop(b); // counter 2 -> 1, block alive.
        assert_eq!(bnum_allocs(), base + 1);
        assert_eq!(a.refs(), 1);

        drop(a); // counter 1 -> 0: bfree.
        assert_eq!(bnum_allocs(), base);
    }

    /// The empty payload (the C's `bmalloc(0 + sizeof(long))`): allowed,
    /// `len == 0`, data non-NULL.
    #[test]
    fn empty_payload() {
        let base = bnum_allocs();
        let d = PacketData::new(&[]);
        assert_eq!(bnum_allocs(), base + 1);
        assert_eq!(d.len(), 0);
        assert!(d.is_empty());
        assert!(!d.data_ptr().is_null());
        assert_eq!(d.as_slice(), &[]);
        drop(d);
        assert_eq!(bnum_allocs(), base);
    }

    /// `create_instance` copies the struct + payload with counter 1;
    /// `ref_packet` increments; `release_packet` decrements, frees at 0 and
    /// zeroes the struct — the full S-041 §3.3 cycle on raw pointers.
    #[test]
    fn create_ref_release_raw_cycle() {
        let base = bnum_allocs();

        // The source packet: payload in a PacketData block (as the encoder
        // plugin's packet would be after create_instance).
        let src_payload = PacketData::new(&[9, 8, 7]);
        let src = EncoderPacket {
            data: src_payload.data_ptr(),
            size: 3,
            pts: 42,
            dts: 41,
            timebase_num: 1,
            timebase_den: 30,
            encoder_type: EncoderType::Video,
            keyframe: true,
            ..EncoderPacket::default()
        };
        // One extra owner so the block survives the src's own drop below.
        let mut holder = EncoderPacket::default();
        // SAFETY: test contracts — `holder`/`src` are valid packets;
        // `src.data` is a live block payload; `holder` starts NULL.
        unsafe { ref_packet(&mut holder, &src) };
        assert_eq!(holder.refs_of_data(), 2);

        let mut dst = EncoderPacket::default();
        // SAFETY: test contracts — `dst`/`src` valid; `src.data` a live
        // payload of 3 readable bytes.
        unsafe { create_instance(&mut dst, &src) };
        assert_eq!(bnum_allocs(), base + 2); // src_payload block + dst block.
        assert_eq!(dst.pts, 42);
        assert_eq!(dst.dts, 41);
        assert_eq!(dst.size, 3);
        assert_eq!(dst.encoder_type, EncoderType::Video);
        assert!(dst.keyframe);
        assert_ne!(dst.data, src.data); // a fresh block, not an alias.
        // SAFETY: `dst.data` is the payload of the block create_instance
        // just allocated (counter 1).
        // SAFETY: `dst.data` is the payload of the block create_instance
        // just allocated (counter 1).
        assert_eq!(unsafe { data_refs(dst.data) }, 1);
        // SAFETY: `dst.data`/`dst.size` describe the fresh block's payload
        // (3 bytes copied from the source).
        let payload = unsafe { core::slice::from_raw_parts(dst.data, dst.size) };
        assert_eq!(payload, &[9, 8, 7]);

        drop(src_payload); // the plugin's own reference goes away.
        // (`src` is a Copy struct with no drop glue — nothing to drop.)
        assert_eq!(bnum_allocs(), base + 2); // holder + dst still own blocks.

        // release dst: counter 1 -> 0, freed, struct zeroed.
        // SAFETY: `dst` valid; its data is a live block the test owns one
        // reference to.
        unsafe { release_packet(&mut dst) };
        assert_eq!(bnum_allocs(), base + 1);
        assert_eq!(dst, EncoderPacket::default());

        // release holder twice? No — one reference, one release (the C's
        // contract); after it the block is gone.
        // SAFETY: `holder.data` is a live block payload (refcount 1 after
        // the ref above), owned by the test.
        assert_eq!(unsafe { data_refs(holder.data) }, 1);
        // SAFETY: as above — release consumes the test's one reference.
        unsafe { release_packet(&mut holder) };
        assert_eq!(bnum_allocs(), base);
        assert_eq!(holder, EncoderPacket::default());
    }

    /// NULL tolerance (S-041 §3.3): `release_packet(NULL)` and
    /// `ref_packet(dst, NULL)` are no-ops; releasing a NULL-`data` packet
    /// still zeroes the struct.
    #[test]
    fn null_tolerance() {
        // SAFETY: NULL pointers are the documented no-op inputs.
        unsafe {
            release_packet(core::ptr::null_mut());
            let mut dst = EncoderPacket {
                pts: 7,
                ..EncoderPacket::default()
            };
            ref_packet(&mut dst, core::ptr::null());
            assert_eq!(dst.pts, 7); // untouched: the C returns before writing.

            let mut null_data = EncoderPacket {
                data: core::ptr::null_mut(),
                size: 0,
                pts: 3,
                ..EncoderPacket::default()
            };
            release_packet(&mut null_data);
            assert_eq!(null_data, EncoderPacket::default()); // zeroed anyway.
        }
    }

    /// `create_instance` with a NULL-data/size-0 source (D-PKT-1): allocates
    /// the block, copies nothing, counter 1.
    #[test]
    fn create_instance_null_data_zero_size() {
        let base = bnum_allocs();
        let src = EncoderPacket {
            data: core::ptr::null_mut(),
            size: 0,
            ..EncoderPacket::default()
        };
        let mut dst = EncoderPacket::default();
        // SAFETY: `dst`/`src` valid; `src.data` NULL with size 0 (documented
        // deviation D-PKT-1 — the port skips the C's UB no-op memcpy).
        unsafe { create_instance(&mut dst, &src) };
        assert_eq!(bnum_allocs(), base + 1);
        assert!(!dst.data.is_null());
        // SAFETY: `dst.data` is the fresh block's payload (counter 1).
        assert_eq!(unsafe { data_refs(dst.data) }, 1);
        // SAFETY: the test owns the one reference.
        unsafe { release_packet(&mut dst) };
        assert_eq!(bnum_allocs(), base);
    }

    /// Helper on the raw struct used above: read the block counter behind a
    /// packet's `data` field (the C's `((long *)data) - 1`).
    impl EncoderPacket {
        fn refs_of_data(&self) -> usize {
            // SAFETY: `self.data` is the payload of a live block (the test
            // created it through `ref_packet` on a PacketData payload).
            unsafe { data_refs(self.data) }
        }
    }
}
