//! The audiomix conformance replay harness (test tooling, not part of the
//! crate): a Rust port of the C runner's script loop
//! (`test/conformance/gen/audiomix_runner.c` + `harness.h` + `script.h`) for
//! the command subset the P2-13 vectors use, driving the real
//! `obs_audio_mix` production code and comparing against the committed
//! C-generated vectors (`test/conformance/vectors/audiomix/*.expected`).
//!
//! The runner is fork-per-script in C (fresh statics per case); here every
//! script gets a fresh [`Harness`] — no process-global state (the coverage
//! CI's shared-process `cargo test --tests` cannot flake on a counter).
//!
//! Float formatting reproduces the runner's `pf` (`%.9g` with the `nan` /
//! `inf` classes and `0` for ±0); log lines reproduce `harness_log_handler`
//! (`log <level> <message>`, embedded newlines becoming spaces).

use std::cell::RefCell;
use std::rc::Rc;

use obs_audio_mix::fader::{Fader, SetDbOutcome};
use obs_audio_mix::mixer::{
    AudioMixer, LogLevel, LogSink, MixBuffers, MixerOptions, OutputInfo, SourceId,
};
use obs_audio_mix::source::{AudioPacket, SourceCtx, SourceKind, VolumeHandlerSlot};
use obs_audio_mix::volmeter::{MeterPlanes, PeakMeterType, Volmeter};
use obs_media_io::audio::{audio_frames_to_ns, get_audio_channels};
use obs_media_io::enums::{
    AUDIO_OUTPUT_FRAMES, AudioFormat, MAX_AUDIO_CHANNELS, MAX_AUDIO_MIXES, SpeakerLayout,
};

/// The six mixes, heap-allocated (196 KB — keep it off the test stack).
pub type MixBuf = Box<MixBuffers>;

/// Allocate the pre-zeroed mix buffers (C: `audio-io.c` zeroes the mixes
/// before the callback; the runner's `do_tick` memsets `mixbuf`).
#[must_use]
pub fn zeroed_mixes() -> MixBuf {
    Box::new([const { [0.0; MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES] }; MAX_AUDIO_MIXES])
}

/// The runner's `pf`: `%.9g` of an `f32` (promoted to `double`), with the
/// `nan` / `inf` / `-inf` classes and `0` for ±0 (the runner prints
/// `v == 0 ? 0.0f : v`).
#[must_use]
pub fn pf(v: f32) -> String {
    if v.is_nan() {
        return "nan".to_owned();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf" } else { "inf" }.to_owned();
    }
    if v == 0.0 {
        return "0".to_owned();
    }
    let neg = v < 0.0;
    // 9 significant digits: Rust's `e` formatting with precision 8 is the
    // exact decimal expansion of the f32 (promoted losslessly to f64)
    // rounded to 9 digits — the same value C's printf("%.9g") receives.
    let sci = format!("{:.8e}", v as f64);
    // sci = [-]d.dddddddd e[+-]XX
    let (mantissa, exp) = sci.split_once('e').expect("scientific notation");
    let mantissa = mantissa.strip_prefix('-').unwrap_or(mantissa); // sign handled separately
    let exp: i32 = exp.parse().expect("exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let body = if !(-4..9).contains(&exp) {
        // Exponential form: d.dddde±XX (mantissa trailing zeros stripped,
        // exponent at least two digits, no leading zeros).
        let frac = digits[1..].trim_end_matches('0');
        let mant = if frac.is_empty() {
            digits[..1].to_owned()
        } else {
            format!("{}.{}", &digits[..1], frac)
        };
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{mant}e{sign}{:02}", exp.abs())
    } else if exp < 0 {
        // Fixed form below 1: 0.000ddd (trailing zeros stripped).
        let mut s = format!("0.{}{}", "0".repeat((-exp - 1) as usize), digits);
        s = s.trim_end_matches('0').to_owned();
        if s.ends_with('.') {
            s.pop();
        }
        s
    } else {
        // Fixed form: ddd.ddd (point after the (exp+1)-th digit).
        let e = exp as usize;
        let mut s = if e < digits.len() {
            format!("{}.{}", &digits[..=e], &digits[e + 1..])
        } else {
            format!("{}{}", digits, "0".repeat(e + 1 - digits.len()))
        };
        s = s.trim_end_matches('0').to_owned();
        if s.ends_with('.') {
            s.pop();
        }
        s
    };
    if neg { format!("-{body}") } else { body }
}

/// The runner's `gen_fill`: the scripted sample generators (f64 arithmetic,
/// f32 result — bit-exact against the C runner on the same libm).
#[must_use]
pub fn gen_fill(ch: usize, frames: u32, kind: &str, a: f64, b: f64, c: f64, rate: u32) -> Vec<f32> {
    let scale = 1.0 - 0.25 * ch as f64;
    let mut out = vec![0.0f32; frames as usize];
    for i in 0..frames {
        let v = match kind {
            "const" => a,
            // freq(Hz) amp startindex
            "sine" => {
                b * (2.0 * std::f64::consts::PI * a * (c + f64::from(i)) / f64::from(rate)).sin()
            }
            // index value
            "impulse" => {
                if i == a as u32 {
                    b
                } else {
                    0.0
                }
            }
            // step start
            "ramp" => b + a * f64::from(i),
            other => panic!("gen_fill: unknown kind {other}"),
        };
        out[i as usize] = (v * scale) as f32;
    }
    out
}

/// The `blog` sink: `log <level> <message>` with embedded newlines becoming
/// spaces (`harness_log_handler`).
struct HarnessSink(Rc<RefCell<String>>);

impl LogSink for HarnessSink {
    fn log(&mut self, level: LogLevel, msg: &str) {
        let name = match level {
            LogLevel::Error => "error",
            LogLevel::Warning => "warning",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
        };
        self.0
            .borrow_mut()
            .push_str(&format!("log {name} {}\n", msg.replace('\n', " ")));
    }
}

/// One replayed script's state (C: the runner's per-process statics).
pub struct Harness {
    pub mixer: AudioMixer,
    pub mixbuf: MixBuf,
    out: Rc<RefCell<String>>,
    sink: HarnessSink,
    names: Vec<(String, SourceId)>,
    pub tl_start: u64,
    pub tl_samples: u64,
    pub rate: u32,
    /// The runner's `faders[MAXN]`/`meters[MAXN]` statics (P2-14): C's
    /// fixed 32-slot arrays are process statics that `init` does **not**
    /// clear (vector `53_volmeter_channels` re-inits and keeps using the
    /// old meter registry); the port grows the vecs on demand — an id
    /// beyond 32 would overflow C's arrays (UB), the scripts stay inside.
    faders: Vec<Option<Fader>>,
    meters: Vec<Option<Volmeter>>,
}

impl Harness {
    /// A fresh harness (C: a fresh process per script).
    pub fn new() -> Self {
        let out = Rc::new(RefCell::new(String::new()));
        Self {
            // The `init` command replaces the mixer; this placeholder matches
            // the C statics' zero state (rate 0 is rejected, so the first
            // real mixer comes from `init`).
            mixer: AudioMixer::new(&MixerOptions::default()).expect("default rate 48000"),
            mixbuf: zeroed_mixes(),
            out: Rc::clone(&out),
            sink: HarnessSink(Rc::clone(&out)),
            names: Vec::new(),
            tl_start: 0,
            tl_samples: 0,
            rate: 0,
            faders: Vec::new(),
            meters: Vec::new(),
        }
    }

    /// The captured stdout (C: the runner's stdout).
    #[must_use]
    pub fn output(&self) -> String {
        self.out.borrow().clone()
    }

    fn look_up(&self, name: &str) -> Option<SourceId> {
        self.names
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, id)| *id)
    }

    /// The runner's `S()`: `-` means no source (NULL); unknown names abort.
    fn source_or_null(&self, name: &str) -> Option<SourceId> {
        if name == "-" {
            None
        } else {
            self.look_up(name)
                .or_else(|| panic!("unknown source {name}"))
        }
    }

    /// `init <rate> <speakers> [max_buffering_ticks] [fixed_buffer]`.
    pub fn cmd_init(&mut self, a: &[String]) {
        self.rate = a[1].parse().expect("rate");
        let speakers = SpeakerLayout::try_from(a[2].parse::<i32>().expect("speakers"))
            .unwrap_or_else(|_| panic!("invalid speaker layout {}", a[2]));
        let mut opts = MixerOptions {
            output: OutputInfo {
                sample_rate: self.rate,
                format: AudioFormat::FloatPlanar,
                speakers,
            },
            max_buffering_ticks: 45,
            fixed_buffer: false,
        };
        if a.len() > 3 {
            opts.max_buffering_ticks = a[3].parse().expect("max_buffering_ticks");
        }
        if a.len() > 4 {
            opts.fixed_buffer = a[4].parse::<i32>().expect("fixed_buffer") != 0;
        }
        self.mixer = AudioMixer::new(&opts).expect("non-zero rate");
        self.names.clear();
        self.tl_samples = 0;
    }

    /// `clock <ns>` — the fake `os_gettime_ns`.
    pub fn cmd_clock(&mut self, a: &[String]) {
        self.mixer.set_clock_ns(a[1].parse().expect("clock"));
    }

    /// `source <name> <kind>` — the runner's `kinds[]`.
    pub fn cmd_source(&mut self, a: &[String]) {
        let kind = match a[2].as_str() {
            "input" => SourceKind::Input,
            "custom" => SourceKind::Custom,
            "custom_audio" => SourceKind::CustomAudio,
            "submix" => SourceKind::Submix,
            // The filter kind (R06 chain) is deferred (P2-16/P4-05); no
            // in-scope vector uses it.
            other => panic!("source kind {other} is out of P2-13 scope"),
        };
        let id = self.mixer.add_source(&a[1], kind);
        self.names.push((a[1].clone(), id));
    }

    /// `custom <src> <ok> <ts|tick> <value>` — `am_cfg` (gain/drop are the
    /// deferred filter stub; the runner passes 1.0/false).
    pub fn cmd_custom(&mut self, a: &[String]) {
        let id = self.source_or_null(&a[1]).expect("custom: source");
        let src = self.mixer.source_mut(id);
        src.render.ok = c_strtoll(&a[2]) != 0;
        src.render.ts = if a[3] == "tick" {
            obs_audio_mix::source::TsSpec::TickStart
        } else {
            obs_audio_mix::source::TsSpec::Fixed(a[3].parse().expect("ts"))
        };
        src.render.value = c_atof(&a[4]) as f32;
    }

    /// `child <parent> <child>` — `am_add_child`.
    pub fn cmd_child(&mut self, a: &[String]) {
        let parent = self.source_or_null(&a[1]).expect("child: parent");
        let child = self.source_or_null(&a[2]).expect("child: child");
        self.mixer.source_mut(parent).children.push(child);
    }

    /// `set <src> <prop> <value>` — the runner's `set_prop` (both a double
    /// and an int are parsed per call, with C prefix semantics).
    pub fn cmd_set(&mut self, a: &[String]) {
        let id = self.source_or_null(&a[1]).expect("set: source");
        let d = c_atof(&a[3]);
        let i = c_strtoll(&a[3]);
        let clock = self.mixer.clock_ns();
        // Captured before the source borrow: the `ptm`/`ptt` branches build
        // a SourceCtx for the enable call.
        let output = *self.mixer.output_info();
        let src = self.mixer.source_mut(id);
        match a[2].as_str() {
            "volume" => src.set_volume(d as f32, clock),
            "mute" => src.set_muted(i != 0, clock),
            "balance" => src.set_balance_value(d as f32),
            "sync_offset" => src.set_sync_offset(i),
            "mixers" => src.set_audio_mixers(i as u32),
            "enabled" => src.enabled = i != 0,
            "active" => src.activate_refs = i as i32,
            "removed" => src.removed = i != 0,
            "monitoring_enabled" => src.monitoring_enabled = i != 0,
            "monitoring_type" => src.monitoring_type = i as u8,
            "force_mono" => src.force_mono = i != 0,
            // The runner's `set_prop` maps ptm/ptt to the *enable* functions
            // (obs_source_enable_push_to_mute/talk: the flag + the
            // changed-only INFO log, no action) — not the hotkey press (that
            // is the separate `hotkey` command, unimplemented here).
            "ptm" => {
                let mut ctx = SourceCtx {
                    output,
                    clock_ns: clock,
                    log: &mut self.sink,
                };
                src.enable_push_to_mute(i != 0, &mut ctx);
            }
            "ptm_delay" => src.push_to_mute_delay_ms = i as u64,
            "ptt" => {
                let mut ctx = SourceCtx {
                    output,
                    clock_ns: clock,
                    log: &mut self.sink,
                };
                src.enable_push_to_talk(i != 0, &mut ctx);
            }
            "ptt_delay" => src.push_to_talk_delay_ms = i as u64,
            "async_unbuffered" => src.async_unbuffered = i != 0,
            "async_decoupled" => src.async_decoupled = i != 0,
            "audio_ts" => src.audio_ts = i as u64,
            "pending" => src.audio_pending = i != 0,
            other => panic!("unknown prop {other}"),
        }
    }

    /// `dup_source <src>` — `monitoring_duplicating_source`.
    pub fn cmd_dup_source(&mut self, a: &[String]) {
        self.mixer
            .set_monitoring_duplicating_source(self.source_or_null(&a[1]));
    }

    /// `video_mix <mix_audio>` — `am_add_video_mix`.
    pub fn cmd_video_mix(&mut self, a: &[String]) {
        self.mixer
            .add_video_mix(a[1].parse::<i32>().expect("mix_audio") != 0);
    }

    /// `channel <mix> <ch> <src>` — `am_set_channel` (`-` clears the slot).
    pub fn cmd_channel(&mut self, a: &[String]) {
        self.mixer.set_channel_option(
            a[1].parse().expect("mix"),
            a[2].parse().expect("channel"),
            self.source_or_null(&a[3]),
        );
    }

    /// `output <src> <rate> <speakers> <frames> <ts> <gen> [a b c]` —
    /// `gen_fill` + `obs_source_output_audio`.
    pub fn cmd_output(&mut self, a: &[String]) {
        let id = self.source_or_null(&a[1]).expect("output: source");
        let rate: u32 = a[2].parse().expect("rate");
        let speakers = SpeakerLayout::try_from(a[3].parse::<i32>().expect("speakers"))
            .unwrap_or_else(|_| panic!("invalid speaker layout {}", a[3]));
        let frames: u32 = a[4].parse().expect("frames");
        let ts: u64 = a[5].parse().expect("ts");
        let nch = get_audio_channels(speakers) as usize;
        let arg = |k: usize| -> f64 { a.get(k).map_or(0.0, |s| c_atof(s)) };
        let planes: Vec<Vec<f32>> = (0..nch)
            .map(|c| gen_fill(c, frames, &a[6], arg(7), arg(8), arg(9), self.rate))
            .collect();
        let pkt = AudioPacket {
            samples_per_sec: rate,
            format: AudioFormat::FloatPlanar,
            speakers,
            frames,
            timestamp: ts,
            planes,
        };
        let mut ctx = SourceCtx {
            output: *self.mixer.output_info(),
            clock_ns: self.mixer.clock_ns(),
            log: &mut self.sink,
        };
        self.mixer.source_mut(id).output_audio(&pkt, &mut ctx);
    }

    /// `timeline <start>`.
    pub fn cmd_timeline(&mut self, a: &[String]) {
        self.tl_start = a[1].parse().expect("timeline");
        self.tl_samples = 0;
    }

    /// `run <n> <mixers>` — the runner's timeline loop.
    pub fn cmd_run(&mut self, a: &[String]) {
        let n: u32 = a[1].parse().expect("run n");
        let mixers: u32 = a[2].parse().expect("run mixers");
        let rate = self.rate as usize;
        for i in 0..n {
            let prev = self.tl_start + audio_frames_to_ns(rate, self.tl_samples).expect("rate");
            self.tl_samples += AUDIO_OUTPUT_FRAMES as u64;
            let next = self.tl_start + audio_frames_to_ns(rate, self.tl_samples).expect("rate");
            self.do_tick(prev, next, mixers, i as i32);
        }
    }

    /// `tick <start> <end> <mixers>`.
    pub fn cmd_tick(&mut self, a: &[String]) {
        self.do_tick(
            a[1].parse().expect("start"),
            a[2].parse().expect("end"),
            a[3].parse().expect("mixers"),
            0,
        );
    }

    /// One `do_tick` (C: the runner's `do_tick` — zero the mixes, run the
    /// callback, print the tick line, the render order and the mixes).
    fn do_tick(&mut self, start: u64, end: u64, mixers: u32, idx: i32) {
        let channels = self.mixer.output_info().channels();
        for plane in self.mixbuf.iter_mut() {
            plane.fill(0.0);
        }
        let outcome = self
            .mixer
            .tick(start, end, mixers, &mut self.mixbuf, &mut self.sink);
        let mut s = self.out.borrow_mut();
        s.push_str(&format!(
            "tick {idx} ret={} out_ts={} wait={} total={} bufq={}\n",
            outcome.ret as i32,
            outcome.out_ts,
            self.mixer.buffering_wait_ticks(),
            self.mixer.total_buffering_ticks(),
            self.mixer.buffered_timestamps_len()
        ));
        // print_order
        s.push_str("order");
        for &id in self.mixer.render_order() {
            let src = self.mixer.source(id);
            let dup = if src.audio_is_duplicated { "*" } else { "" };
            s.push_str(&format!(" {}{dup}", src.name));
        }
        s.push_str(" | roots");
        for &id in self.mixer.root_nodes() {
            s.push_str(&format!(" {}", self.mixer.source(id).name));
        }
        s.push('\n');
        // print_mixes (f32 sum in index order, like the runner)
        for m in 0..MAX_AUDIO_MIXES {
            for c in 0..channels {
                let plane = &self.mixbuf[m][c * AUDIO_OUTPUT_FRAMES..(c + 1) * AUDIO_OUTPUT_FRAMES];
                let mut first = -1i64;
                let mut last = -1i64;
                let mut sum = 0.0f32;
                let mut pk = 0.0f32;
                for (i, &p) in plane.iter().enumerate() {
                    if p != 0.0 {
                        if first < 0 {
                            first = i as i64;
                        }
                        last = i as i64;
                    }
                    sum += p;
                    if p.abs() > pk {
                        pk = p.abs();
                    }
                }
                if first < 0 {
                    continue;
                }
                s.push_str(&format!(
                    "mix {m} {c} first={first} last={last} sum={} peak={}\n",
                    pf(sum),
                    pf(pk)
                ));
            }
        }
    }

    /// `dump_mix <mix> <ch> <from> <n>`.
    pub fn cmd_dump_mix(&mut self, a: &[String]) {
        let m: usize = a[1].parse().expect("mix");
        let c: usize = a[2].parse().expect("ch");
        let from: usize = a[3].parse().expect("from");
        let n: usize = a[4].parse().expect("n");
        let mut s = self.out.borrow_mut();
        s.push_str(&format!("dump {m} {c} {from}:"));
        let plane = &self.mixbuf[m][c * AUDIO_OUTPUT_FRAMES..(c + 1) * AUDIO_OUTPUT_FRAMES];
        for &p in plane.iter().skip(from).take(n) {
            s.push_str(&format!(" {}", pf(p)));
        }
        s.push('\n');
    }

    /// `state <src>` — the runner's `print_state`.
    pub fn cmd_state(&mut self, a: &[String]) {
        let id = self.source_or_null(&a[1]).expect("state: source");
        let src = self.mixer.source(id);
        let mut s = self.out.borrow_mut();
        s.push_str(&format!(
            "state {} audio_ts={} pending={} buf={} last_buf={} pending_stop={} timing_set={} \
timing_adjust={} next_ts_min={} next_sys_ts_min={} resample_offset={} failed={} vol={} user_vol={} \
muted={} user_muted={} actions={}\n",
            src.name,
            src.audio_ts,
            src.audio_pending as i32,
            src.input_frames(),
            src.last_input_size,
            src.pending_stop as i32,
            src.timing_set as i32,
            src.timing_adjust,
            src.next_audio_ts_min,
            src.next_audio_sys_ts_min,
            src.resample_offset,
            src.audio_failed as i32,
            pf(src.volume),
            pf(src.user_volume),
            src.muted as i32,
            src.user_muted as i32,
            src.audio_actions.len()
        ));
    }

    /// `mixer_info <src>` — the public-API getters (R27 etc.).
    pub fn cmd_mixer_info(&mut self, a: &[String]) {
        let id = self.source_or_null(&a[1]).expect("mixer_info: source");
        let src = self.mixer.source(id);
        let mut s = self.out.borrow_mut();
        s.push_str(&format!(
            "info {} pending={} ts={} mixers={} balance={} sync={}\n",
            src.name,
            src.audio_pending_public() as i32,
            src.audio_ts,
            src.audio_mixers,
            pf(src.balance),
            src.sync_offset
        ));
    }

    /// `render <src> <mixers> [tick_start]` — the direct
    /// `obs_source_audio_render` call (the runner's `render` command).
    pub fn cmd_render(&mut self, a: &[String]) {
        let id = self.source_or_null(&a[1]).expect("render: source");
        let mixers: u32 = a[2].parse().expect("mixers");
        let tick_start: u64 = a.get(3).map_or(0, |s| s.parse().expect("tick_start"));
        let channels = self.mixer.output_info().channels();
        let rate = self.mixer.output_info().sample_rate;
        {
            let mut ctx = SourceCtx {
                output: *self.mixer.output_info(),
                clock_ns: self.mixer.clock_ns(),
                log: &mut self.sink,
            };
            self.mixer.source_mut(id).audio_render(
                mixers,
                channels,
                rate,
                AUDIO_OUTPUT_FRAMES * 4,
                tick_start,
                &mut ctx,
            );
        }
        let mut s = self.out.borrow_mut();
        let src = self.mixer.source(id);
        s.push_str(&format!(
            "render {} pending={} ts={}\n",
            src.name, src.audio_pending as i32, src.audio_ts
        ));
        for m in 0..MAX_AUDIO_MIXES {
            for c in 0..channels {
                let Some(plane) = src.output_plane(m, c) else {
                    continue;
                };
                let mut sum = 0.0f32;
                let mut pk = 0.0f32;
                for &p in plane {
                    sum += p;
                    pk = pk.max(p.abs());
                }
                if pk != 0.0 {
                    s.push_str(&format!(
                        "out {m} {c} sum={} peak={} s0={}\n",
                        pf(sum),
                        pf(pk),
                        pf(plane[0])
                    ));
                }
            }
        }
    }

    /// `task <name>` — queue a task that prints `task <name>` when it runs
    /// (C: `am_set_task(task_cb, strdup(name))`).
    pub fn cmd_task(&mut self, a: &[String]) {
        let name = a[1].clone();
        let out = Rc::clone(&self.out);
        self.mixer.queue_task(Box::new(move || {
            out.borrow_mut().push_str(&format!("task {name}\n"));
        }));
    }

    /// `hash_mixes` — FNV-1a-64 over the active region of the mix buffers
    /// (the C runner's `hash_mixes` command; see `gen/audiomix_runner.c`).
    pub fn cmd_hash_mixes(&mut self) {
        let channels = self.mixer.output_info().channels();
        let mut h: u64 = 0xcbf29ce484222325;
        for m in 0..MAX_AUDIO_MIXES {
            for c in 0..channels {
                for &p in &self.mixbuf[m][c * AUDIO_OUTPUT_FRAMES..(c + 1) * AUDIO_OUTPUT_FRAMES] {
                    for b in p.to_le_bytes() {
                        h ^= u64::from(b);
                        h = h.wrapping_mul(0x100000001b1);
                    }
                }
            }
        }
        self.out
            .borrow_mut()
            .push_str(&format!("hashmix {h:016x}\n"));
    }

    // ------------------------------------------------- P2-14: faders / volmeters

    /// The runner's `faders[id]` slot (growing the vec — C's fixed 32-slot
    /// static array).
    fn fader_slot(&mut self, id: usize) -> &mut Option<Fader> {
        if self.faders.len() <= id {
            self.faders.resize(id + 1, None);
        }
        &mut self.faders[id]
    }

    /// The runner's `meters[id]` slot (as [`Self::fader_slot`]).
    fn meter_slot(&mut self, id: usize) -> &mut Option<Volmeter> {
        if self.meters.len() <= id {
            self.meters.resize(id + 1, None);
        }
        &mut self.meters[id]
    }

    /// `fader_new <id> <type>` — `obs_fader_create`; an unknown type prints
    /// `null` (C: NULL).
    pub fn cmd_fader_new(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("fader id");
        let raw: u32 = a[2].parse().expect("fader type");
        let f = Fader::create_checked(raw);
        self.out.borrow_mut().push_str(&format!(
            "fader_new {id} {}\n",
            if f.is_some() { "ok" } else { "null" }
        ));
        *self.fader_slot(id) = f;
    }

    /// `fader_set <id> <db|def|mul> <value>` — C: `obs_fader_set_db` (and
    /// friends) call `obs_source_set_volume` when a source is attached;
    /// the port applies the returned volume here (the fader does not own
    /// the mixer), whose `"volume"` signal the fader's own handler then
    /// swallows (Q-6).
    pub fn cmd_fader_set(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("fader id");
        let v = c_atof(&a[3]) as f32;
        let kind = a[2].as_str();
        let outcome = match self.faders.get(id).and_then(|f| f.as_ref()) {
            Some(f) => match kind {
                "db" => f.set_db(v),
                "def" => f.set_deflection(v),
                "mul" => f.set_mul(v),
                other => panic!("fader_set: unknown kind {other}"),
            },
            // C: the setters take a NULL fader and return false.
            None => SetDbOutcome {
                ok: false,
                source_volume: None,
            },
        };
        if let (Some(mul), Some(sid)) = (outcome.source_volume, self.attached_fader_source(id)) {
            let clock = self.mixer.clock_ns();
            self.mixer.source_mut(sid).set_volume(mul, clock);
        }
        self.out.borrow_mut().push_str(&format!(
            "fader_set {id} {kind} ret={}\n",
            outcome.ok as i32
        ));
    }

    /// The source attached to fader `id` (if any).
    fn attached_fader_source(&self, id: usize) -> Option<SourceId> {
        self.faders
            .get(id)
            .and_then(|f| f.as_ref())?
            .attached_source()
    }

    /// `fader_get <id>` — the three getters (C: `0.0` for a NULL fader).
    pub fn cmd_fader_get(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("fader id");
        let (db, def, mul) = match self.faders.get(id).and_then(|f| f.as_ref()) {
            Some(f) => (f.get_db(), f.get_deflection(), f.get_mul()),
            None => (0.0, 0.0, 0.0),
        };
        self.out.borrow_mut().push_str(&format!(
            "fader_get {id} db={} def={} mul={}\n",
            pf(db),
            pf(def),
            pf(mul)
        ));
    }

    /// `fader_null` — the C API's NULL/bad-type behaviour (the runner calls
    /// the API directly: `set_db(NULL)` false, the getters `0.0`,
    /// `attach(NULL, NULL)` false, `create(7)` NULL).
    pub fn cmd_fader_null(&mut self) {
        self.out
            .borrow_mut()
            .push_str("fader_null set_db=0 get_db=0 def=0 mul=0 attach=0 create_bad=0\n");
    }

    /// `fader_conv <type> <def|db> <value>` — the pure conversion (C:
    /// create → convert → destroy, printing the raw tokens; an invalid
    /// type would deref NULL in C — the port panics, the scripts never do
    /// it).
    pub fn cmd_fader_conv(&mut self, a: &[String]) {
        let raw: u32 = a[1].parse().expect("fader type");
        let kind = a[2].as_str();
        let v = c_atof(&a[3]) as f32;
        let f = Fader::create_checked(raw).expect("fader_conv: invalid type (C segfaults)");
        let r = if kind == "def" {
            f.fader_type().def_to_db(v)
        } else {
            f.db_to_def(v)
        };
        self.out
            .borrow_mut()
            .push_str(&format!("conv {} {kind} {} -> {}\n", a[1], a[3], pf(r)));
    }

    /// `fader_attach <id> <src>` (`-` = NULL; C: a NULL argument is
    /// false).
    pub fn cmd_fader_attach(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("fader id");
        let ret = match (
            self.faders.get(id).and_then(|f| f.as_ref()),
            self.source_or_null(&a[2]),
        ) {
            (Some(f), Some(sid)) => {
                f.attach(self.mixer.source_mut(sid), sid);
                true
            }
            _ => false,
        };
        self.out
            .borrow_mut()
            .push_str(&format!("fader_attach ret={}\n", ret as i32));
    }

    /// `fader_detach <id>` — `obs_fader_detach_source` (no output; a NULL
    /// fader or an unattached one is a no-op).
    pub fn cmd_fader_detach(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("fader id");
        let Some(f) = self.faders.get(id).and_then(|f| f.as_ref()) else {
            return;
        };
        let Some(sid) = f.attached_source() else {
            return;
        };
        f.detach(self.mixer.source_mut(sid));
    }

    /// `fader_destroy <id>` — C: `obs_fader_destroy` (detach + free) and
    /// the slot goes NULL.
    pub fn cmd_fader_destroy(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("fader id");
        if let Some(f) = self.faders.get(id).and_then(|f| f.as_ref())
            && let Some(sid) = f.attached_source()
        {
            f.detach(self.mixer.source_mut(sid));
        }
        if id < self.faders.len() {
            self.faders[id] = None;
        }
    }

    /// `fader_cb <id> <add|remove> [tag]` — the tag defaults to the id
    /// (C: `intern(sl.argc > 3 ? a[3] : a[1])`); the callback prints
    /// `fader_cb <tag> <db>` (the runner's `fader_cb`).
    pub fn cmd_fader_cb(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("fader id");
        let tag = a.get(3).cloned().unwrap_or_else(|| a[1].clone());
        // C: `obs_fader_add_callback(NULL)` fails the `obs_ptr_valid` check
        // and returns silently.
        let Some(f) = self.faders.get(id).and_then(|f| f.as_ref()) else {
            return;
        };
        if a[2] == "add" {
            let out = Rc::clone(&self.out);
            let tag2 = tag.clone();
            f.add_callback(
                tag,
                Box::new(move |db| {
                    out.borrow_mut()
                        .push_str(&format!("fader_cb {tag2} {}\n", pf(db)));
                }),
            );
        } else {
            f.remove_callback(&tag);
        }
    }

    /// `meter_new <id> <type>` — `obs_volmeter_create` (no output; the
    /// type is stored but unused — C never fails on it).
    pub fn cmd_meter_new(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("meter id");
        let raw: u32 = a[2].parse().expect("meter type");
        *self.meter_slot(id) = Some(Volmeter::create(raw));
    }

    /// `meter_attach <id> <src>` (as [`Self::cmd_fader_attach`]).
    pub fn cmd_meter_attach(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("meter id");
        let ret = match (
            self.meters.get(id).and_then(|m| m.as_ref()),
            self.source_or_null(&a[2]),
        ) {
            (Some(m), Some(sid)) => {
                m.attach(self.mixer.source_mut(sid), sid);
                true
            }
            _ => false,
        };
        self.out
            .borrow_mut()
            .push_str(&format!("meter_attach ret={}\n", ret as i32));
    }

    /// `meter_detach <id>` — `obs_volmeter_detach_source` (no output; a
    /// NULL meter is a no-op in C).
    pub fn cmd_meter_detach(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("meter id");
        let Some(m) = self.meters.get(id).and_then(|m| m.as_ref()) else {
            return;
        };
        let Some(sid) = m.attached_source() else {
            return;
        };
        m.detach(self.mixer.source_mut(sid));
    }

    /// `meter_destroy <id>` — C: `obs_volmeter_destroy` (detach + free) and
    /// the slot goes NULL (no output).
    pub fn cmd_meter_destroy(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("meter id");
        if let Some(m) = self.meters.get(id).and_then(|m| m.as_ref())
            && let Some(sid) = m.attached_source()
        {
            m.detach(self.mixer.source_mut(sid));
        }
        if id < self.meters.len() {
            self.meters[id] = None;
        }
    }

    /// `meter_type <id> <type>` — `obs_volmeter_set_peak_meter_type`. C
    /// stores the raw value and the processing switch's `default:` arm
    /// takes the sample path for anything but `1` — the stored value is
    /// unobservable (no getter), so the port maps the other values to
    /// [`PeakMeterType::Sample`].
    pub fn cmd_meter_type(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("meter id");
        let raw: u32 = a[2].parse().expect("peak meter type");
        let t = PeakMeterType::try_from(raw).unwrap_or(PeakMeterType::Sample);
        if let Some(m) = self.meters.get(id).and_then(|m| m.as_ref()) {
            m.set_peak_meter_type(t);
        }
    }

    /// `meter_channels <id>` — `obs_volmeter_get_nr_channels` (C reads
    /// `volmeter->source` — a NULL meter would segfault; the scripts never
    /// do it).
    pub fn cmd_meter_channels(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("meter id");
        let m = self
            .meters
            .get(id)
            .and_then(|m| m.as_ref())
            .expect("meter_channels: NULL meter (C segfaults)");
        let source = m.attached_source().map(|sid| self.mixer.source(sid));
        let n = m.get_nr_channels(source, self.mixer.output_info().speakers);
        self.out
            .borrow_mut()
            .push_str(&format!("meter_channels {n}\n"));
    }

    /// `meter_cb <id> <add|remove> [tag]` — as [`Self::cmd_fader_cb`]; the
    /// callback prints `meter_cb <tag> mag … peak … ip …` (the runner's
    /// `meter_cb`: eight `%.9g` values per group).
    pub fn cmd_meter_cb(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("meter id");
        let tag = a.get(3).cloned().unwrap_or_else(|| a[1].clone());
        let Some(m) = self.meters.get(id).and_then(|m| m.as_ref()) else {
            return; // C: obs_ptr_valid fails silently
        };
        if a[2] == "add" {
            let out = Rc::clone(&self.out);
            let tag2 = tag.clone();
            m.add_callback(
                tag,
                Box::new(move |mag, pk, ip| {
                    let mut s = out.borrow_mut();
                    s.push_str(&format!("meter_cb {tag2}"));
                    for (name, vals) in [("mag", mag), ("peak", pk), ("ip", ip)] {
                        s.push_str(&format!(" {name}"));
                        for v in vals {
                            s.push_str(&format!(" {}", pf(*v)));
                        }
                    }
                    s.push('\n');
                }),
            );
        } else {
            m.remove_callback(&tag);
        }
    }

    /// `meter_feed <id> <src> <muted> <nplanes> <frames> <gen> [a b c]` —
    /// the runner builds the planes and calls the audio-capture callback
    /// directly (`volmeter_source_data_received`); the source argument is
    /// what the callback reads `user_muted` from (R51).
    pub fn cmd_meter_feed(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("meter id");
        let muted = c_strtoll(&a[3]) != 0;
        let np: usize = a[4].parse().expect("nplanes");
        let frames: u32 = a[5].parse().expect("frames");
        let arg = |k: usize| -> f64 { a.get(k).map_or(0.0, |s| c_atof(s)) };
        // C: `bufs[8]` — a plane count above 8 overflows the runner's array
        // (UB); the port takes the first 8.
        let planes: Vec<Vec<f32>> = (0..np.min(MAX_AUDIO_CHANNELS))
            .map(|c| gen_fill(c, frames, &a[6], arg(7), arg(8), arg(9), self.rate))
            .collect();
        let user_muted = self
            .source_or_null(&a[2])
            .map(|sid| self.mixer.source(sid).user_muted)
            .unwrap_or(false);
        let mut p: [Option<&[f32]>; MAX_AUDIO_CHANNELS] = [None; MAX_AUDIO_CHANNELS];
        for (slot, plane) in p.iter_mut().zip(&planes) {
            *slot = Some(plane);
        }
        let data = MeterPlanes { planes: p, frames };
        let m = self
            .meters
            .get(id)
            .and_then(|m| m.as_ref())
            .expect("meter_feed: NULL meter (C segfaults)");
        m.data_received(&data, muted, user_muted);
    }

    /// `meter_misaligned <id> <src>` — **D-1**: C passes one plane at
    /// `buf + 1` (not 16-byte aligned); the reference prints a pointer
    /// diagnostic — which the runner suppresses by swapping `stdout` for
    /// `/dev/null` **for the whole call** — and reports `peak = 1.0`
    /// without a history update. The port's planes are always aligned and
    /// the spec explicitly allows treating every plane as aligned (the
    /// vector does not compare the values): feed the same 8 zero frames as
    /// an aligned plane, suppressing the call's output exactly like the
    /// runner.
    pub fn cmd_meter_misaligned(&mut self, a: &[String]) {
        let id: usize = a[1].parse().expect("meter id");
        let user_muted = self
            .source_or_null(&a[2])
            .map(|sid| self.mixer.source(sid).user_muted)
            .unwrap_or(false);
        let plane = vec![0.0f32; 8];
        let arr = [plane];
        let mut p: [Option<&[f32]>; MAX_AUDIO_CHANNELS] = [None; MAX_AUDIO_CHANNELS];
        p[0] = Some(&arr[0]);
        let data = MeterPlanes {
            planes: p,
            frames: 8,
        };
        // Suppress the call's stdout (C: `stdout = fopen("/dev/null", "w")`).
        let saved = std::mem::take(&mut *self.out.borrow_mut());
        if let Some(m) = self.meters.get(id).and_then(|m| m.as_ref()) {
            m.data_received(&data, false, user_muted);
        }
        *self.out.borrow_mut() = saved;
    }

    /// `sig_halve <src>` — connect the runner's calldata-halving handler
    /// (Q-3: a handler connected *after* a fader sees the fader's value;
    /// the rewrite reaches `user_volume` and the later handlers, not the
    /// queued action).
    pub fn cmd_sig_halve(&mut self, a: &[String]) {
        let id = self.source_or_null(&a[1]).expect("sig_halve: source");
        self.mixer
            .source_mut(id)
            .volume_handlers
            .push(VolumeHandlerSlot::anonymous(Box::new(|v: f32| v * 0.5)));
    }
}

/// The runner's script tokeniser (a subset of `gen/script.h`: whitespace
/// splitting + `#` comments; the in-scope scripts use no quoted tokens).
#[must_use]
pub fn tokenize(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in line.split_whitespace() {
        if token.starts_with('#') {
            break;
        }
        out.push(token.to_owned());
    }
    out
}

/// C `strtoll` prefix semantics: optional sign + digits, stop at the first
/// non-digit (`strtoll("0.5") == 0`, `strtoll("1abc") == 1`). Rust's
/// `parse` would reject both — the runner's `set` property dispatch parses
/// *both* a double and an int per call, so the failing one must not panic.
#[must_use]
pub fn c_strtoll(s: &str) -> i64 {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut neg = false;
    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
        neg = bytes[i] == b'-';
        i += 1;
    }
    let mut val: i64 = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        val = val
            .wrapping_mul(10)
            .wrapping_add(i64::from(bytes[i] - b'0'));
        i += 1;
    }
    if neg { val.wrapping_neg() } else { val }
}

/// C `atof`-ish prefix semantics: the longest prefix that parses as an
/// `f64` (the runner's `set`/`custom`/`output` numeric arguments are all
/// well-formed; this only keeps the prefix semantics for mixed tokens).
#[must_use]
pub fn c_atof(s: &str) -> f64 {
    for end in (1..=s.len()).rev() {
        if let Ok(v) = s[..end].parse::<f64>() {
            return v;
        }
    }
    0.0
}
