# Test matrix: `obs-encoder-output` packet layout (P2-22.1)

- Test file / issue: `crates/obs-encoder-output/tests/packet_layout.rs`;
  the unit tests live inline in `crates/obs-encoder-output/src/packet.rs`
  (out of the checker's mechanical scope, listed here for completeness)
- Task: P2-22.1 (spec S-041 §3.3, §5.1 R08; the `encoder_packet` type +
  the refcount in the 8 bytes before `data`)
- Golden files: `test/conformance/vectors/nal/23-packet-layout.expected`
  (C-generated: the nal runner's `layout` command, `gen/nal_runner.c`,
  compiled against the pinned `libobs/obs-encoder.h`)

| Case                                       | Input                                                                                         | Expected                                                                                                                                                                                                                                                                                                    | Platforms                          | Status |
| ------------------------------------------ | --------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------- | ------ |
| ABI layout vs the C vector (done-when)     | `size_of`/`offset_of` of `EncoderPacket` vs the vector's `layout` line                        | `sizeof=88`; `data=0 size=8 pts=16 dts=24 timebase_num=32 timebase_den=36 type=40 keyframe=44 dts_usec=48 sys_dts_usec=56 priority=64 drop_priority=68 track_idx=72 encoder=80` — every field equal; the C `type` field is the `encoder_type` enum (4 bytes, AUDIO=0/VIDEO=1), ending exactly at `keyframe` | linux-x86_64, linux-aarch64 (LP64) | pass   |
| Compile-time layout pin                    | the `const _` assertions in `src/packet.rs`                                                   | the same values asserted at compile time (a drift fails the build even if the test were edited)                                                                                                                                                                                                             | linux-x86_64, linux-aarch64 (LP64) | pass   |
| Refcount block (S-041 §3.3)                | `PacketData::new([de ad be ef])`; read the counter at `data - 8`                              | counter `= 1` exactly `REFS_SIZE` (8) bytes before `data`; the payload is the 4 bytes after it (the C's `((long *)data) - 1` round trip)                                                                                                                                                                    | linux-x86_64, linux-aarch64 (LP64) | pass   |
| clone/drop = C ref/release                 | `PacketData` + `clone()` ×2 + drops, observed via the bmem live-block counter (`bnum_allocs`) | clone increments the counter (no new block); the block is freed exactly at counter 0 — no leak, no double free                                                                                                                                                                                              | linux-x86_64, linux-aarch64 (LP64) | pass   |
| Empty payload                              | `PacketData::new(&[])`                                                                        | allowed (block = 8 + 0 bytes, `bmalloc`'s zero-size fatality untouched — S-001 R02); `len == 0`, `data` non-NULL; freed on drop                                                                                                                                                                             | linux-x86_64, linux-aarch64 (LP64) | pass   |
| Raw create/ref/release cycle               | `create_instance`/`ref_packet`/`release_packet` on raw `EncoderPacket`s                       | struct + payload copied with counter 1; `ref` increments; each `release` decrements, `bfree`s at 0 and zeroes the struct; bmem counter balances                                                                                                                                                             | linux-x86_64, linux-aarch64 (LP64) | pass   |
| NULL tolerance (S-041 §3.3)                | `release_packet(NULL)`, `ref_packet(dst, NULL)`, release of a NULL-`data` packet              | NULL packet / NULL src are no-ops (`ref_packet` does not write `dst`); a NULL-`data` release still zeroes the struct                                                                                                                                                                                        | linux-x86_64, linux-aarch64 (LP64) | pass   |
| create_instance NULL-data/size-0 (D-PKT-1) | `create_instance` with `src.data = NULL`, `src.size = 0`                                      | allocates the block (counter 1), copies nothing — the port skips the C's UB no-op `memcpy` (documented deviation D-PKT-1)                                                                                                                                                                                   | linux-x86_64, linux-aarch64 (LP64) | pass   |

Notes:

- C-parity source of truth: `libobs/obs-encoder.h` (`struct encoder_packet`,
  `enum obs_encoder_type`), `libobs/obs-encoder.c:1888–1925`
  (`obs_encoder_packet_create_instance`/`_ref`/`_release`),
  `libobs/util/threading-posix.h` (`os_atomic_inc_long`/`os_atomic_dec_long`
  = `__atomic_add_fetch`/`__atomic_sub_fetch` — they return the NEW value;
  the port's `fetch_add`/`fetch_sub` return the OLD one, hence the
  free-at-zero test is `== 1`).
- The vector is generated by `test/conformance/run.sh generate nal`
  (script `scripts/nal/23-packet-layout.script`); `run.sh check nal`
  re-derives it from the pinned C on every run. The layout is LP64-identical
  (x86-64 and aarch64: `long`/pointers 8, C enum `int` 4, `bool` 1, no
  bitfields) — the same assumption the `obs-media-io` enums layout asserts
  carry.
- Deviations (documented in `src/packet.rs`):
  - **D-PKT-1**: `create_instance` with a NULL `src->data` and `size == 0`
    skips the copy (the C's `memcpy(dst, NULL, 0)` is a UB no-op).
  - **D-PKT-2**: a double `release_packet` (caller bug — the C underflows
    the counter silently and leaks) is a debug panic / release
    wrap-and-leak in the port; the safe `PacketData` API makes it impossible
    by construction.
  - The refcount uses `Ordering::Relaxed` (the C's `os_atomic_*` default is
    SEQ_CST): the counter is a pure RMW — no other memory is ordered by it —
    and ownership transfer is serialized by the caller (the C holds
    `callbacks_mutex`/`interleaved_mutex` around fan-out); the observable
    refcount values are identical.
  - The block is allocated with the S-001 bmem port (`obs_util::bmem:: bmalloc_raw`/`bfree_raw`), matching the C's `bmalloc`/`bfree`; the
    packet-visible layout (`[long refs][payload]`) is allocator-independent.
