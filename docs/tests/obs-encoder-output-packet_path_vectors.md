# Test matrix: `obs-encoder-output` packet-path vectors (P2-22.3)

- Test file / issue: `crates/obs-encoder-output/tests/packet_path_vectors.rs`
  (the shared harness `crates/obs-encoder-output/tests/common/mod.rs` is a
  helper dir, no cases of its own); the unit tests live inline in
  `crates/obs-encoder-output/src/packet_path.rs` and
  `crates/obs-encoder-output/src/timestamps.rs` (out of the checker's
  mechanical scope, listed here for completeness)
- Task: P2-22.3 (spec S-041 §5.1 R08/R10/R11, §6 pseudocode)
- Golden files: `test/conformance/vectors/encoutput/enc_packet_path.expected`,
  `test/conformance/vectors/encoutput/enc_hold_bframes.expected`
  (C-generated: `test/conformance/run.sh generate encoutput`)

| Case                                  | Input                                                                                                                | Expected                                                                                                                                                                                                                                                                                                                                  | Platforms                          | Status |
| ------------------------------------- | -------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------- | ------ |
| `enc_packet_path` replay (done-when)  | the script's `emit` sequence through the real `send_off_encoder_packet` + keyframe gate + SEI prefix                 | the vector's `plugin out vo pkt …` / `echo` lines byte-for-byte, in order: `usec` = `start_ts/1000 + dts_us - offset_usec` with the denominator-only `dts_us` (Q-1: `tb=5/30` → 66666, `tb=7/30` → 100000), the `enc_start_ts 2000000000` shift (→ 2133333), the two withheld delta frames, the SEI-prefixed keyframe (size 3+2, `b0=aa`) | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `enc_hold_bframes` replay (done-when) | the script's `vframe` sequence through the `receive_video` model (R06) + the fake plugin's `hold=2 dts_delay=2 kf=0` | the vector's pkt + `encstate` lines byte-for-byte: `received=false` delivers nothing and touches no state; `start_ts` = the first accepted frame's ts; the first received packet's negative `dts` sets `offset_usec=-66666` (C truncation toward zero); `cur_pts` advances per successful encode; `frames` counts video packets           | linux-x86_64, linux-aarch64 (LP64) | pass   |
| R08 timestamp formula                 | `dts_usec(start_ts, dts_us, offset_usec)` / `packet_dts_usec(dts, den)`                                              | `start_ts/1000 + dts_us - offset_usec` in wrapping u64 arithmetic (the C's mixed-sign bit-exact shape); `dts_us` ignores the numerator; truncation toward zero on negative dts; `timebase_den == 0` panics (the C SIGFPEs)                                                                                                                | linux-x86_64, linux-aarch64 (LP64) | pass   |
| R08 sys-dts shift                     | `sys_dts_usec(dts_usec, ts_offset)`                                                                                  | `dts_usec + ts_offset/1000` (integer ns→us); sub-microsecond offsets do not shift                                                                                                                                                                                                                                                         | linux-x86_64, linux-aarch64 (LP64) | pass   |
| R08 fan-out + counting                | `send_off_encoder_packet(true, true, pkt)` with one / two callbacks                                                  | timestamps set; callbacks fire in REVERSE registration order; video increments `encoded_frames` after the callbacks; audio never gated                                                                                                                                                                                                    | linux-x86_64, linux-aarch64 (LP64) | pass   |
| R08 note: offset despite gate         | first received packet non-keyframe, then a keyframe                                                                  | `offset_usec`/`first_received` set by the first received packet even though the gate withholds it                                                                                                                                                                                                                                         | linux-x86_64, linux-aarch64 (LP64) | pass   |
| R10 SEI prefix                        | `sei=aabb`, first keyframe then a delta                                                                              | first delivered payload = `SEI ‖ original` (size +2, `b0=aa`); later packets unmodified; the temporary copy lives exactly as long as the callback                                                                                                                                                                                         | linux-x86_64, linux-aarch64 (LP64) | pass   |
| R11 hold-back                         | `send_off_encoder_packet(true, false, pkt)`                                                                          | nothing delivered, no state change, `dts_usec` untouched                                                                                                                                                                                                                                                                                  | linux-x86_64, linux-aarch64 (LP64) | pass   |
| failure reporting                     | `send_off_encoder_packet(false, false, pkt)`                                                                         | returns `false` (the C's error log + `full_stop` is the caller's — P4-22); nothing delivered                                                                                                                                                                                                                                              | linux-x86_64, linux-aarch64 (LP64) | pass   |

Notes:

- C-parity source of truth: `libobs/obs-encoder.c` (`send_off_encoder_packet`
  1394–1455, `send_packet` 1360–1372, `send_first_video_packet` 1326–1356,
  `receive_video` 1580–1640), `libobs/obs-internal.h` (`packet_dts_usec` 55,
  `MICROSECOND_DEN` 51); the fake encoder plugin model is
  `test/conformance/gen/encoutput_runner.c` `fenc_encode`.
- Comparison scope: the replays compare the packet-path + `encstate` +
  `echo` lines of the vectors (the `Harness::filter_vector` set). The
  remaining vector lines (creation logs, signals, plugin lifecycle, the stop
  sequence with `Total frames output`) are the encoder/output object surface
  — P4-22/P4-23 (phase-2 guide: "the integration lands in Phase 4").
- `enc_flow_sync` — the third vector the subtask lists — is **deferred to
  P4-22 with reason**: its trace runs through the audio buffering/alignment
  (R07 — `buffer_audio`/`start_from_buffer`/`calc_offset_size`), the
  paired-encoder gating (R06(a)) and the AV interleaver's start-up offsets
  (`interleave_packets`/`apply_interleaved_packet_offset`, P2-24) — its
  packet lines carry interleaver-applied offsets the encoder alone does not
  produce (e.g. `A0 pts=0 usec=0` with the audio `start_ts` = the video's).
- The harness's `vframe` model covers the unpaired video path only (the
  replayed scripts have no AV output); `aframe`/`queue`/`state`/`info`
  panic with the owning subtask.
