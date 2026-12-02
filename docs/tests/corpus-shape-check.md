# corpus_shape_check.py (WP-42 bug-fix round) — test matrix

- Test file / issue: `test/fixtures/corpus_shape_check.py`
- Task: WP-42 bug-fix round (2026-12-02), the B1–B10 fixes of the bug audit
- Golden files: none

The synthetic corpus (`test/fixtures/scenes/syn-*.json`, 18 files) must match
the key sets the pinned 33.0.1 frontend writes in `OBSBasic::Save` /
`obs_save_source` / `scene_save_item` and the Save\* helpers — the shape
class of bug the WP-42 audit found (10 bugs) that the anonymiser and the
JSON load check cannot see. `--self-test` mutates committed corpus files in
memory and expects each check to fire (the B1–B10 regression tests).
CI: the `conformance` job runs `--self-test` + the file check over all
`syn-*.json` (public corpus files are 29–32-era shapes and out of scope).

| Case                      | Input                                                                                                           | Expected                                                                   | Platforms                      | Status |
| ------------------------- | --------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- | ------------------------------ | ------ |
| B1 top-level audio object | `audio` key added to `syn-groups-items.json`                                                                    | "top-level 'audio' object" problem                                         | Python 3.13 (CI ubuntu-latest) | pass   |
| B2 audio slot key         | `DesktopAudioDevice3` added to `syn-audio-devices.json`                                                         | unknown top-level key problem naming `DesktopAudioDevice3`                 | Python 3.13 (CI ubuntu-latest) | pass   |
| B3 group in both arrays   | `groups[0]` copied into `sources` of `syn-groups-items.json`                                                    | "in BOTH sources and groups" + "group in the sources array" problems       | Python 3.13 (CI ubuntu-latest) | pass   |
| B4 projector type         | `saved_projectors[0].type = 7` in `syn-projectors-vcam.json`                                                    | "not a ProjectorType" problem                                              | Python 3.13 (CI ubuntu-latest) | pass   |
| B5 virtual camera         | `virtual-camera = {"type2": 3, "scene": "Studio"}` in `syn-projectors-vcam.json`                                | "'scene' key only for SceneOutput (type2=1)" problem                       | Python 3.13 (CI ubuntu-latest) | pass   |
| B6 item transition id     | show transition id `fade_transition` → `fade` in `syn-item-transforms.json`                                     | "unregistered transition id 'fade'" problem                                | Python 3.13 (CI ubuntu-latest) | pass   |
| B7 transition entry       | `fade_transition` settings `{"duration": 300}` + legacy `transition_source_a` key in `syn-transitions-all.json` | "unknown 33.0.1 settings keys" + "keys … != {name, id, settings}" problems | Python 3.13 (CI ubuntu-latest) | pass   |
| B8 v1 collection          | `migration_resolution` added to `syn-v1-absolute.json`                                                          | "migration_resolution with version < 2" problem                            | Python 3.13 (CI ubuntu-latest) | pass   |
| B8 v1 item                | `bounds_crop` removed from a v1 item in `syn-v1-absolute.json`                                                  | item key-set problem naming `bounds_crop`                                  | Python 3.13 (CI ubuntu-latest) | pass   |
| B9 scene hotkeys          | `OBSBasic.SelectScene` removed from the scene hotkeys of `syn-browser-basic.json`                               | hotkeys-mismatch problem                                                   | Python 3.13 (CI ubuntu-latest) | pass   |
| B10 pos/pos_rel           | `pos_rel` set to (0,0) on the non-centred `Window` item of `syn-game-capture.json`                              | "pos … is not the pos_to_absolute conversion of pos_rel" problem           | Python 3.13 (CI ubuntu-latest) | pass   |
| R1 slideshow settings     | `files` key renamed to `images` on the `slideshow` source of `syn-image-text-color.json`                        | "slideshow settings keys differ" problem naming the unknown key            | Python 3.13 (CI ubuntu-latest) | pass   |
| pristine files clean      | the 9 corpus files mutated by the self-test, unmutated                                                          | zero problems per file                                                     | Python 3.13 (CI ubuntu-latest) | pass   |
| corpus gate               | all 18 committed `test/fixtures/scenes/syn-*.json`                                                              | `shape check: 18 file(s) ok` (exit 0)                                      | Python 3.13 (CI ubuntu-latest) | pass   |

Notes: the linter checks KEY SETS plus the value invariants the audit cites
(global-audio slot membership, transition ids/settings per 33.0.1
registration, hotkey names per C registration order, projector/vcam enums,
per-source-type settings keys — currently `slideshow`, the R1 drift class —
pos = pos_to_absolute(pos_rel) with the .5-grid nudge for non-group scene
items). It is stdlib-only and reads no reference tree at runtime — the C
line references live in the module docstring.
