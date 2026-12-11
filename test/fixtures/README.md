# Scene-collection corpus (P0-18, WP-42)

Test fixture corpus of OBS scene collections under [`scenes/`](scenes/) for
the rust-rewrite: format conformance of the `obs-data` JSON engine
(P1-24.2/.3, P1-25.5) and the future scene-collection load paths.

**D4 (decided 2026-11-23) overrides P0-18.2 as originally written:** the
corpus is a mix of licence-compliant **public** material (public scene files
from open-source projects' repos) and **synthetic** fixtures (generated
files exercising the source/filter/transition ids of the in-tree plugins).
No private user collection, no consent log. Every file — public and
synthetic — was run through the anonymiser before committing.

- Anonymiser: [`anonymise.py`](anonymise.py) (strips absolute paths, URLs,
  stream keys, window titles; `--check` gates the corpus in CI,
  `--self-test` is its unit test)
- Synthetic generator: [`generate_corpus.py`](generate_corpus.py)
  (deterministic; `python3 generate_corpus.py` regenerates all `syn-*.json`)
- Load check (P0-18.3): [`LOAD-CHECK.md`](LOAD-CHECK.md) — 24/24 files
  parsed via `obs-data::io::data_create_from_json_file`; permanent check
  `crates/obs-data/tests/corpus_load_check.rs` (CI)
- Shape check (WP-42 bug-fix round): `corpus_shape_check.py` — validates
  every synthetic file's key sets against the pinned 33.0.1 C Save/Load key
  sets (top-level audio slots, source/item key sets, transitions,
  projectors, vcam, hotkeys, pos/pos_rel consistency); `--self-test` is the
  B1–B10 regression test. CI: conformance job, next to the anonymiser gate

## Format

The 33.0.1 (pinned reference) frontend saves scene collections as `.json`
files (see `frontend/widgets/OBSBasic_SceneCollections.cpp`
`OBSBasic::Save`/`LoadData` in the pinned obs-studio checkout). The corpus
contains three file generations, which is intentional — the port and its
loaders must handle all of them:

| Generation                                  | Files                                                                            | Shape                                                                                                                                                                                                                          |
| ------------------------------------------- | -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 33.0.1 (version 2, relative coordinates)    | `syn-*` (17), `public-goobs-docker`, `public-irl-homekit-blank`                  | full `obs_save_source` key set (`uuid`, `balance`, `monitoring_*`), scene items with `pos_rel`/`scale_rel`/`scale_ref`, top-level global-audio keys (`DesktopAudioDevice1/2`, `AuxAudioDevice1–4`) where present, `version: 2` |
| 29–32 era (version 1, absolute coordinates) | `public-superbacked-screen-capture`, `public-flow-toggl-demo`, `syn-v1-absolute` | no `version`/`version: 1`, items without the `*_rel` keys, 33-style source entries                                                                                                                                             |
| pre-29 legacy                               | `public-opencomputer-legacy`                                                     | old source shape (`mute` instead of `muted`, no `uuid`/`hotkeys`), old scene-item shape — what the 33.0.1 `OBSImporter` migrates                                                                                               |

**Committed byte format (P1-24.3):** every corpus file (the 24 scene files
and the 4 `data-dump/` fixtures) is stored in the port's canonical 33.0.1
form — the `json_dumps(root, JSON_PRESERVE_ORDER | JSON_INDENT(4))` text the
pinned frontend writes through `obs_data_save_json_pretty_safe` (4-space
indent, a space after `:`, jansson escapes and real-number spelling, **no**
trailing newline). `crates/obs-data/tests/corpus_roundtrip.rs` asserts
`save(load(f)) == f` byte-for-byte for all of them. Two files keep data that
the C load path drops — `scenes/syn-image-text-color.json` (`files`: 2
strings) and `data-dump/unicode.json` (`numbers`: 6 scalars, `nested_arrays`
: 3 arrays) contain non-object array elements, which `obs_data_add_json_array`
discards (QUIRK Q3, `libobs/obs-data.c`; pinned by the `19-roundtrip`
vector) — the test pins their exact post-drop round trip instead of faking
byte-identity. Note: `generate_corpus.py` re-emits Python style
(`json.dumps(indent=4)` + trailing newline); after regenerating the syn
files, re-save them with the port's pretty output to restore the canonical
bytes (parsed data unchanged).

## Files, provenance and id coverage

Source / filter / transition ids per file (extracted from the committed
JSON). `scene`/`group` (built-in, libobs) are omitted from the lists.

### Public material

Licence of the source repo governs; all are permissive. The anonymiser pass
left all 6 unchanged (verified by a content-diff against the originals —
no personal paths/URLs/titles/keys were present; an early draft of the
path regex false-positived on a base64 blob and a `"Mic/Aux"` name, both
fixed before committing).

| File                                   | Source (repo `path`, last commit, licence)                                                                                    | Sources                                                      | Filters     | Transitions |
| -------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------ | ----------- | ----------- |
| public-crowd-cast.json                 | p-doom/crowd-cast `resources/obs-profile/scenes/crowd-cast.json` @ 7bbe4d5852, MIT                                            | –                                                            | –           | –           |
| public-flow-toggl-demo.json            | JamesNZL/flow-toggl-plugin `assets/demos/tgl-reports-demo.json` @ 5d54beec1a, MIT                                             | monitor_capture, wasapi_input_capture, wasapi_output_capture | crop_filter | –           |
| public-goobs-docker.json               | andreykaipov/goobs `docker/config/scenes.json` @ 7433969f3a, Apache-2.0                                                       | ffmpeg_source                                                | –           | –           |
| public-irl-homekit-blank.json          | CursedByJava/irl-homekit `templates/blank-collection.json` @ 774b89610a, MIT                                                  | –                                                            | –           | –           |
| public-opencomputer-legacy.json        | echo0715/OpenComputer `task_generator/tasks/obs_rename_sources_not_scenes/env/scene_collection.json` @ 6d7fbba41c, Apache-2.0 | xshm_input                                                   | –           | –           |
| public-superbacked-screen-capture.json | superbacked/superbacked `superbacked-os-bootstrap-assets/debug/obs-studio/basic/scenes/Screen_capture.json` @ b31f07b802, MIT | pipewire-desktop-capture-source                              | –           | –           |

### Synthetic (33.0.1 format unless noted)

Generated by `generate_corpus.py`; any seeded path/URL arrives as an
`ANON_*` token after the anonymiser pass.

| File                             | Sources                                                                                                                                                                                                                                                                              | Filters                                                                                                                                                                                                                        | Transitions                                                                                                                            |
| -------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------- |
| syn-browser-basic.json           | browser_source                                                                                                                                                                                                                                                                       | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-browser-multiscene.json      | browser_source, group                                                                                                                                                                                                                                                                | –                                                                                                                                                                                                                              | fade_transition                                                                                                                        |
| syn-capture-devices.json         | aja_source, av_capture_input, decklink-input, display_capture, dshow_input, macos-avcapture, macos-avcapture-fast, pipewire-camera-source, pipewire-screen-capture-source, pipewire-window-capture-source, screen_capture, syphon-input, v4l2_input, xcomposite_input, xshm_input_v2 | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-game-capture.json            | game_capture, monitor_capture, window_capture                                                                                                                                                                                                                                        | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-media-playback.json          | ffmpeg_source                                                                                                                                                                                                                                                                        | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-vst-filters.json             | color_source, dshow_input, vst3_filter, vst_filter                                                                                                                                                                                                                                   | vst_filter, vst3_filter                                                                                                                                                                                                        | –                                                                                                                                      |
| syn-image-text-color.json        | color_source, image_source, slideshow, text_ft2_source                                                                                                                                                                                                                               | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-audio-devices.json           | alsa_input_capture, coreaudio_input_capture, coreaudio_output_capture, jack_output_capture, oss_input_capture, pulse_input_capture, pulse_output_capture, sck_audio_capture, sndio_output_capture, wasapi_output_capture, wasapi_process_output_capture                              | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-transitions-all.json         | –                                                                                                                                                                                                                                                                                    | –                                                                                                                                                                                                                              | cut_transition, fade_to_color_transition, fade_transition, obs_stinger_transition, slide_transition, swipe_transition, wipe_transition |
| syn-groups-items.json            | color_source, dshow_input, group, image_source, text_ft2_source                                                                                                                                                                                                                      | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-item-transforms.json         | color_source, image_source                                                                                                                                                                                                                                                           | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-unicode.json                 | browser_source, dshow_input, text_ft2_source                                                                                                                                                                                                                                         | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-canvases.json                | browser_source, ffmpeg_source                                                                                                                                                                                                                                                        | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-projectors-vcam.json         | browser_source                                                                                                                                                                                                                                                                       | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-video-filters.json           | dshow_input, image_source                                                                                                                                                                                                                                                            | async_delay_filter, chroma_key_filter, clut_filter, color_filter, color_key_filter, crop_filter, gpu_delay, hdr_tonemap_filter, luma_key_filter, mask_filter, scale_filter, scroll_filter, sdr_on_hdr_filter, sharpness_filter | –                                                                                                                                      |
| syn-audio-filters.json           | pulse_input_capture                                                                                                                                                                                                                                                                  | basic_eq_filter, compressor_filter, expander_filter, gain_filter, invert_polarity_filter, limiter_filter, noise_gate_filter, noise_suppress_filter, upward_compressor_filter                                                   | –                                                                                                                                      |
| syn-text-gdiplus-vlc.json        | text_gdiplus, virtualcam_output, vlc_source                                                                                                                                                                                                                                          | –                                                                                                                                                                                                                              | –                                                                                                                                      |
| syn-v1-absolute.json (version 1) | dshow_input, text_ft2_source                                                                                                                                                                                                                                                         | –                                                                                                                                                                                                                              | –                                                                                                                                      |

## In-tree id coverage (P0-18.4 Done-when)

All source/filter/transition ids registered by in-tree plugins of the
pinned 33.0.1 checkout (`plugins/*/`, libobs built-ins) are covered by at
least one corpus file, or listed as a gap below:

| Kind                                                         | Covered ids                                                                                                                                                                                                                                                                                                                                                                                                  |
| ------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| libobs built-ins                                             | scene, group (all scene files)                                                                                                                                                                                                                                                                                                                                                                               |
| obs-browser (submodule, not expanded in the pinned checkout) | browser_source (in the corpus; not verifiable from the reference tree)                                                                                                                                                                                                                                                                                                                                       |
| image-source                                                 | color_source, image_source, slideshow                                                                                                                                                                                                                                                                                                                                                                        |
| obs-ffmpeg                                                   | ffmpeg_source                                                                                                                                                                                                                                                                                                                                                                                                |
| text-freetype2 / obs-text                                    | text_ft2_source, text_gdiplus                                                                                                                                                                                                                                                                                                                                                                                |
| obs-filters                                                  | async_delay_filter, basic_eq_filter, chroma_key_filter, clut_filter, color_filter, color_key_filter, compressor_filter, crop_filter, expander_filter, gain_filter, gpu_delay, hdr_tonemap_filter, invert_polarity_filter, limiter_filter, luma_key_filter, mask_filter, noise_gate_filter, noise_suppress_filter, scale_filter, scroll_filter, sdr_on_hdr_filter, sharpness_filter, upward_compressor_filter |
| nv-filters                                                   | — gap (NVIDIA-only; see below)                                                                                                                                                                                                                                                                                                                                                                               |
| obs-vst                                                      | vst_filter                                                                                                                                                                                                                                                                                                                                                                                                   |
| obs-transitions                                              | cut_transition, fade_to_color_transition, fade_transition, obs_stinger_transition, slide_transition, swipe_transition, wipe_transition                                                                                                                                                                                                                                                                       |
| win-capture                                                  | game_capture, monitor_capture, window_capture                                                                                                                                                                                                                                                                                                                                                                |
| win-dshow                                                    | dshow_input                                                                                                                                                                                                                                                                                                                                                                                                  |
| mac-capture / mac-avcapture / mac-syphon                     | display_capture, macos-avcapture, macos-avcapture-fast, screen_capture, sck_audio_capture, syphon-input, window_capture                                                                                                                                                                                                                                                                                      |
| linux-capture                                                | xcomposite_input, xshm_input, xshm_input_v2                                                                                                                                                                                                                                                                                                                                                                  |
| linux-pipewire                                               | pipewire-camera-source, pipewire-desktop-capture-source, pipewire-screen-capture-source, pipewire-window-capture-source                                                                                                                                                                                                                                                                                      |
| linux-v4l2                                                   | v4l2_input                                                                                                                                                                                                                                                                                                                                                                                                   |
| aja                                                          | aja_source                                                                                                                                                                                                                                                                                                                                                                                                   |
| decklink                                                     | decklink-input                                                                                                                                                                                                                                                                                                                                                                                               |
| obs-outputs / rtmp-services                                  | – (outputs, not scene-collectable)                                                                                                                                                                                                                                                                                                                                                                           |
| audio (wasapi/coreaudio/pulse/alsa/jack/oss/sndio)           | wasapi_input_capture, wasapi_output_capture, wasapi_process_output_capture, coreaudio_input_capture, coreaudio_output_capture, pulse_input_capture, pulse_output_capture, alsa_input_capture, jack_output_capture, oss_input_capture, sndio_output_capture                                                                                                                                                   |
| frontend                                                     | virtualcam_output                                                                                                                                                                                                                                                                                                                                                                                            |
| vlc-video                                                    | vlc_source                                                                                                                                                                                                                                                                                                                                                                                                   |

`pulse_output_capture`, `sck_audio_capture` and `coreaudio_input_capture`
are covered as **scene inputs** in `syn-audio-devices`, not as global audio:
33.0.1 has exactly two desktop + four aux global slots (`DesktopAudioDevice1/2`,
`AuxAudioDevice1–4`, saved as top-level keys) and no further audio source is
representable as global audio.

**Listed gaps:**

- `nv_greenscreen_filter`, `nv_blur_filter`, `nv_background_blur_filter`,
  `nvidia_audiofx_filter` (nv-filters) — require an NVIDIA device to
  register; not exercised (the ids are string constants, the load path is
  id-agnostic; a synthetic entry would pin ids that a non-NVIDIA machine
  never sees — kept out deliberately).
- `dshow_c353_h264`, `dshow_c985_h264` — encoders, not sources.
- `audio_line` — internal submix source, never user-creatable (not
  expected in collections).
- obs-websocket (submodule, not expanded in the pinned checkout) — no ids
  verifiable from the reference tree.
- encoders/outputs/muxers (`obs_x264`, `obs_nvenc_*`, `rtmp_output`, …)
  are not part of scene collections and are out of scope.

## Notes

- Reverse direction (corpus ids with no in-tree registration in the pinned
  33.0.1 tree): `av_capture_input` (no win-avcapture plugin in 33.0.1) and
  `vst3_filter` (no obs-vst3 plugin in 33.0.1) are kept in the corpus for
  coverage of the wider OBS ecosystem; `browser_source` is registered by the
  obs-browser submodule, which is not expanded in the pinned checkout. None
  of these is a gap (the Done-when runs in-tree → corpus, not the other way
  round).
- No NDI ids anywhere (per P0-18.2 "NDI-less"; the NDI plugin is not
  in-tree).
- Anonymised tokens: `ANON_PATH`, `ANON_URL`, `ANON_SECRET`,
  `ANON_WINDOW` — see `anonymise.py` for the exact classes. Known
  deliberate over-redaction: `syn-capture-devices.json`'s xcomposite
  `window` value is `ANON_WINDOW` (the key-based redaction rule cannot
  produce a valid X11 window id, and C's `convert_encoded_window_id` would
  fail to open it). The corpus pins the DATA shape, not live window
  capture; the seed is therefore redacted on purpose.
- The pre-27 `current`/`profile`-format `.project_scene` files (the old
  extension) are intentionally absent: the 33.0.1 importer handles the
  pre-29 shape (`public-opencomputer-legacy.json` covers the oldest format
  still generated by OBS itself).

## Config corpus (P1-09.4)

[`config/`](config/) holds the synthetic INI corpus for the config port's
byte-identical round-trip golden
(`crates/obs-util/tests/config_corpus_roundtrip.rs`, done-when-golden for
P1-09.4): 14 `.ini` files generated by
[`generate_config_corpus.py`](generate_config_corpus.py) (D4 synthetic,
deterministic; the anonymiser is deliberately not run — the config values
are synthetic literals with no paths/URLs/keys, and the CI anonymiser gate
covers `scenes/*.json` only; the decision is recorded in the generator
header). 8 files are in the canonical save form and must round-trip
byte-identically; 6 exercise the normalisations `config_save` performs
(S-007 §4.2: BOM, CRLF, comments, missing `]`, non-canonical escapes,
blank lines) and carry a pinned residual in the test.
