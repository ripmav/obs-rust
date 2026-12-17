//! The S-012 nal conformance replay (P2-17.1/.2): the two `find`-command
//! scripts of `test/conformance/scripts/nal/` replayed through the real
//! [`obs_video_bitstream::nal::find_startcode`] and compared
//! **byte-for-byte** against the committed C-generated vectors
//! (`test/conformance/vectors/nal/01-startcode-basic.expected`,
//! `02-startcode-quirks.expected`).
//!
//! The script interpreter is a port of the C runner's loop
//! (`test/conformance/gen/nal_runner.c` + `gen/script.h`) restricted to
//! the commands the P2-17 scripts use — `echo`, `find`, `avc_find`,
//! `trail`, `rep`, `cat`, `buf`. The remaining commands of the runner
//! (avc_*/hevc_*/av1_*, `layout`) belong to P2-18…P2-20 and abort the
//! replay here with a clear message.
//!
//! Scope:
//!
//! - P2-17.1 (the scanner, R01–R05): `01-startcode-basic` — the 3-/
//!   4-byte forms, the one-zero fold (R02), first-code-wins, START/END
//!   offsets and the `avc_find` alias (the C `obs_avc_find_startcode` is
//!   a thin wrapper over `obs_nal_find_startcode`, obs-avc.c:50).
//! - P2-17.1 pitfall Q-1 (R03): `02-startcode-quirks` — a start code in
//!   the last three bytes is not found, END limits the search, the result
//!   is alignment-independent (`trail`), long buffers.
//! - P2-17.2 (naive EPB behaviour): the C scanner has no emulation-
//!   prevention logic, so `00 00 03 xx` is never skipped; the find
//!   scripts carry no EPB bytes, so the EPB pinning lives in the unit
//!   tests (`src/nal.rs::epb_bytes_are_not_skipped`, expectations
//!   cross-checked against the compiled C reference) and in the
//!   `nal_startcode` differential fuzz target (P2-17.3), which drives
//!   EPB-heavy inputs against the real C.
//!
//! Differences from the C runner (all unobservable for `find`):
//!
//! - The C runner `fork`s per data command and places the input right
//!   before an inaccessible page to turn out-of-bounds reads into a
//!   crash (`<cmd> crash` output). `obs_nal_find_startcode` stays within
//!   the buffer for in-range inputs (its last byte read is `end - 2`),
//!   and the port is bound-checked by construction, so there is no crash
//!   case to reproduce.
//! - `trail N` fills N 0xA5 bytes after the input in the C runner — it
//!   only shifts the input's address (which the C word-at-a-time scan
//!   aligns on). R03: the result never depends on alignment, and the
//!   linear-scan port has no address dependence at all, so `trail` is
//!   accepted and ignored.
//! - The runner's `strtol`/`strtoull` accept C integer syntax; the
//!   scripts only use plain non-negative decimals, which this port parses
//!   strictly (a malformed script aborts the replay instead of wrapping).

use std::collections::BTreeMap;
use std::path::PathBuf;

use obs_video_bitstream::nal::find_startcode;

fn conformance_path(parts: &[&str]) -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.push("../../test/conformance");
    for part in parts {
        p.push(part);
    }
    p
}

/// Tokenises one script line (port of `script_tokenize` in
/// `test/conformance/gen/script.h`: whitespace-separated tokens; a token
/// starting with `#` ends the line — the rest is a comment; `"..."` tokens
/// carry the C escapes `\n \t \r \\ \" \xHH`).
fn tokenize(line: &str, lineno: usize) -> Vec<String> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= b.len() || b[i] == b'#' {
            break;
        }
        if b[i] == b'"' {
            i += 1;
            let mut tok = Vec::new();
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 1;
                    match b[i] {
                        b'n' => tok.push(b'\n'),
                        b't' => tok.push(b'\t'),
                        b'r' => tok.push(b'\r'),
                        b'x' => {
                            let hi = b.get(i + 1).copied().and_then(hexval).expect("\\x hex");
                            let lo = b.get(i + 2).copied().and_then(hexval).expect("\\x hex");
                            tok.push(hi * 16 + lo);
                            i += 2;
                        }
                        c => tok.push(c),
                    }
                } else {
                    tok.push(b[i]);
                }
                i += 1;
            }
            if i >= b.len() {
                // C's script_tokenize exits(2) here ("unterminated string
                // at line %d", gen/script.h) — a hand-authored script with
                // a missing closing quote must not mis-tokenize silently.
                panic!("script line {lineno}: unterminated quote");
            }
            i += 1; // the closing quote
            out.push(String::from_utf8_lossy(&tok).into_owned());
        } else {
            let start = i;
            while i < b.len() && !matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
                i += 1;
            }
            out.push(line[start..i].to_string());
        }
    }
    out
}

fn hexval(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// A DATA hex string (`script_parse_hex`: `-` is the empty buffer; the
/// byte count is `len / 2`, odd tails dropped). Test scripts only carry
/// well-formed hex — anything else aborts the replay.
fn parse_hex(s: &str) -> Vec<u8> {
    if s == "-" {
        return Vec::new();
    }
    let b = s.as_bytes();
    let n = b.len() / 2;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let hi = hexval(b[2 * i]).unwrap_or_else(|| panic!("bad hex in {s:?}"));
        let lo = hexval(b[2 * i + 1]).unwrap_or_else(|| panic!("bad hex in {s:?}"));
        out.push(hi * 16 + lo);
    }
    out
}

/// A non-negative integer argument (`strtol`/`strtoull` base 0 in the C
/// runner; the scripts only use plain decimals).
fn parse_num(s: &str) -> usize {
    s.parse::<usize>()
        .unwrap_or_else(|e| panic!("bad number {s:?}: {e}"))
}

struct Runner {
    bufs: BTreeMap<String, Vec<u8>>,
    out: String,
}

impl Runner {
    /// Resolves a DATA argument: `-`/hex literal, `@name` buffer
    /// (`@null` belongs to script 18 — P2-18 scope, defect D-5).
    fn resolve(&self, arg: &str) -> Vec<u8> {
        match arg.strip_prefix('@') {
            Some(name) => self
                .bufs
                .get(name)
                .unwrap_or_else(|| panic!("unknown buffer @{name}"))
                .clone(),
            None => parse_hex(arg),
        }
    }

    fn run(&mut self, script: &str) {
        for (lineno, line) in script.lines().enumerate() {
            let a = tokenize(line, lineno + 1);
            if a.is_empty() {
                continue;
            }
            let ctx = || panic!("script line {}: {}", lineno + 1, line.trim());
            match a[0].as_str() {
                "echo" => {
                    assert!(a.len() >= 2, "{}", ctx());
                    self.out.push_str(&format!("echo {}\n", a[1]));
                }
                "find" | "avc_find" => {
                    assert!(a.len() >= 2, "{}", ctx());
                    let data = self.resolve(&a[1]);
                    let start = a.get(2).map_or(0, |s| parse_num(s));
                    let end = a.get(3).map_or(data.len(), |s| parse_num(s));
                    // avc_find: obs_avc_find_startcode is the identical
                    // wrapper (S-012 R04) — the same function.
                    let r = find_startcode(&data, start, end);
                    self.out.push_str(&format!("{} {}\n", a[0], r));
                }
                "trail" => {
                    // Accepted for script parity; see the module docs (R03:
                    // alignment-independence makes it unobservable).
                    assert!(a.len() >= 2, "{}", ctx());
                    parse_num(&a[1]);
                }
                "rep" => {
                    assert!(a.len() >= 4, "{}", ctx());
                    let count = parse_num(&a[2]);
                    let unit = parse_hex(&a[3]);
                    let mut acc = Vec::with_capacity(count * unit.len());
                    for _ in 0..count {
                        acc.extend_from_slice(&unit);
                    }
                    self.bufs.insert(a[1].clone(), acc);
                }
                "cat" => {
                    // C runner: `script_need(&sl, 2)` — zero data tokens is
                    // valid and defines an EMPTY buffer.
                    assert!(a.len() >= 2, "{}", ctx());
                    let mut acc = Vec::new();
                    for arg in &a[2..] {
                        acc.extend_from_slice(&self.resolve(arg));
                    }
                    self.bufs.insert(a[1].clone(), acc);
                }
                "buf" => {
                    // C runner: `script_need(&sl, 2)` — zero hex tokens is
                    // valid and defines an EMPTY buffer.
                    assert!(a.len() >= 2, "{}", ctx());
                    let mut acc = Vec::new();
                    for tok in &a[2..] {
                        acc.extend_from_slice(&parse_hex(tok));
                    }
                    self.bufs.insert(a[1].clone(), acc);
                }
                other => panic!(
                    "script line {}: unsupported command {other:?} \
                     (owned by P2-18/P2-19/P2-20 — only the find scripts \
                     01/02 are replayed here)",
                    lineno + 1
                ),
            }
        }
    }
}

/// Replay one script through the harness and return the runner output.
fn replay(name: &str) -> String {
    let script_path = conformance_path(&["scripts", "nal", &format!("{name}.script")]);
    let text = std::fs::read_to_string(&script_path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", script_path.display()));
    let mut r = Runner {
        bufs: BTreeMap::new(),
        out: String::new(),
    };
    r.run(&text);
    r.out
}

fn expected(name: &str) -> String {
    let path = conformance_path(&["vectors", "nal", &format!("{name}.expected")]);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

#[test]
fn vector_01_startcode_basic() {
    // P2-17.1: R01–R05 + the avc_find alias (the done-when vectors).
    assert_eq!(replay("01-startcode-basic"), expected("01-startcode-basic"));
}

#[test]
fn vector_02_startcode_quirks() {
    // P2-17.1 pitfall Q-1 (R03): the start code in the last three bytes,
    // END limits, alignment independence, long buffers.
    assert_eq!(
        replay("02-startcode-quirks"),
        expected("02-startcode-quirks")
    );
}
