# corpus_roundtrip (P1-24.3) — test matrix

- Test file / issue: `crates/obs-data/tests/corpus_roundtrip.rs`
- Task: P1-24.3
- Golden files: none

The whole `test/fixtures` corpus (24 scene files + 4 `data-dump/` fixtures,
28 JSON files) must round-trip through the `obs-data` port:
`data_create_from_json_file` (the 33.0.1 frontend entry point) →
`data_get_json_pretty` (the text `obs_data_save_json_pretty_safe` writes,
`json_dumps(root, JSON_PRESERVE_ORDER | JSON_INDENT(4))` — canonical 33.0.1
form, pinned byte-exact against real jansson 2.15.1 by the conformance
`obsdata/` vectors 12–17/19) equals the committed file byte-for-byte. The
two files whose committed data holds non-object array elements
(`scenes/syn-image-text-color.json`, `data-dump/unicode.json`) cannot be
byte-identical — C's load drops those elements (QUIRK Q3,
`obs_data_add_json_array`); for them the test pins the **exact** residual
instead (round trip == canonical rendering of the document with precisely
the non-object elements removed, plus the file still in canonical form).

| Case                                        | Input                                                                                                                               | Expected                                                                                                                                                                                                                                                                                                      | Platforms             | Status |
| ------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `corpus_round_trip_byte_identical` (scenes) | every `test/fixtures/scenes/*.json` (24 files: 6 public + 18 synthetic, three file generations)                                     | directory holds ≥ 20 JSON files; each loads without error; for the 23 round-trippable files `save(load(f)) == f` byte-for-byte (`syn-image-text-color.json` is the Q3 case below); per-file `OK … <bytes> bytes` lines printed for the evidence log                                                           | Linux, Windows, macOS | pass   |
| `corpus_round_trip_byte_identical` (Q3)     | `scenes/syn-image-text-color.json` (`files`: 2 strings), `data-dump/unicode.json` (`numbers`: 6 scalars, `nested_arrays`: 3 arrays) | round-trip text == canonical rendering of the file's document with **exactly** the non-object array elements removed (2 / 9 dropped elements respectively, asserted > 0); the committed file == canonical rendering of the document as-is (fixture stays canonical); `Q3 …` evidence line with the drop count | Linux, Windows, macOS | pass   |
| `corpus_round_trip_byte_identical` (dump)   | every `test/fixtures/data-dump/*.json` (4 ref-dump fixtures)                                                                        | directory holds ≥ 4 JSON files; each loads without error; the 3 round-trippable files (`basic`, `empty`, `scene`) are byte-identical (`unicode` is the Q3 case)                                                                                                                                               | Linux, Windows, macOS | pass   |
| `corpus_round_trip_byte_identical` (count)  | all 28 files above                                                                                                                  | exactly 26 byte-identical + 2 Q3 residuals (`identical == total - 2`); final line `corpus round trip: 28 files, 26 byte-identical, 2 C-pinned Q3 residuals`                                                                                                                                                   | Linux, Windows, macOS | pass   |

Notes: the test is the done-when proof for P1-24.3 (runs in the normal
workspace test job, so all three CI OSes). The Q3 residual is C-correct, not a
port gap: `libobs/obs-data.c` `obs_data_add_json_array` skips non-object
array elements, pinned by the `19-roundtrip` conformance vector and by
`io.rs::q2_q3_reader_quirks`. A future fixture edit that leaves the canonical
form (e.g. regenerating syn files with `generate_corpus.py`'s Python style)
fails the Q3 canonical-form assertion or the byte-identity assertions.
