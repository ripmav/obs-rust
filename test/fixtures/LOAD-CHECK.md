# Scene corpus — load check (P0-18.3)

Every file in `scenes/` is parsed with the Rust `obs-data` crate's
`data_create_from_json_file` (the same `obs_data_create_from_json_file`
entry point the 33.0.1 frontend uses; `obs-ref-dump` was not usable —
it runs a fixed fixture set, not arbitrary files). The permanent check is
`crates/obs-data/tests/corpus_load_check.rs` (runs in CI on every push,
also asserts the corpus holds ≥ 20 files).

Result: **24 / 24 files parsed without errors.**

Regenerate this log: `cargo test -p obs-data --test corpus_load_check -- --nocapture`.

Round trip (P1-24.3): the permanent byte-identity check is
`crates/obs-data/tests/corpus_roundtrip.rs` (`cargo test -p obs-data --test corpus_roundtrip`): **24 / 24 scene files** (and the 4 `data-dump/` fixtures,
28 files in total) satisfy `save(load(f)) == f` byte-for-byte in the
canonical 33.0.1 `json_dumps(JSON_PRESERVE_ORDER | JSON_INDENT(4))` form —
except `syn-image-text-color.json`, whose `files` array holds 2 strings and
which round-trips with exactly those 2 elements dropped (QUIRK Q3, C-pinned —
`obs_data_add_json_array` keeps object elements only).

- Generator: `test/fixtures/generate_corpus.py` (synthetic files)
- Anonymiser: `test/fixtures/anonymise.py` (every file, synthetic and
  public, passed through it before committing; `--check` is a CI gate)
- Shape check: `test/fixtures/corpus_shape_check.py` (synthetic files only —
  their key sets must match the pinned 33.0.1 C Save/Load key sets; the
  WP-42 bug-fix round regenerated all 18 synthetic files against it, and
  `--self-test` + the file check are a CI gate in the conformance job)

| File                                   | Bytes | Parsed | Collection name        | `sources` array |
| -------------------------------------- | ----- | ------ | ---------------------- | --------------- |
| public-crowd-cast.json                 | 1444  | OK     | crowd-cast Capture     | present         |
| public-flow-toggl-demo.json            | 8244  | OK     | Flow Reports           | present         |
| public-goobs-docker.json               | 9352  | OK     | test                   | present         |
| public-irl-homekit-blank.json          | 798   | OK     | IRL Homekit            | present         |
| public-opencomputer-legacy.json        | 4376  | OK     | Untitled               | present         |
| public-superbacked-screen-capture.json | 5330  | OK     | Screen capture         | present         |
| syn-audio-devices.json                 | 24705 | OK     | syn-audio-devices      | present         |
| syn-audio-filters.json                 | 16759 | OK     | syn-audio-filters      | present         |
| syn-browser-basic.json                 | 5180  | OK     | syn-browser-basic      | present         |
| syn-browser-multiscene.json            | 16927 | OK     | syn-browser-multiscene | present         |
| syn-canvases.json                      | 10256 | OK     | syn-canvases           | present         |
| syn-capture-devices.json               | 50282 | OK     | syn-capture-devices    | present         |
| syn-game-capture.json                  | 11847 | OK     | syn-game-capture       | present         |
| syn-groups-items.json                  | 31873 | OK     | syn-groups-items       | present         |
| syn-image-text-color.json              | 14862 | OK     | syn-image-text-color   | present         |
| syn-item-transforms.json               | 23788 | OK     | syn-item-transforms    | present         |
| syn-media-playback.json                | 12140 | OK     | syn-media-playback     | present         |
| syn-projectors-vcam.json               | 5582  | OK     | syn-projectors-vcam    | present         |
| syn-text-gdiplus-vlc.json              | 9407  | OK     | syn-text-gdiplus-vlc   | present         |
| syn-transitions-all.json               | 7051  | OK     | syn-transitions-all    | present         |
| syn-unicode.json                       | 14213 | OK     | Szène – 日本語 – 🎥    | present         |
| syn-v1-absolute.json                   | 7524  | OK     | syn-v1-absolute        | present         |
| syn-video-filters.json                 | 22299 | OK     | syn-video-filters      | present         |
| syn-vst-filters.json                   | 12059 | OK     | syn-vst-filters        | present         |
