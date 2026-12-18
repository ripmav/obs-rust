//! The S-041 encoutput conformance replay harness (test tooling, not part
//! of the crate): a Rust port of the **in-scope** command loop of
//! `test/conformance/gen/encoutput_runner.c` (the C runner's `main` + the
//! fake encoder/output plugins + the fake core's media/clock layer), shared
//! by the replay test files of this crate —
//!
//! - `packet_path_vectors.rs` (P2-22.3: `enc_packet_path`,
//!   `enc_hold_bframes`), and
//! - `pause_vectors.rs` (P2-22.2: `enc_pause_resume`),
//!
//! driving the real production code ([`obs_encoder_output`]'s packet path,
//! timestamps and pause logic) and comparing against the committed
//! C-generated vectors (`test/conformance/vectors/encoutput/*.expected`).
//!
//! # Scope
//!
//! The C runner drives the whole encoder/output object stack; the object
//! models (lifetimes, signals, the interleaver, the delay buffer, the audio
//! pipeline) are Phase 4 (P4-22/P4-23, P2-23/P2-24). This harness models
//! only what the P2-22 packet-side surface observes, and the replays
//! compare the **packet-path + pause lines** of the vectors (the
//! `plugin out … pkt`, `emit_ts`, `pause`, `pausestate`, `pausecheck`,
//! `pausereset`, `encstate` and `echo` lines — see the test matrices); the
//! remaining lines (creation logs, signals, stop sequences) are object
//! lifecycle context owned by P4-22/P4-23.
//!
//! Modeled C behaviour (each pinned by the vectors):
//!
//! - encoder creation timebases (obs-encoder.c:1225–1265: video
//!   `tb = fps_den/fps_num`, audio `tb = 1/sample_rate`);
//! - the output start path (autobegin: plugin create → initialise →
//!   `obs_encoder_start` — the first callback registers the output's
//!   `default_encoded_callback` sink, resets the pause state and activates
//!   the encoder, R05);
//! - `emit`/`emit_ts` (the runner's `emit_packet`: packet defaults, the
//!   runner-static `serial` payload fill, `send_off_encoder_packet` — the
//!   real ported path);
//! - `vframe` (the runner's `eo_feed_video` → `receive_video`, R06: the
//!   pause check holds the frame, `start_ts` = the first accepted frame's
//!   timestamp, `frame.pts = cur_pts`, the fake plugin's encode model —
//!   `gen/encoutput_runner.c` `fenc_encode`: hold / dts_delay / kf / the
//!   per-encoder `calls & 0xff` payload fill — then
//!   `send_off_encoder_packet`, and `cur_pts += timebase_num *
//!   frame_rate_divisor` on success);
//! - the pause commands (the real `obs_output_pause` guards +
//!   `obs_encoded_output_pause` shape from obs-output.c:705–850, driving
//!   the ported [`PauseData`] transitions);
//! - `encstate` (the runner's inspection line — all fields, including the
//!   object-ish `init/active/callbacks/paired/outputs`; `paired` is 0 in
//!   every replayed script — the AV pairing is `enc_flow_sync`'s, deferred
//!   to P4-22).
//!
// The harness is the union of the in-scope command loops of this crate's
// replay test files; each test binary drives only a subset (the
// packet-path replays carry no pause commands, the pause replay no
// audio-ish ones, the delay replays the output-level dl_* commands), so
// the per-binary-unused methods/fields are structural, not dead weight
// (the C runner is one binary for the whole area).
#![allow(dead_code)]

//! Not modeled (panics with the owning subtask): `aframe` (the audio
//! pipeline, R07 — P4-22), `queue`/`state`/`info` (the interleaver /
//! output object — P2-24/P4-23), `fire`/`reconnect_*` (P4-23), the
//! `encoder_packet_time` records (R09 — out of S-041 scope, §1.2; the
//! runner queues them for `emit` but no line observes them), the `set_*
//! ENC -` detach (unused by the replayed scripts).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

pub mod delay;

use obs_encoder_output::packet::EncoderPacket;
use obs_encoder_output::packet_path::{CallbackSink, EncoderType, PacketPathState, SeiSource};

/// A path under `test/conformance/`.
#[must_use]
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
#[must_use]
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
                // C's script_tokenize exits(2) here ("unterminated string at
                // line %d", gen/script.h).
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

/// The committed vector's lines (`vectors/<area>/<name>.expected`).
#[must_use]
pub fn expected_lines(area: &str, name: &str) -> Vec<String> {
    let path = conformance_path(&["vectors", area, &format!("{name}.expected")]);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    text.lines().map(str::to_string).collect()
}

/// The script's tokenised non-empty lines (`scripts/<area>/<name>.script`).
#[must_use]
pub fn script_lines(area: &str, name: &str) -> Vec<(usize, Vec<String>)> {
    let path = conformance_path(&["scripts", area, &format!("{name}.script")]);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    text.lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let a = tokenize(line, i + 1);
            (!a.is_empty()).then_some((i + 1, a))
        })
        .collect()
}

// ── the runner's flag values (obs-output.h) ─────────────────────────────────

const OBS_OUTPUT_VIDEO: u32 = 1;
const OBS_OUTPUT_AUDIO: u32 = 2;
const OBS_OUTPUT_AV: u32 = 3;
const OBS_OUTPUT_ENCODED: u32 = 4;
const OBS_OUTPUT_SERVICE: u32 = 8;
const OBS_OUTPUT_MULTI_TRACK_AUDIO: u32 = 16;
const OBS_OUTPUT_MULTI_TRACK_VIDEO: u32 = 64;
const OBS_OUTPUT_CAN_PAUSE: u32 = 32;

// ── the fake tables (gen/encoutput_runner.c's ecfg/ocfg) ────────────────────

/// One `venc`/`aenc` configuration (the runner's `struct ecfg`).
#[derive(Debug, Clone)]
pub struct EncCfg {
    pub name: String,
    pub video: bool,
    pub kf: i64,
    pub dts_delay: i64,
    pub hold: i64,
    pub size: usize,
    pub sei: Vec<u8>,
}

/// One `out` configuration (the runner's `struct ocfg`, in-scope fields).
#[derive(Debug, Clone)]
pub struct OutCfg {
    pub name: String,
    pub flags: u32,
    pub autobegin: bool,
}

/// Per-encoder runtime state (the runner's `ecfg` + the encoder object
/// fields the `encstate` line prints).
struct EncState {
    cfg: EncCfg,
    /// `encoder->timebase_num/den` (set by `set_video`/`set_audio`; 0/0
    /// without media — obs-encoder.c:1225–1265).
    tb_num: i32,
    tb_den: i32,
    has_media: bool,
    /// The ported packet-path state (the production code under test).
    pp: PacketPathState,
    /// `encoder->initialized` (R04).
    initialized: bool,
    /// `encoder->active` (obs-encoder.c:22 — set by the first
    /// `obs_encoder_start`, cleared by the stop/shutdown).
    active: bool,
    /// The output-side `paused` flag the pause path sets per encoder
    /// (P4-23's surface; the traces drive it as fake input).
    paused: bool,
    /// `encoder->cur_pts` (R06(d)/R07 — not reset by stop).
    cur_pts: i64,
    /// The fake plugin's encode call counter (`ecfg.calls`).
    calls: i64,
    /// `encoder->outputs.num` (attached outputs — set at
    /// `set_video_encoder2`/`set_audio_encoder`, obs-output.c:1049).
    outputs: usize,
    /// `encoder->paired_encoders.num` — 0 in every replayed script (the AV
    /// pairing is `enc_flow_sync`'s, P4-22).
    paired: usize,
    /// The fake plugin's packet payload (`ecfg.buf`, filled with
    /// `calls & 0xff` by `fenc_encode` — persistent, as in the C's static
    /// table; the sinks read it synchronously inside `send_off`).
    payload_buf: [u8; 256],
}

/// The encoutput replay harness (see the module docs).
pub struct Harness {
    enc_cfgs: Vec<EncCfg>,
    encs: Vec<EncState>,
    out_cfgs: Vec<OutCfg>,
    /// output name → (active, paused).
    outs: BTreeMap<String, (bool, bool)>,
    /// output name → its attached encoders in slot order
    /// (encoder name, slot index, video) — the order the output's
    /// begin_data_capture starts them in.
    out_encs: BTreeMap<String, Vec<(String, usize, bool)>>,
    fps_num: u32,
    fps_den: u32,
    sample_rate: u32,
    clock: u64,
    interval_ns: u64,
    /// The runner-static `emit` payload + serial (`gen/encoutput_runner.c`
    /// `emit`'s `static uint8_t data[256]` / `static uint8_t serial`).
    emit_buf: [u8; 256],
    emit_serial: u8,
    /// The trace channel — shared with the plugin sinks (they print exactly
    /// like the C runner's `fout_packet`/`print_pkt` on stdout).
    trace: Rc<RefCell<Vec<String>>>,
}

impl Harness {
    #[must_use]
    pub fn new() -> Self {
        Self {
            enc_cfgs: Vec::new(),
            encs: Vec::new(),
            out_cfgs: Vec::new(),
            outs: BTreeMap::new(),
            out_encs: BTreeMap::new(),
            fps_num: 30,
            fps_den: 1,
            sample_rate: 48000,
            clock: 0,
            interval_ns: 1_000_000_000 / 30,
            emit_buf: [0; 256],
            emit_serial: 0,
            trace: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// The collected trace lines (the in-scope subset the replays compare).
    #[must_use]
    pub fn output(&self) -> String {
        let mut s = String::new();
        for line in self.trace.borrow().iter() {
            s.push_str(line);
            s.push('\n');
        }
        s
    }

    /// Filter the committed vector down to the lines this harness
    /// reproduces (the P2-22 packet-path + pause surface — see the module
    /// docs and the test matrices for the deferral of the rest). The
    /// `plugin out … pkt`/`packet NULL` match excludes the fake plugin's
    /// lifecycle lines (`plugin out X start|stop ts=…|destroy|
    /// begin_data_capture -> …` — P4-23 context). The `--- ` prefix
    /// matches the scripts' `echo` lines (the runner prints the echoed
    /// text without a prefix; every `echo` in the replayed scripts starts
    /// with `--- `).
    #[must_use]
    pub fn filter_vector(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .filter(|l| {
                (l.starts_with("plugin out ")
                    && (l.contains(" pkt ") || l.contains(" packet NULL")))
                    || l.starts_with("emit_ts ")
                    || l.starts_with("pause ")
                    || l.starts_with("pausestate ")
                    || l.starts_with("pausecheck ")
                    || l.starts_with("pausereset ")
                    || l.starts_with("encstate ")
                    || l.starts_with("--- ")
            })
            .cloned()
            .collect()
    }

    // ── key=value parsing (the runner's kv/kvl) ──────────────────────────

    fn kv(a: &[String], from: usize, key: &str) -> Option<String> {
        let prefix = format!("{key}=");
        a[from..]
            .iter()
            .find(|t| t.starts_with(&prefix))
            .map(|t| t[prefix.len()..].to_string())
    }

    fn kvl(a: &[String], from: usize, key: &str, def: i64) -> i64 {
        Self::kv(a, from, key)
            .map(|v| {
                v.parse::<i64>()
                    .unwrap_or_else(|e| panic!("parsing {key}={v}: {e}"))
            })
            .unwrap_or(def)
    }

    fn parse_flags(s: &str) -> u32 {
        let mut f = 0;
        for t in s.split(',') {
            match t {
                "video" => f |= OBS_OUTPUT_VIDEO,
                "audio" => f |= OBS_OUTPUT_AUDIO,
                "av" => f |= OBS_OUTPUT_AV,
                "encoded" => f |= OBS_OUTPUT_ENCODED,
                "service" => f |= OBS_OUTPUT_SERVICE,
                "multi_a" => f |= OBS_OUTPUT_MULTI_TRACK_AUDIO,
                "multi_v" => f |= OBS_OUTPUT_MULTI_TRACK_VIDEO,
                "pause" => f |= OBS_OUTPUT_CAN_PAUSE,
                other => panic!("unknown flag {other}"),
            }
        }
        f
    }

    fn find_enc(&self, name: &str) -> usize {
        self.encs
            .iter()
            .position(|e| e.cfg.name == name)
            .unwrap_or_else(|| panic!("unknown encoder {name}"))
    }

    fn find_out(&self, name: &str) -> usize {
        self.out_cfgs
            .iter()
            .position(|o| o.name == name)
            .unwrap_or_else(|| panic!("unknown output {name}"))
    }

    // ── commands ──────────────────────────────────────────────────────────

    /// `video FPSNUM FPSDEN W H` — the fake media config; the interval the
    /// pause path uses (the stub fix mirrors obs.c:697).
    pub fn cmd_video(&mut self, a: &[String]) {
        self.fps_num = a[1].parse().expect("fps_num");
        self.fps_den = a[2].parse().expect("fps_den");
        self.interval_ns = 1_000_000_000 * u64::from(self.fps_den) / u64::from(self.fps_num);
    }

    /// `audio RATE`.
    pub fn cmd_audio(&mut self, a: &[String]) {
        self.sample_rate = a[1].parse().expect("rate");
    }

    /// `clock NS` — the fake `os_gettime_ns`.
    pub fn cmd_clock(&mut self, a: &[String]) {
        self.clock = a[1].parse().expect("clock");
    }

    /// `echo TEXT...` — the runner prints the joined args (no prefix).
    pub fn cmd_echo(&mut self, a: &[String]) {
        self.trace.borrow_mut().push(a[1..].join(" "));
    }

    /// `venc NAME [kf=] [dts_delay=] [hold=] [fail_at=] [size=] [sei=HEX]
    /// [frame_size=] [mixer=] [caps=] [create_fail=] [nomedia=] [divisor=]`
    /// (the runner's venc/aenc branch — the in-scope fields; the rest are
    /// parsed-and-ignored like the runner's kv/kvl defaults).
    pub fn cmd_venc(&mut self, a: &[String], video: bool) {
        let name = a[1].clone();
        let mut sei = Vec::new();
        if let Some(hex) = Self::kv(a, 2, "sei") {
            let b = hex.as_bytes();
            for i in 0..b.len() / 2 {
                let hi = hexval(b[2 * i]).expect("sei hex");
                let lo = hexval(b[2 * i + 1]).expect("sei hex");
                sei.push(hi * 16 + lo);
            }
        }
        let cfg = EncCfg {
            name: name.clone(),
            video,
            kf: Self::kvl(a, 2, "kf", 0),
            dts_delay: Self::kvl(a, 2, "dts_delay", 0),
            hold: Self::kvl(a, 2, "hold", 0),
            size: usize::try_from(Self::kvl(a, 2, "size", 4)).expect("size"),
            sei,
        };
        // creation: the runner binds the media unless nomedia=1.
        let nomedia = Self::kvl(a, 2, "nomedia", 0) != 0;
        let (tb_num, tb_den, has_media) = if nomedia {
            (0, 0, false)
        } else if video {
            (self.fps_den as i32, self.fps_num as i32, true)
        } else {
            (1, self.sample_rate as i32, true)
        };
        let encoder_type = if video {
            EncoderType::Video
        } else {
            EncoderType::Audio
        };
        let sei_src: SeiSource = if cfg.sei.is_empty() {
            None
        } else {
            Some(cfg.sei.clone())
        };
        self.enc_cfgs.push(cfg.clone());
        self.encs.push(EncState {
            cfg,
            tb_num,
            tb_den,
            has_media,
            pp: PacketPathState::new(encoder_type, sei_src),
            initialized: false,
            active: false,
            paused: false,
            cur_pts: 0,
            calls: 0,
            outputs: 0,
            paired: 0,
            payload_buf: [0; 256],
        });
    }

    /// `out NAME FLAGS [start_ok=] [autobegin=] [autoend=] [fail_code=]`.
    pub fn cmd_out(&mut self, a: &[String]) {
        let cfg = OutCfg {
            name: a[1].clone(),
            flags: Self::parse_flags(&a[2]),
            autobegin: Self::kvl(a, 3, "autobegin", 0) != 0,
        };
        self.outs.insert(cfg.name.clone(), (false, false));
        self.out_encs.insert(cfg.name.clone(), Vec::new());
        self.out_cfgs.push(cfg);
    }

    /// `set_venc|set_aenc OUT ENC|- [IDX]` — attach (the runner's branch;
    /// `obs_encoder_add_output` happens at set time, obs-output.c:1049).
    /// The `-` detach is not modeled (unused by the replayed scripts).
    pub fn cmd_set_enc(&mut self, a: &[String], video: bool) {
        let out_name = a[1].clone();
        let enc_name = a[2].clone();
        let idx: usize = if a.len() > 3 {
            a[3].parse().expect("idx")
        } else {
            0
        };
        if enc_name == "-" {
            return;
        }
        let ei = self.find_enc(&enc_name);
        self.encs[ei].outputs += 1;
        self.out_encs
            .entry(out_name)
            .or_default()
            .push((enc_name, idx, video));
    }

    /// `start OUT` — the output start (autobegin: plugin create →
    /// initialise → `obs_encoder_start` per attached encoder: the first
    /// callback registers the output's `default_encoded_callback` sink,
    /// resets the pause state and activates the encoder — R05; the fake
    /// plugin's `calls` reset on create).
    pub fn cmd_start(&mut self, a: &[String]) {
        let name = a[1].clone();
        let oi = self.find_out(&name);
        let autobegin = self.out_cfgs[oi].autobegin;
        self.outs.insert(name.clone(), (true, false));
        if !autobegin {
            return;
        }
        // begin_data_capture → initialize_encoders + encoder start, in
        // attachment (slot) order.
        let attached = self.out_encs.get(&name).cloned().unwrap_or_default();
        for (enc_name, track_idx, _video) in attached {
            let ei = self.find_enc(&enc_name);
            // plugin create (R04): initialised, calls reset.
            self.encs[ei].initialized = true;
            self.encs[ei].calls = 0;
            // obs_encoder_start (R05): register the output's sink, reset
            // the pause state, activate.
            let sink = self.output_sink(&name, track_idx);
            self.encs[ei].pp.add_callback(sink);
            self.encs[ei].pp.pause.reset();
            self.encs[ei].active = true;
        }
    }

    /// The output's `default_encoded_callback` (obs-output.c:2309) as a
    /// packet-path sink: stamp the track index, print the plugin `pkt` line
    /// (the runner's `print_pkt` format), count video frames.
    fn output_sink(&self, out_name: &str, track_idx: usize) -> CallbackSink {
        let out_name = out_name.to_string();
        let trace = Rc::clone(&self.trace);
        Box::new(move |pkt: &mut EncoderPacket| {
            pkt.track_idx = track_idx;
            let t = if pkt.encoder_type == EncoderType::Video {
                'V'
            } else {
                'A'
            };
            let b0 = if pkt.size > 0 {
                // SAFETY: the packet contract — a non-NULL `data` with
                // `size > 0` points at `size` readable bytes (the runner's
                // `print_pkt` reads `p->data[0]` the same way; the payload
                // buffers are persistent — EncState.payload_buf / the
                // harness emit_buf / the SEI-prefix Vec, all alive across
                // the sink call).
                unsafe { *pkt.data }
            } else {
                0
            };
            trace.borrow_mut().push(format!(
                "plugin out {out_name} pkt {t}{track_idx} pts={} dts={} usec={} kf={} size={} tb={}/{} b0={b0:02x}",
                pkt.pts,
                pkt.dts,
                pkt.dts_usec,
                i64::from(pkt.keyframe),
                pkt.size,
                pkt.timebase_num,
                pkt.timebase_den,
            ));
        })
    }

    /// `stop OUT` — the output stop: the attached encoders shut down
    /// (obs_encoder_stop → shutdown: `first_received`/`offset_usec`/
    /// `start_ts` cleared, `initialized`/`active` cleared, callbacks freed;
    /// `cur_pts` NOT reset — R05).
    pub fn cmd_stop(&mut self, a: &[String]) {
        let name = a[1].clone();
        self.outs.insert(name.clone(), (false, false));
        let attached = self.out_encs.get(&name).cloned().unwrap_or_default();
        for (enc_name, _idx, _video) in attached {
            let ei = self.find_enc(&enc_name);
            let encoder_type = self.encs[ei].pp.encoder_type;
            let sei = if self.encs[ei].cfg.sei.is_empty() {
                None
            } else {
                Some(self.encs[ei].cfg.sei.clone())
            };
            self.encs[ei].pp = PacketPathState::new(encoder_type, sei);
            self.encs[ei].initialized = false;
            self.encs[ei].active = false;
            self.encs[ei].paused = false;
        }
    }

    /// `enc_start_ts ENC NS` — the runner's test hook poking the encoder's
    /// start timestamp.
    pub fn cmd_enc_start_ts(&mut self, a: &[String]) {
        let ei = self.find_enc(&a[1]);
        self.encs[ei].pp.start_ts = a[2].parse().expect("start_ts");
    }

    /// `encstate ENC` — the runner's inspection line (all fields).
    pub fn cmd_encstate(&mut self, a: &[String]) {
        let ei = self.find_enc(&a[1]);
        let e = &self.encs[ei];
        self.trace.borrow_mut().push(format!(
            "encstate {} init={} active={} first_received={} start_ts={} offset_usec={} cur_pts={} frames={} callbacks={} paired={} outputs={}",
            e.cfg.name,
            i64::from(e.initialized),
            i64::from(e.active),
            i64::from(e.pp.first_received),
            e.pp.start_ts,
            e.pp.offset_usec,
            e.cur_pts,
            e.pp.encoded_frames,
            e.pp.callbacks.len(),
            e.paired,
            e.outputs,
        ));
    }

    /// `emit ENC PTS DTS KF [SIZE [TBNUM TBDEN]]` — inject one packet
    /// through the real `send_off_encoder_packet` (the runner's
    /// `emit_packet`; returns the `dts_usec`/`sys_dts_usec` pair for
    /// `emit_ts`).
    // The C builds `struct encoder_packet p = {0}` and then assigns the
    // fields (gen/encoutput_runner.c `emit`) — the port mirrors the
    // zero-init-then-assign shape; every field of the ABI struct is
    // explicitly accounted for (the rest stays zero, as in the C).
    #[allow(clippy::field_reassign_with_default)]
    fn emit(&mut self, a: &[String]) -> (i64, i64) {
        let ei = self.find_enc(&a[1]);
        let video = self.encs[ei].cfg.video;
        let (tb_num, tb_den) = (self.encs[ei].tb_num, self.encs[ei].tb_den);
        let mut p = EncoderPacket::default();
        p.encoder_type = if video {
            EncoderType::Video
        } else {
            EncoderType::Audio
        };
        p.pts = a[2].parse().expect("pts");
        p.dts = a[3].parse().expect("dts");
        p.keyframe = a[4].parse::<i64>().expect("kf") != 0;
        p.size = if a.len() > 5 {
            a[5].parse().expect("size")
        } else {
            4
        };
        p.timebase_num = if a.len() > 7 {
            a[6].parse().expect("tbn")
        } else if video {
            tb_num
        } else {
            1
        };
        p.timebase_den = if a.len() > 7 {
            a[7].parse().expect("tbd")
        } else {
            tb_den
        };
        // (the runner queues an encoder_packet_time record for video —
        // R09 metrics, out of S-041 scope §1.2; no line observes it.)
        self.emit_serial = self.emit_serial.wrapping_add(1);
        self.emit_buf = [self.emit_serial; 256];
        p.data = self.emit_buf.as_mut_ptr();
        assert!(self.encs[ei].pp.send_off_encoder_packet(true, true, &mut p));
        (p.dts_usec, p.sys_dts_usec)
    }

    /// `emit ENC ...` (no result line).
    pub fn cmd_emit(&mut self, a: &[String]) {
        self.emit(a);
    }

    /// `emit_ts ENC ...` — like `emit`, then the `dts_usec`/`sys_dts_usec`
    /// line the runner prints.
    pub fn cmd_emit_ts(&mut self, a: &[String]) {
        let (usec, sys_usec) = self.emit(a);
        self.trace
            .borrow_mut()
            .push(format!("emit_ts {} usec={usec} sys_usec={sys_usec}", a[1]));
    }

    /// `vframe TS` — deliver a raw frame to every connected (started) video
    /// encoder: the `receive_video` model (R06) over the fake plugin.
    pub fn cmd_vframe(&mut self, a: &[String]) {
        let ts: u64 = a[1].parse().expect("ts");
        // The runner delivers to every registered connection, in connection
        // (encoder start) order; the harness iterates the encoder table,
        // which is creation order — identical for the replayed scripts
        // (one video encoder each).
        let n = self.encs.len();
        for ei in 0..n {
            let (video, active, has_media) = {
                let e = &self.encs[ei];
                (e.cfg.video, e.active, e.has_media)
            };
            if !video || !active || !has_media {
                continue;
            }
            self.receive_video(ei, ts);
        }
    }

    /// The `receive_video` model (obs-encoder.c:1580–1640, R06) over the
    /// fake plugin's encode (`fenc_encode`). The paired-encoder gating
    /// (R06(a)) is `enc_flow_sync`'s (P4-22) — `paired` is 0 in every
    /// replayed script.
    fn receive_video(&mut self, ei: usize, ts: u64) {
        // R06(b): the pause check holds the frame (the real ported logic —
        // it also updates `last_video_ts`).
        if self.encs[ei].pp.pause.video_pause_check(ts) {
            return;
        }
        // R06(c): start_ts = the first accepted frame's timestamp.
        if self.encs[ei].pp.start_ts == 0 {
            self.encs[ei].pp.start_ts = ts;
        }
        // do_encode with frame.pts = cur_pts (R06(d)); the replayed scripts
        // never fail an encode (fail_at=0).
        let frame_pts = self.encs[ei].cur_pts;
        let (received, mut pkt) = self.fake_encode(ei, frame_pts);
        assert!(
            self.encs[ei]
                .pp
                .send_off_encoder_packet(true, received, &mut pkt)
        );
        // cur_pts += timebase_num * frame_rate_divisor (divisor 1).
        let step = i64::from(self.encs[ei].tb_num);
        self.encs[ei].cur_pts += step;
    }

    /// The fake plugin's encode (gen/encoutput_runner.c `fenc_encode`):
    /// `calls <= hold` → no packet; else `pts = frame.pts - hold*step`,
    /// `dts = pts - dts_delay*step`, the kf pattern, the `calls & 0xff`
    /// payload fill (the per-encoder persistent buffer, as in the C's
    /// `ecfg.buf`).
    #[allow(clippy::field_reassign_with_default)]
    fn fake_encode(&mut self, ei: usize, frame_pts: i64) -> (bool, EncoderPacket) {
        let (hold, dts_delay, kf, size) = {
            let c = &self.encs[ei].cfg;
            (c.hold, c.dts_delay, c.kf, c.size)
        };
        self.encs[ei].calls += 1;
        let calls = self.encs[ei].calls;
        let (tb_num, tb_den) = (self.encs[ei].tb_num, self.encs[ei].tb_den);
        let mut pkt = EncoderPacket::default();
        pkt.encoder_type = EncoderType::Video;
        // do_encode presets the timebase (divisor 1); the fake video plugin
        // does not override it (only the audio one does).
        pkt.timebase_num = tb_num;
        pkt.timebase_den = tb_den;
        if calls <= hold {
            return (false, pkt);
        }
        let step = i64::from(tb_num);
        pkt.pts = frame_pts - hold * step;
        pkt.dts = pkt.pts - dts_delay * step;
        pkt.keyframe = if kf != 0 {
            (calls - hold - 1) % kf == 0
        } else {
            calls == hold + 1
        };
        pkt.size = size;
        let serial = (calls & 0xff) as u8;
        self.encs[ei].payload_buf = [serial; 256];
        pkt.data = self.encs[ei].payload_buf.as_mut_ptr();
        (true, pkt)
    }

    /// `pause OUT 0|1` — the real `obs_output_pause` guards +
    /// `obs_encoded_output_pause` (obs-output.c:705–850) over the ported
    /// [`PauseData`] transitions.
    pub fn cmd_pause(&mut self, a: &[String]) {
        let name = a[1].clone();
        let pause: bool = a[2].parse::<i64>().expect("0|1") != 0;
        let r = self.output_pause(&name, pause);
        self.trace
            .borrow_mut()
            .push(format!("pause {name} {} -> {r}", a[2]));
    }

    fn output_pause(&mut self, name: &str, pause: bool) -> i64 {
        // obs_output_pause guards (obs-output.c:825–838): valid (always in
        // the harness), CAN_PAUSE, active, already-in-state → true.
        let oi = self.find_out(name);
        let flags = self.out_cfgs[oi].flags;
        let (active, paused) = *self.outs.get(name).expect("output exists");
        if flags & OBS_OUTPUT_CAN_PAUSE == 0 {
            return 0;
        }
        if !active {
            return 0;
        }
        if paused == pause {
            return 1;
        }
        if !self.encoded_output_pause(name, pause) {
            return 0;
        }
        self.outs.insert(name.to_string(), (active, pause));
        1
    }

    /// `obs_encoded_output_pause` (obs-output.c:705): the closest-v-ts from
    /// the FIRST video encoder's pause state, then the per-encoder guards +
    /// transitions (video and audio encoders alike).
    fn encoded_output_pause(&mut self, name: &str, pause: bool) -> bool {
        let attached = self.out_encs.get(name).cloned().unwrap_or_default();
        let Some((first_venc, _, _)) = attached.iter().find(|(_, _, video)| *video) else {
            return false; // goto fail: no video encoder
        };
        let fi = self.find_enc(first_venc);
        // get_closest_v_ts anchors on the encoder's own pause.last_video_ts
        // (the C reads obs->video.video_frame_interval_ns + os_gettime_ns).
        let (interval, now) = (self.interval_ns, self.clock);
        let closest = self.encs[fi].pp.pause.get_closest_v_ts(now, interval);
        if pause {
            for (n, _, _) in &attached {
                let ei = self.find_enc(n);
                if !self.encs[ei].pp.pause.pause_can_start() {
                    return false;
                }
            }
            for (n, _, _) in &attached {
                let ei = self.find_enc(n);
                self.encs[ei].paused = true;
                self.encs[ei].pp.pause.ts_start = closest;
            }
        } else {
            for (n, _, _) in &attached {
                let ei = self.find_enc(n);
                if !self.encs[ei].pp.pause.pause_can_stop() {
                    return false;
                }
            }
            for (n, _, _) in &attached {
                let ei = self.find_enc(n);
                self.encs[ei].paused = false;
                self.encs[ei].pp.pause.end_pause(closest);
            }
        }
        true
    }

    /// `pausestate ENC`.
    pub fn cmd_pausestate(&mut self, a: &[String]) {
        let ei = self.find_enc(&a[1]);
        let e = &self.encs[ei];
        let p = &e.pp.pause;
        self.trace.borrow_mut().push(format!(
            "pausestate {} paused={} last_video_ts={} ts_start={} ts_end={} ts_offset={}",
            e.cfg.name,
            i64::from(e.paused),
            p.last_video_ts,
            p.ts_start,
            p.ts_end,
            p.ts_offset,
        ));
    }

    /// `pausecheck ENC TS` — the real `video_pause_check`.
    pub fn cmd_pausecheck(&mut self, a: &[String]) {
        let ei = self.find_enc(&a[1]);
        let ts: u64 = a[2].parse().expect("ts");
        let ignore = self.encs[ei].pp.pause.video_pause_check(ts);
        self.trace.borrow_mut().push(format!(
            "pausecheck {} ts={} -> {}",
            a[1],
            a[2],
            i64::from(ignore)
        ));
    }

    /// `pausereset ENC` — the real `pause_reset`.
    pub fn cmd_pausereset(&mut self, a: &[String]) {
        let ei = self.find_enc(&a[1]);
        self.encs[ei].pp.pause.reset();
        self.trace
            .borrow_mut()
            .push(format!("pausereset {} done", a[1]));
    }
}

impl Default for Harness {
    fn default() -> Self {
        Self::new()
    }
}
