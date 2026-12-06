//! P1-24.3 (WP-44): byte-identical round trip of the whole `test/fixtures`
//! corpus — the done-when proof for the subtask.
//!
//! For every `test/fixtures/scenes/*.json` and `test/fixtures/data-dump/*.json`
//! the port satisfies `save(load(f)) == f` byte-for-byte: the file is loaded
//! with `data_create_from_json_file` (the same entry point the 33.0.1
//! frontend uses) and re-saved with the pretty form
//! (`data_get_json_pretty` — the text `obs_data_save_json_pretty_safe`
//! writes, `libobs/obs-data.c` `obs_data_get_json_internal` with
//! `JSON_PRESERVE_ORDER | JSON_INDENT(4)`). That canonical 33.0.1 form is
//! pinned byte-exact against real jansson 2.15.1 by the conformance
//! `obsdata/` vectors (12–17, 19), and the committed fixtures are stored in
//! exactly that form (no trailing newline; jansson escapes and real-number
//! spelling).
//!
//! Two files legitimately cannot be byte-identical and are pinned for their
//! **exact C-correct residual** instead: `scenes/syn-image-text-color.json`
//! (`sources[4].settings.files`: 2 strings) and `data-dump/unicode.json`
//! (`numbers`: 6 scalars, `nested_arrays`: 3 arrays) contain arrays of
//! non-object elements, which the C load path drops —
//! `obs_data_add_json_array`, `libobs/obs-data.c`
//! (`if (!json_is_object(jitem)) continue;`), QUIRK Q3 pinned by the
//! `19-roundtrip` conformance vector. For those two, the test asserts:
//! (1) the round-trip text is the canonical rendering of the file's document
//! with precisely the non-object array elements removed, and (2) the
//! committed file is the canonical rendering of the document as-is (so the
//! fixtures stay canonical while keeping the data C drops).

use obs_data::io::{data_create_from_json_file, data_get_json_pretty};
use obs_data::json::{self, Json};
use std::path::Path;

/// QUIRK Q3, independently of the model layer: object elements survive a
/// load (their members recursed), every other element is dropped.
fn q3_filter(v: &Json) -> Json {
    match v {
        Json::Null => Json::Null,
        Json::Bool(b) => Json::Bool(*b),
        Json::Int(i) => Json::Int(*i),
        Json::Real(f) => Json::Real(*f),
        Json::Str(b) => Json::Str(b.clone()),
        Json::Arr(elems) => Json::Arr(
            elems
                .iter()
                .filter_map(|e| match e {
                    Json::Obj(members) => Some(Json::Obj(
                        members
                            .iter()
                            .map(|(k, v2)| (k.clone(), q3_filter(v2)))
                            .collect(),
                    )),
                    _ => None,
                })
                .collect(),
        ),
        Json::Obj(members) => Json::Obj(
            members
                .iter()
                .map(|(k, v)| (k.clone(), q3_filter(v)))
                .collect(),
        ),
    }
}

/// How many array elements the C load path drops (the same recursion
/// `q3_filter` follows: object elements are loaded, everything else is
/// dropped and not looked into).
fn count_dropped(v: &Json) -> usize {
    match v {
        Json::Arr(elems) => elems
            .iter()
            .map(|e| match e {
                Json::Obj(_) => count_dropped(e),
                _ => 1,
            })
            .sum(),
        Json::Obj(members) => members.iter().map(|(_, v)| count_dropped(v)).sum(),
        _ => 0,
    }
}

/// Where `a` and `b` first diverge: the byte offset plus a short
/// human-readable context window on each side (±16 bytes, non-printables
/// shown as \xNN). Round-trip failure messages use this to point at the
/// offending byte instead of dumping the full (tens-of-KB) arrays.
fn first_divergence(a: &[u8], b: &[u8]) -> String {
    // index of the first differing byte; when one slice is a strict prefix
    // of the other, that is the shorter slice's length (where it ends).
    let n = a
        .iter()
        .zip(b.iter())
        .position(|(x, y)| x != y)
        .unwrap_or_else(|| a.len().min(b.len()));
    let (lo_a, hi_a, ctx_a) = ctx_window(a, n);
    let (lo_b, hi_b, ctx_b) = ctx_window(b, n);
    format!(
        "first divergence at byte {n}\n  left [{}..{}]: {ctx_a}\n  right [{}..{}]: {ctx_b}",
        lo_a, hi_a, lo_b, hi_b
    )
}

/// Render `b[lo..hi]` — the ±16-byte window around `center` — as text,
/// with non-printable bytes escaped as \xNN.
fn ctx_window(b: &[u8], center: usize) -> (usize, usize, String) {
    let lo = center.saturating_sub(16);
    let hi = center.saturating_add(16).min(b.len());
    let mut s = String::new();
    for &c in &b[lo..hi] {
        if (0x20..0x7f).contains(&c) {
            s.push(c as char);
        } else {
            s.push_str(&format!("\\x{:02x}", c));
        }
    }
    (lo, hi, s)
}

#[test]
fn corpus_round_trip_byte_identical() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    // the two files whose committed data exercises QUIRK Q3 (non-object
    // array elements); every other corpus file must round-trip exactly.
    let q3_residual: &[&str] = &["syn-image-text-color.json", "unicode.json"];
    let mut total = 0usize;
    let mut identical = 0usize;
    for (label, dir, min) in [
        ("scenes", "../../test/fixtures/scenes", 20usize),
        ("data-dump", "../../test/fixtures/data-dump", 4),
    ] {
        let dir = base.join(dir);
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{label}: cannot read {dir:?}: {e}"))
            .map(|e| e.expect("dir entry").path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        files.sort();
        assert!(
            files.len() >= min,
            "{label}: corpus must hold >= {min} files, found {}",
            files.len()
        );
        for path in &files {
            let name = path
                .file_name()
                .expect("file name")
                .to_string_lossy()
                .to_string();
            let bytes = std::fs::read(path).expect("read corpus file");
            let data = data_create_from_json_file(path.to_str().expect("utf8 path"))
                .unwrap_or_else(|| panic!("{label}/{name}: load failed (P1-24.3)"));
            let saved = data_get_json_pretty(&data);
            total += 1;
            if q3_residual.contains(&name.as_str()) {
                let doc = json::parse(&bytes).expect("corpus file parses");
                assert_eq!(
                    saved,
                    json::render(&q3_filter(&doc), true),
                    "{label}/{name}: the Q3 round-trip residual changed"
                );
                let canonical = json::render(&doc, true);
                assert!(
                    bytes.as_slice() == canonical.as_bytes(),
                    "{label}/{name}: the fixture left the canonical form\n{}",
                    first_divergence(bytes.as_slice(), canonical.as_bytes())
                );
                let dropped = count_dropped(&doc);
                assert!(dropped > 0, "{label}/{name}: Q3 no longer exercised");
                println!(
                    "Q3 {label}/{name} {} bytes: round trip drops {} non-object array element(s) (C-pinned QUIRK Q3)",
                    bytes.len(),
                    dropped
                );
            } else {
                assert!(
                    saved.as_bytes() == bytes.as_slice(),
                    "{label}/{name}: save(load(f)) != f\n{}",
                    first_divergence(saved.as_bytes(), bytes.as_slice())
                );
                identical += 1;
                println!("OK {label}/{name} {} bytes", bytes.len());
            }
        }
    }
    assert_eq!(
        identical,
        total - q3_residual.len(),
        "exactly the two Q3 files may carry a residual"
    );
    println!(
        "corpus round trip: {total} files, {identical} byte-identical, {} C-pinned Q3 residuals",
        q3_residual.len()
    );
}
