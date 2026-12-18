//! The P2-21.1 caption conformance replay harness (test tooling, not part
//! of the crate): a Rust port of the C runner's script loop
//! (`test/conformance/gen/caption_runner.c` + `gen/harness.h` +
//! `gen/script.h`) shared by the replay test files of this crate —
//! `caption_vectors.rs` (P2-21.1: the `eia608`/`utf8`/`from_utf8`/`cc`/
//! `sei_*`/`cea708_*`/`frame_to_sei`/`caption_clear` commands) — driving
//! the real production code and comparing against the committed
//! C-generated vectors (`test/conformance/vectors/caption/*.expected`).
//!
//! The harness covers the script-language plumbing every area script needs
//! (`echo`, `buf`, `cat`, `rep`, `trail`); every other command is delegated
//! to the caller's handler (`caption_vectors.rs`).
//!
//! Differences from the C runner (all unobservable for the replayed
//! scripts):
//!
//! - The C runner guard-copies every data buffer so its last byte sits
//!   directly before an inaccessible page (a read past the end kills the
//!   run loudly). There is no per-command fork (unlike `gen/nal_runner.c`):
//!   the caption scripts pin error STATUS paths, not crash paths — a crash
//!   fails vector generation visibly. The Rust code is bound-checked by
//!   construction, so there is no crash case to reproduce.
//! - `trail N` fills N 0xA5 bytes after the input in the C runner — it only
//!   shifts the input's address. The port has no address dependence, so
//!   `trail` is accepted and ignored.
//! - The runner's `strtod`/`strtol` accept C numeric syntax; the scripts
//!   only use plain decimals, which this port parses strictly (a malformed
//!   script aborts the replay instead of wrapping).

use std::collections::BTreeMap;
use std::path::PathBuf;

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
                // at line %d", gen/script.h).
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

/// A double argument (`strtod` in the C runner; the scripts only use
/// plain decimals — the `%.6f` outputs need exact binary values).
pub fn parse_dbl(s: &str) -> f64 {
    s.parse::<f64>()
        .unwrap_or_else(|e| panic!("bad double {s:?}: {e}"))
}

/// The C runner's `print_hex` value for one output: `-` for an empty
/// buffer, else the lowercase hex bytes.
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

/// The C runner's `status_name` (`libcaption_stauts_t`).
pub fn status_name(s: obs_caption::Status) -> &'static str {
    match s {
        obs_caption::Status::Ok => "ok",
        obs_caption::Status::Ready => "ready",
        obs_caption::Status::Error => "error",
    }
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
    /// `rep`, `trail`) are handled here; every other command is delegated
    /// to `command` with the full token slice (the handler decides what an
    /// area's scripts may use).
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
                "trail" => {
                    // Accepted for script parity; see the module docs.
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
/// runner has no shared state across scripts here) and return the runner
/// output.
pub fn replay_with(name: &str, mut command: impl FnMut(&mut Runner, &[String])) -> String {
    let script_path = conformance_path(&["scripts", "caption", &format!("{name}.script")]);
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
    let path = conformance_path(&["vectors", "caption", &format!("{name}.expected")]);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}
