# Test matrix: obs-media-io header cross-check (P2-01.1, A1)

- Test file / issue: `crates/obs-media-io/tests/enums_header.rs`
- Task: P2-01.1
- Golden files: none (the headers themselves are the golden; the committed
  vectors `mediaconv/01-enums-layouts.expected` are the fallback pin)

Spec: S-013 R01. This is the subtask's **generated test**: it parses the
enumerator values and `#define` constants out of the pinned C checkout
(`$OBS_STUDIO_PATH`, default `/home/ripmav/projects/obs-studio`, tag 33.0.1 —
`libobs/media-io/video-io.h`, `audio-io.h`, `media-io-defs.h`) and asserts the
Rust tables in `crates/obs-media-io/src/enums.rs` match, name for name and
value for value, in header order.

| Case                                                 | Input                                                                                                                                                                                        | Expected                                                                                         | Platforms                                                   | Status |
| ---------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ | ----------------------------------------------------------- | ------ |
| `enumerator_values_match_pinned_headers` (enums)     | parsed `enum video_format` (26), `video_trc` (4), `video_colorspace` (6), `video_range_type` (3), `video_scale_type` (5), `audio_format` (9), `speaker_layout` (8, incl. the explicit `= 8`) | every parsed (name, value) equals the Rust table entry at the same position; table lengths equal | Linux, Windows, macOS (skipped when the checkout is absent) | pass   |
| `enumerator_values_match_pinned_headers` (constants) | `#define`d `MAX_AV_PLANES`, `MAX_AUDIO_MIXES`, `MAX_AUDIO_CHANNELS`, `MAX_DEVICE_INPUT_CHANNELS`, `AUDIO_OUTPUT_FRAMES`, `VIDEO_OUTPUT_*`, `AUDIO_OUTPUT_*`                                  | equal to the crate constants                                                                     | Linux, Windows, macOS (skipped when the checkout is absent) | pass   |

Notes: parser scope is `enum` bodies (implicit numbering, explicit `= <int>`,
comments stripped) and decimal `#define`s; `TOTAL_AUDIO_SIZE` (a `sizeof`
expression) is not parsed — asserted in the crate unit tests instead. When the
pinned checkout is absent the test prints a skip notice and passes; the values
remain pinned by the committed vectors and `examples/mediaconv_dump.rs`.
