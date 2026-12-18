//! The S-012 nal conformance replay harness (test tooling, not part of the
//! crate): a Rust port of the C runner's script loop
//! (`test/conformance/gen/nal_runner.c` + `gen/harness.h` + `gen/script.h`)
//! shared by the replay test files of this crate —
//! `nal_vectors.rs` (P2-17: the `find` scripts) and `avc_vectors.rs`
//! (P2-18: the `avc_*` scripts) — driving the real production code and
//! comparing against the committed C-generated vectors
//! (`test/conformance/vectors/nal/*.expected`).
//!
//! The harness covers the script-language plumbing every area script needs
//! (`echo`, `buf`, `cat`, `rep`, `trail`) plus the P2-17 `find`/`avc_find`
//! commands; every other command is delegated to the caller's handler (the
//! `avc_*` commands live in `avc_vectors.rs`; the hevc/av1 commands belong
//! to P2-19/P2-20 and are not implemented here).
//!
//! Differences from the C runner (all unobservable for the replayed
//! scripts):
//!
//! - The C runner `fork`s per data command and places the input right
//!   before an inaccessible page to turn out-of-bounds reads into a crash
//!   (`<cmd> crash` output). The ported functions stay within the buffer
//!   for in-range inputs and the Rust code is bound-checked by
//!   construction, so there is no crash case to reproduce.
//! - `trail N` fills N 0xA5 bytes after the input in the C runner — it
//!   only shifts the input's address (which the C word-at-a-time scan
//!   aligns on). S-012 R03: the result never depends on alignment, and
//!   the linear-scan port has no address dependence at all, so `trail` is
//!   accepted and ignored.
//! - The runner's `strtol`/`strtoull`/`atoi` accept C integer syntax; the
//!   scripts only use plain non-negative decimals, which this port parses
//!   strictly (a malformed script aborts the replay instead of wrapping).
//! - The `@null` data argument (script `18-defects-null-input`, defect
//!   D-5) is not supported: the C runner runs it as an empty, non-NULL
//!   buffer, and script 18 mixes in the hevc/av1 commands (P2-19/P2-20
//!   scope). The empty-input behaviour (R80) is pinned by the unit tests
//!   and the differential fuzz target instead.

use std::collections::BTreeMap;
use std::path::PathBuf;

use obs_video_bitstream::nal::find_startcode;

/// A path under `test/conformance/`.
pub fn conformance_path(parts: &[&str]) -> PathBuf {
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
pub fn tokenize(line: &str, lineno: usize) -> Vec<String> {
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
pub fn parse_hex(s: &str) -> Vec<u8> {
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
pub fn parse_num(s: &str) -> usize {
    s.parse::<usize>()
        .unwrap_or_else(|e| panic!("bad number {s:?}: {e}"))
}

/// A signed integer argument (`atoi` in the C runner — the `avc_priority`
/// PRIORITY / `avc_packet` PRIORITY+KEYFRAME arguments; the scripts only
/// use plain decimals). Used by the `avc_vectors.rs` replay only — the
/// `nal_vectors.rs` binary compiles this module too and never references
/// it (hence the allow).
#[allow(dead_code)]
pub fn parse_int(s: &str) -> i32 {
    s.parse::<i32>()
        .unwrap_or_else(|e| panic!("bad integer {s:?}: {e}"))
}

/// The replay state: the script's named buffers + the runner output.
pub struct Runner {
    pub bufs: BTreeMap<String, Vec<u8>>,
    pub out: String,
}

impl Runner {
    /// Resolves a DATA argument: `-`/hex literal or `@name` buffer.
    pub fn resolve(&self, arg: &str) -> Vec<u8> {
        match arg.strip_prefix('@') {
            Some(name) => self
                .bufs
                .get(name)
                .unwrap_or_else(|| panic!("unknown buffer @{name}"))
                .clone(),
            None => parse_hex(arg),
        }
    }

    /// Runs one script. The plumbing commands (`echo`, `buf`, `cat`,
    /// `rep`, `trail`, `find`, `avc_find`) are handled here; every other
    /// command is delegated to `command` with the full token slice (the
    /// handler decides what an area's scripts may use).
    pub fn run(&mut self, script: &str, mut command: impl FnMut(&mut Runner, &[String])) {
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
                _ => command(self, &a),
            }
        }
    }
}

/// Replay one script through the harness (fresh state per script — the C
/// runner's fork-per-script has no shared-state observable here) and
/// return the runner output.
pub fn replay_with(name: &str, mut command: impl FnMut(&mut Runner, &[String])) -> String {
    let script_path = conformance_path(&["scripts", "nal", &format!("{name}.script")]);
    let text = std::fs::read_to_string(&script_path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", script_path.display()));
    let mut r = Runner {
        bufs: BTreeMap::new(),
        out: String::new(),
    };
    r.run(&text, &mut command);
    r.out
}

/// The committed C-generated expectation for one script.
pub fn expected(name: &str) -> String {
    let path = conformance_path(&["vectors", "nal", &format!("{name}.expected")]);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// The C runner's `print_hexv` value for one output: `-` for an empty
/// buffer, else the lowercase hex bytes. Used by the `avc_vectors.rs`
/// replay only (see `parse_int` — hence the allow).
#[allow(dead_code)]
pub fn hex_or_dash(b: &[u8]) -> String {
    if b.is_empty() {
        return "-".to_string();
    }
    let mut s = String::with_capacity(b.len() * 2);
    for byte in b {
        s.push(char::from_digit(u32::from(byte >> 4), 16).unwrap());
        s.push(char::from_digit(u32::from(byte & 0xf), 16).unwrap());
    }
    s
}
