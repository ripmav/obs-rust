# Test matrix: `obs-encoder-output` interleaver vectors (P2-24.1/.2/.3)

- Test file / issue: `crates/obs-encoder-output/tests/interleave_vectors.rs`
  (the shared harness `crates/obs-encoder-output/tests/common/delay.rs`
  is a helper dir, no cases of its own; the unit tests live inline in
  `crates/obs-encoder-output/src/interleave.rs`, out of the checker's
  mechanical scope, listed below for completeness)
- Task: P2-24.1 + P2-24.2 + P2-24.3 (spec S-041 §5.4 R40–R50; the
  pitfalls Q-2/Q-4b/Q-5/Q-7)
- Golden files: `test/conformance/vectors/encoutput/il_start_basic.expected`,
  `il_offsets.expected`, `il_steady_state.expected`,
  `il_multitrack_audio.expected`, `il_multitrack_video.expected`,
  `il_gating_keyframe.expected`, `il_audio_priming.expected`,
  `il_prune_far_audio.expected`, `il_prune_two_audio_tracks.expected`,
  `il_batch_accumulates.expected`, `il_batch_overflow.expected`
  (C-generated: `test/conformance/run.sh generate encoutput` — the
  scripts pre-existed the rewrite's Rust port and drive the real
  `obs-output.c` interleaver through `test/conformance/gen/encoutput_runner.c`
  - the fake core `gen/encoutput_stubs.c`/`gen/encoutput_out.c`). These
    eleven replays **are** the golden traces (P2-24.3's done-when).

| Case                                              | Input                                                                                                               | Expected                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | Platforms                          | Status |
| ------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------- | ------ |
| `il_start_basic` replay (P2-24.1)                 | the script's timeline through the real `Interleaver` + the harness's fake core (the runner's in-scope command loop) | the vector **in full**, byte-for-byte, in order: audio-only arrivals queue (`queue o n=1 … A0@0`, `n=2 … A0@0 A0@21333`); the first video keyframe arrives but audio does not yet reach past it (start-up fails the audio-past-video check — `total_frames=1` from the keyframe's own send, `recv_v=10 recv_a=1`); audio at 42.6 ms passes video dts 0 → start, then everything releases one packet at a time (`plugin out o pkt A0 …` / `V0 …` in dts_usec order, the queue re-sorted after each send) | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_offsets` replay (P2-24.1, R47/Q-2)            | video at pts 10 / dts 8 (2-frame reorder delay) + audio dts 5000                                                    | the vector **in full**: the start subtracts the first video **PTS** (10) from video dts/pts and the first audio **DTS** (5000, > 0) from audio — `voff=10 aoff=5000`; B-frame-style video gets a negative dts (`plugin out o pkt V0 pts=0 dts=-2 usec=-66666`), `dts_usec` recomputed from dts alone (Q-2 — no `start_ts`); `hi_v0=-66666` after the first send                                                                                                                                         | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_steady_state` replay (P2-24.1, R48/R43)       | audio far ahead, then video far ahead                                                                               | the vector **in full**: a packet releases only when the **opposing** stream has a higher `dts_usec` (audio held while video leads, video held while audio leads); one packet per arrival; the queue stays sorted by `dts_usec` with video before audio at equal `dts_usec` (R43)                                                                                                                                                                                                                        | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_multitrack_audio` replay (P2-24.1)            | two audio tracks (`multi_a`), a0 then a1 first packets                                                              | the vector **in full**: start-up needs a first packet from **every** track (`queue`/`state` while track 1 has delivered nothing — no start); audio must extend past the first video on every track; packets carry the track index of their encoder; ties keep arrival order for audio (R43)                                                                                                                                                                                                             | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_multitrack_video` replay (P2-24.1, R43)       | two video tracks (`multi_v`), v1 then v0 keyframes                                                                  | the vector **in full**: start-up needs a keyframe on **every** video track; video packets with equal `dts_usec` are ordered by **track index** (R43 — the sort that keeps the pruning logic from removing additional video tracks); the received flags are per track (`recv_v` bits)                                                                                                                                                                                                                    | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_gating_keyframe` replay (P2-24.1, R41)        | a leading delta frame, then keyframes, then a far-first audio, then a delta with the flag clear                     | the vector **in full**, both gate layers: (1) the **encoder** layer withholds the leading delta frame (it never reaches the output — `encstate v` shows `first_received=1 frames=1` but the queue stays empty); (2) the **interleaver** layer drops the non-keyframe video packet while its per-track received flag is clear **and** discards queued audio older than the dropped packet (`discard_unused_audio_packets`); a keyframe is accepted again (the flag re-set)                               | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_audio_priming` replay (P2-24.1, R46/R47)      | audio dts -1024, 0, 1024 (the first audio dts \<= 0 — priming) + video 0                                            | the vector **in full**: the AAC/Opus **priming** packets (dts \<= 0) are kept (`get_interleaved_start_idx` does not lower the start index past them) and do **not** change the audio offset (`aoff=0` — the offset is only set when the first audio dts is > 0); the first delivered packet is the priming audio packet itself (re-sorted to the front at its true `dts_usec`)                                                                                                                          | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_prune_far_audio` replay (P2-24.2, R45)        | three video keyframes at 0/33333/66666 us, first audio at 100000 us (`enc_start_ts`)                                | the vector **in full**: the start-up prune discards the early video packets (the first audio is more than one video frame duration after the first video — `prune_premature_packets` → `max_idx + 1`, **Q-4b: `[0, max_idx]` inclusive**), so video and audio end within one frame of each other; the `queue`/`state` lines show the pruned queue                                                                                                                                                       | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_prune_two_audio_tracks` replay (P2-24.2, Q-5) | two outputs, each two audio tracks; run 1 track 0 far / track 1 close, run 2 reversed                               | the vector **in full**, both runs: **Q-5 — the prune decision uses the LAST audio track's gap, not the largest** (`diff > duration_usec` on the last-examined track's `diff`); run 1 (track 0 far, track 1 close → last gap 0) → **no** prune; run 2 (track 1 far → last gap 100000) → prune                                                                                                                                                                                                            | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_batch_accumulates` replay (P2-24.2, Q-7)      | three `start`/`stop` cycles of the same output                                                                      | the vector **in full**: **Q-7 — `interleaver_max_batch_size` is `+=`-accumulated and never reset**, so it grows with every start of the same output object: `batch=5` → `batch=10` → `batch=15` across the three starts (the `Maximum interleaver batch size … N packets` log per start)                                                                                                                                                                                                                | linux-x86_64, linux-aarch64 (LP64) | pass   |
| `il_batch_overflow` replay (P2-24.2, R48)         | a pile-up of 10 video packets while audio stalls, then very late audio packets                                      | the vector **in full**: a burst releases **more than one** packet per arrival — after sending one, if more than `interleaver_max_batch_size` packets are still eligible, one additional packet is sent (`count - 1 > interleaver_max_batch_size`); the `queue` lines show the pile-up draining two per late-audio arrival, then one per arrival as the count falls back below the limit                                                                                                                 | linux-x86_64, linux-aarch64 (LP64) | pass   |

Notes:

- C-parity source of truth: `libobs/obs-output.c` — `interleave_packets`
  2222 (R41–R44, R48), `send_interleaved` 1681 (R49), `set_higher_ts`
  1762, `get_interleaved_start_idx` 1773 (R46), `get_encoder_duration`
  1822, `prune_premature_packets` 1824 (R45/Q-5), `discard_to_idx` 1885
  (R41/R46), `prune_interleaved_packets` 1902,
  `find_first/last_packet_type_idx` 1931/1945 (R46),
  `find_first/last_packet_type` 1958/1963,
  `get_audio_and_video_packets` 1970,
  `initialize_interleaved_packets` 1999 (R47),
  `insert_interleaved_packet` 2072 (R43),
  `resort_interleaved_packets` 2092 (R44),
  `discard_unused_audio_packets` 2113 (R47's gate drop),
  `apply_ept_offsets` 2195 (R47), `count_streamable_frames` 2205 (R48),
  `check_received` 1431 (R42), `apply_interleaved_packet_offset` 1442
  (Q-2), `has_higher_opposing_ts` 1468 (R48), `calculate_batch_size`
  2711 (R50/Q-7), `reset_packet_data` 2462 (R40) and
  `libobs/obs-internal.h` (`packet_dts_usec` 55, the interleaver fields
  1226–1240/1261–1262/1288) + `libobs/obs-output.h`
  (`MAX_OUTPUT_AUDIO_ENCODERS` 36, `MAX_OUTPUT_VIDEO_ENCODERS` 37, the
  multi-track flags 32–33).
- The harness routes every emitted packet to the production
  `Interleaver` (the C's encoder callback — `interleave_packets` for AV
  outputs); the `state`/`queue`/`encstate` lines read its real fields
  (`queued`/`recv_*`/`hi_*`/`voff`/`aoff`/`batch`/`total_frames` and the
  interleaved list). The frame-timing records (R09 — out of S-041 scope,
  §1.2) are carried faithfully (pushed on arrival, matched + removed on
  send, front-popped on video discard, shifted by the video offset at
  initialize). The caption insertion + the registered packet-callback
  loop of `send_interleaved` are **not covered** (R49 — the conformance
  runner registers no packet callbacks; the caption tracks are P2-21's
  `obs-output-caption` surface). `default_encoded_callback`
  (the non-interleaved AV-flag path) is P4-23.
- The unit tests (`src/interleave.rs`) pin the same mechanics value-wise
  (the batch accumulation 5/10/15, the R43 tie-breaks, Q-2's recompute,
  Q-5/Q-4b's prune, R46's priming, R48's two-per-arrival, R49's ept
  logs, R41's gate + the not-active guard, R45's failure paths, R47's
  audio-past-video) without the vector's object surface.
- The vectors' remaining lines (the output object's lifecycle surface —
  creation/destroy, the signal-handler wiring, the reconnect threads) are
  P4-23's.
