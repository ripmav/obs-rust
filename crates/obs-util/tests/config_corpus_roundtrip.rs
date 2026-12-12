//! P1-09.4 (WP-43 close): byte-identical round trip of the synthetic
//! config corpus — the done-when-golden proof for the subtask, and the
//! config analog of P1-24.3 (`crates/obs-data/tests/corpus_roundtrip.rs`).
//!
//! For every `test/fixtures/config/*.ini`: `config_open(path)` →
//! `config_save` → the saved bytes equal the committed file
//! byte-for-byte. Eight of the corpus files are in canonical form and
//! must be byte-identical. Six exercise the normalisations
//! `config_save` legitimately performs (S-007 §4.2: comments dropped,
//! CRLF/CR → LF, BOM stripped on load and re-added on Windows only,
//! blank lines collapsed, a missing `]` closed, non-canonical escapes
//! re-escaped) — for those the test pins their **exact** expected saved
//! bytes as residuals, the way P1-24.3 pinned the two C-correct QUIRK
//! Q3 scene files. An honest residual, not a forced "all identical".
//!
//! `config_save` writes to the file bound at open, so each corpus file
//! is copied to a temp dir first — the committed corpus is never
//! modified.
//!
//! Corpus: `test/fixtures/generate_config_corpus.py` (D4 synthetic,
//! deterministic; the anonymiser decision is recorded there).

use obs_util::config::{CONFIG_SUCCESS, ConfigOpenType, config_open, config_save};
use std::path::Path;

/// The BOM file and its BOM-free content: the reader strips the leading
/// BOM on every platform; `save_to` re-adds it on Windows only (§4.2),
/// so on Windows the round trip is byte-identical and on POSIX the
/// residual is the content without the BOM.
const BOM_FILE: &str = "syn-bom.ini";
const BOM_FREE: &str = "[BOM]\nA=1\nB=wert\n";

/// The non-canonical corpus files and their exact expected saved bytes
/// (the pinned residuals). Every other corpus file must round-trip
/// byte-identically. (`syn-bom.ini` is platform-dependent — handled in
/// the loop, not listed here.)
const RESIDUALS: &[(&str, &str)] = &[
    (
        "syn-crlf.ini",
        // CRLF line endings normalise to LF (§4.1.5 accepts all three,
        // the writer emits LF)
        "[CRLF]\nA=1\nB=2\n",
    ),
    (
        "syn-comments.ini",
        // `#` comments, top-level junk, `=`-less and empty-name lines
        // are dropped — the writer never emits them
        "[General]\nName=Bob\nCount=3\n",
    ),
    (
        "syn-missing-bracket.ini",
        // Q-5: a header missing `]` keeps the section (closed on save);
        // `[A][B]` on one line is two sections (token-based parse,
        // the P1-09.5 fix)
        "[Open]\nK=1\n\n[Closed]\n\n[Next]\nL=2\n",
    ),
    (
        "syn-escapes-raw.ini",
        // a kept-literal `\q` and a trailing lone backslash re-escape
        // to `\\` on save (§4.2: `\` → `\\` first)
        "[Raw]\nq=\\\\q\nt=tail\\\\\n",
    ),
    (
        "syn-blanklines.ini",
        // extra + trailing blank lines collapse to the canonical form
        // (one blank line between sections, none at EOF)
        "[A]\nX=1\n\n[B]\nY=2\n",
    ),
];

#[test]
#[cfg_attr(miri, ignore)] // file system access (Miri isolation)
fn corpus_round_trip_byte_identical() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = base.join("../../test/fixtures/config");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {dir:?}: {e}"))
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "ini"))
        .collect();
    files.sort();
    assert!(
        files.len() >= 14,
        "corpus must hold >= 14 files, found {}",
        files.len()
    );

    // config_save writes to the bound file, so the corpus files are
    // copied out first; the committed corpus stays untouched.
    let tmp = std::env::temp_dir().join("obs_rust_config_corpus_roundtrip");
    let _ = std::fs::remove_dir_all(&tmp); // self-healing: a failed prior run
    std::fs::create_dir_all(&tmp).unwrap();

    let mut total = 0usize;
    let mut identical = 0usize;
    for path in &files {
        let name = path
            .file_name()
            .expect("file name")
            .to_string_lossy()
            .to_string();
        let bytes = std::fs::read(path).expect("read corpus file");
        let copy = tmp.join(&name);
        std::fs::copy(path, &copy).expect("copy corpus file");
        let mut out = None;
        assert_eq!(
            config_open(&mut out, &copy, ConfigOpenType::Existing),
            CONFIG_SUCCESS,
            "{name}: config_open failed"
        );
        let config = out.take().expect("config opened");
        assert_eq!(
            config_save(&config),
            CONFIG_SUCCESS,
            "{name}: config_save failed"
        );
        let saved = std::fs::read(&copy).expect("read saved copy");
        total += 1;

        // The logical saved content, modulo the platform BOM: the BOM
        // file's content is BOM_FREE, a residual's is its pinned bytes, a
        // canonical file's is its committed (BOM-free) bytes.
        let logical: &[u8] = if name == BOM_FILE {
            BOM_FREE.as_bytes()
        } else if let Some((_, r)) = RESIDUALS.iter().find(|(n, _)| *n == name) {
            r.as_bytes()
        } else {
            &bytes
        };
        // Windows' config_save prepends the UTF-8 BOM before the content
        // (spec §4.2; the C reference writes "\xEF\xBB\xBF" under _WIN32,
        // config-file.c:378), POSIX does not — so the saved bytes are the
        // platform BOM + the logical content on Windows, and the logical
        // content alone on POSIX.
        let expected: Vec<u8> = if cfg!(windows) {
            let mut v = Vec::with_capacity(3 + logical.len());
            v.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            v.extend_from_slice(logical);
            v
        } else {
            logical.to_vec()
        };
        assert_eq!(
            saved, expected,
            "{name}: save(load(f)) != the platform-expected round trip"
        );
        let residual = expected != bytes;
        if residual {
            println!(
                "RESIDUAL {name} {} bytes -> {} bytes (normalised / BOM-adjusted on save)",
                bytes.len(),
                saved.len()
            );
        } else {
            identical += 1;
            println!("OK {name} {} bytes", bytes.len());
        }
    }
    std::fs::remove_dir_all(&tmp).unwrap();

    // POSIX: the BOM-free canonical files are byte-identical (the BOM file
    // loses its BOM on load, the residuals normalise). Windows: every save
    // gains the BOM, so only the BOM file — already BOM-prefixed — is
    // byte-identical there.
    let expected_identical = if cfg!(windows) {
        1
    } else {
        total - RESIDUALS.len() - 1
    };
    assert_eq!(
        identical, expected_identical,
        "exactly the expected files may differ from the committed bytes"
    );
    println!(
        "corpus round trip: {total} files, {identical} byte-identical on this platform, {} normalised / BOM-adjusted",
        total - identical
    );
}
