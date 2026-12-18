//! Volmeters (P2-14.2/.3): the sample-peak / true-peak + magnitude meter —
//! spec S-032 §5.8 R50–R55 + §6.2, ported from
//! `libobs/obs-audio-controls.c`.
//!
//! # What this module is (and is not)
//!
//! As with the [`Fader`](crate::fader::Fader), the C [`Volmeter`] is a
//! standalone object that connects to a source's `"volume"` / `"destroy"`
//! signal handlers **and** registers an audio-capture callback
//! (R14/R22 — [`Source::output_audio`] fires the registered callbacks
//! newest registration first). The port keeps the shape with the crate's
//! single-threaded conventions (spec §7): the state behind an
//! [`Rc<RefCell<..>>`] ([`VolmeterCore`]; C: the `mutex`), the callback
//! list in a second [`RefCell`] (C: the `callback_mutex`, held while the
//! callbacks run — a callback that re-enters the list panics here where C
//! would deadlock; the vectors never re-enter).
//!
//! The peak arithmetic is the faithful port of R52/R53/R54 — including the
//! **Q-4** quirks: the 4-sample history is included in every peak (a
//! silent block after a loud one still reports the old peak), only
//! `floor(n/4)*4` samples of a block are part of the block's own peak (the
//! trailing `n % 4` samples go to the history), and the channel magnitudes
//! beyond the current plane count are **never** cleared (only the peaks
//! are).
//!
//! **True peak** (§6.2): the Whittaker–Shannon 4-point interpolation over
//! the groups of four samples — the coefficient vectors are reproduced
//! exactly as the C has them (`get_true_peak`; the C comment claims "5x
//! oversampling" while the table interpolates at four points — the
//! coefficients, not the comment, decide; `51_volmeter_peak_types` pins
//! the reading).
//!
//! **D-1** (misaligned planes): the C prints a diagnostic and reports
//! `peak = 1.0` for a plane whose address is not 16-byte aligned. The
//! port's planes are [`Vec<f32>`]s — always aligned — and the spec
//! explicitly allows treating every plane as aligned ("the vector does not
//! compare the values"): the misaligned path is **not** reproduced.
//!
//! Matrix: `docs/tests/obs-audio-mix-volmeter.md`.

use std::cell::RefCell;
use std::rc::Rc;

use obs_media_io::audio::get_audio_channels;
use obs_media_io::audio_math::{db_to_mul, mul_to_db};
use obs_media_io::enums::{MAX_AUDIO_CHANNELS, SpeakerLayout};

use crate::mixer::SourceId;
use crate::source::{
    AudioCaptureCallback, AudioDataStore, CaptureCallbackSlot, DestroyHandlerSlot, HandlerToken,
    Source, VolumeHandler, VolumeHandlerSlot,
};

/// C `enum obs_peak_meter_type`: the two peak modes (R55). Any value other
/// than `1` behaves as [`PeakMeterType::Sample`] (C's switch `default:`
/// arm); the stored value is unobservable (no getter), so the port stores
/// the enum and the runner-side cast maps the other values to `Sample`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeakMeterType {
    /// C `SAMPLE_PEAK_METER` (0) — the default (C: `bzalloc`).
    #[default]
    Sample,
    /// C `TRUE_PEAK_METER` (1) — the §6.2 interpolation.
    TruePeak,
}

impl TryFrom<u32> for PeakMeterType {
    type Error = InvalidPeakMeterType;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Sample),
            1 => Ok(Self::TruePeak),
            other => Err(InvalidPeakMeterType(other)),
        }
    }
}

/// The runner-side cast failure for [`PeakMeterType`] (C stores the value
/// and the switch's `default:` arm takes the sample path — unobservable;
/// the harness maps these to [`PeakMeterType::Sample`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidPeakMeterType(pub u32);

/// The §6.2 coefficient vectors (the C's `m3`/`m1`/`p1`/`p3`, lane order
/// preserved — `_mm_set_ps` is big-endian-argument, the arrays below are
/// the little-endian lane order the normative form of §6.2 lists):
///
/// ```text
/// out = (w · m3, w · m1, w · p1, w · p3)
/// ```
///
/// each dot product accumulated `w0*c0 + w1*c1 + w2*c2 + w3*c3` (the C's
/// SIMD reference sums the element-wise products in a different
/// association order; §6.2's tolerance covers it — the scalar order below
/// is the normative one).
const TRUE_PEAK_M3: [f32; 4] = [-0.103943, 0.233872, 0.935489, -0.155915];
const TRUE_PEAK_M1: [f32; 4] = [-0.189207, 0.504551, 0.756827, -0.216236];
const TRUE_PEAK_P1: [f32; 4] = [-0.216236, 0.756827, 0.504551, -0.189207];
const TRUE_PEAK_P3: [f32; 4] = [-0.155915, 0.935489, 0.233872, -0.103943];

/// The four coefficient vectors in the C's evaluation order.
const TRUE_PEAK_MATRIX: [[f32; 4]; 4] = [TRUE_PEAK_M3, TRUE_PEAK_M1, TRUE_PEAK_P1, TRUE_PEAK_P3];

/// C `get_sample_peak` (R52): `max(|prev[0..4]|, |samples[i]|)` over the
/// `floor(n/4)*4` samples of complete groups only — the trailing `n % 4`
/// samples are **not** part of this block's peak (they go to the history;
/// **Q-4**). The C seeds the max from lane 0 of the absolute-value vectors
/// (no zero seed); the absolute values are `>= 0`, so the zero seed of the
/// port's fold is equivalent except for an all-NaN input (unreachable:
/// the generators produce finite samples; `f32::max` has `fmaxf`'s NaN
/// semantics).
fn get_sample_peak(previous: [f32; 4], samples: &[f32], nr_samples: usize) -> f32 {
    // A plane shorter than the declared frame count (the public API allows
    // it — `AudioPacket.planes` / `frames` are independent fields; the C
    // reads past the plane here — a heap OOB, UB). Mirror the ingestion
    // path's `src.len().min(frames)` guard (`place_audio` /
    // `push_back_audio`): process only the samples that exist. Every
    // in-tree producer emits exact-length planes, so this is a no-op on
    // every reachable path.
    let nr_samples = nr_samples.min(samples.len());
    let mut peak = abs_max4(&previous);
    let mut i = 0;
    while i + 3 < nr_samples {
        peak = peak.max(abs_max4(&[
            samples[i],
            samples[i + 1],
            samples[i + 2],
            samples[i + 3],
        ]));
        i += 4;
    }
    peak
}

/// C `get_true_peak` (R52 + §6.2): the sample peak **plus** the four
/// interpolated points of every window shift — the window starts as the
/// 4-sample history and, for each group of four new samples, shifts in
/// `x0..x3` one at a time (four window positions per group), evaluating
/// `(w · m3, w · m1, w · p1, w · p3)` at each and folding their absolute
/// values into the peak. The window carries over between groups (after the
/// four shifts of a group it **is** the group).
fn get_true_peak(previous: [f32; 4], samples: &[f32], nr_samples: usize) -> f32 {
    // Same clamp as [`get_sample_peak`] (a plane shorter than the declared
    // frame count; the C reads out of bounds — UB).
    let nr_samples = nr_samples.min(samples.len());
    let mut work = previous;
    let mut peak = abs_max4(&previous);
    let mut i = 0;
    while i + 3 < nr_samples {
        let group = [samples[i], samples[i + 1], samples[i + 2], samples[i + 3]];
        // Include the actual sample values in the peak.
        peak = peak.max(abs_max4(&group));
        // Shift in the next point, four times (the group consumed).
        for x in group {
            work = [work[1], work[2], work[3], x];
            for m in TRUE_PEAK_MATRIX {
                let out = work[0] * m[0] + work[1] * m[1] + work[2] * m[2] + work[3] * m[3];
                peak = peak.max(out.abs());
            }
        }
        i += 4;
    }
    peak
}

/// `max(|a|, |b|, |c|, |d|)` (the C's `abs_ps` + `hmax_ps`).
fn abs_max4(v: &[f32; 4]) -> f32 {
    v.iter().fold(0.0f32, |m, &x| m.max(x.abs()))
}

/// C `volmeter_process_peak_last_samples` (R54): the per-channel 4-sample
/// history update — `n == 0` unchanged; `1..3` shift the history left by
/// `n` and append the new samples; `>= 4` the last four samples. (The C's
/// sequential assignments read the not-yet-overwritten entries — the port
/// keeps the same order.)
fn update_history(history: &mut [f32; 4], samples: &[f32], n: usize) {
    // Same clamp as [`get_sample_peak`] (the `1..3` arms read
    // `samples[0..n]` and the `_` arm `samples[n-4..n]` — a plane shorter
    // than the declared frame count would index out of bounds; the C reads
    // out of bounds, UB).
    let n = n.min(samples.len());
    match n {
        0 => {}
        1 => {
            history[0] = history[1];
            history[1] = history[2];
            history[2] = history[3];
            history[3] = samples[0];
        }
        2 => {
            history[0] = history[2];
            history[1] = history[3];
            history[2] = samples[0];
            history[3] = samples[1];
        }
        3 => {
            history[0] = history[3];
            history[1] = samples[0];
            history[2] = samples[1];
            history[3] = samples[2];
        }
        _ => {
            history[0] = samples[n - 4];
            history[1] = samples[n - 3];
            history[2] = samples[n - 2];
            history[3] = samples[n - 1];
        }
    }
}

/// The planes a volmeter callback sees (C: `struct audio_data` — the
/// `data->data[i]` pointers; `None` = a null/absent plane, which R52/R53
/// skip **without** consuming a meter channel number).
#[derive(Debug, Clone, Copy)]
pub struct MeterPlanes<'a> {
    /// The planes (at most [`MAX_AUDIO_CHANNELS`]; `None` = NULL).
    pub planes: [Option<&'a [f32]>; MAX_AUDIO_CHANNELS],
    /// `data->frames`.
    pub frames: u32,
}

impl<'a> MeterPlanes<'a> {
    /// Build the capture-callback view of a stored packet: the planes
    /// `source->audio_data` copied are the non-null ones; the rest are
    /// NULL (C: `data.data[i]` beyond `audio_output_get_planes`).
    #[must_use]
    pub fn from_store(store: &'a AudioDataStore) -> Self {
        let mut planes: [Option<&'a [f32]>; MAX_AUDIO_CHANNELS] = [None; MAX_AUDIO_CHANNELS];
        for (slot, plane) in planes.iter_mut().zip(&store.planes) {
            *slot = Some(plane);
        }
        Self {
            planes,
            frames: store.frames,
        }
    }
}

/// R51: `nr = clamp(count of non-null planes among 8, 0, 8)` (C:
/// `get_nr_channels_from_audio_data`).
fn nr_channels_from_planes(data: &MeterPlanes<'_>) -> usize {
    data.planes
        .iter()
        .filter(|p| p.is_some())
        .count()
        .min(MAX_AUDIO_CHANNELS)
}

/// A registered volmeter callback (C: `obs_volmeter_updated_t` —
/// `(param, magnitude[8], peak[8], input_peak[8])`; the port's callback
/// closes over its own param and receives the three dB arrays as slices).
pub type VolmeterCallback = Box<dyn FnMut(&[f32], &[f32], &[f32])>;

/// The volmeter state behind the shared cell (C: `struct obs_volmeter` —
/// the `mutex`-protected fields; a fresh meter is all-zero: `bzalloc`,
/// `peak_meter_type = SAMPLE_PEAK_METER`, R50).
#[derive(Debug, Default)]
struct VolmeterState {
    /// C: `volmeter->type` — stored, **unused** (R50: `obs_volmeter_create`
    /// stores the type and nothing ever reads it — the field is kept for
    /// the shape of the C struct, hence the allow).
    #[allow(dead_code)]
    fader_type: u32,
    /// The attached source (C: `volmeter->source`).
    source: Option<SourceId>,
    /// `cur_db` — the dB of the source volume at the last signal (R50).
    cur_db: f32,
    /// `peak_meter_type` (R55).
    peak_meter_type: PeakMeterType,
    /// `prev_samples[8][4]` — the per-channel 4-sample history (R52/R54).
    prev_samples: [[f32; 4]; MAX_AUDIO_CHANNELS],
    /// `magnitude[8]` (R53).
    magnitude: [f32; MAX_AUDIO_CHANNELS],
    /// `peak[8]` (R52).
    peak: [f32; MAX_AUDIO_CHANNELS],
}

/// One callback registration (C: `struct meter_cb` in the
/// `callback_mutex`-protected `DARRAY`; removal erases the first entry
/// equal to the `(function, param)` pair — the runner registers one
/// function, so the port matches on the param).
struct VolmeterCallbackEntry {
    param: String,
    func: VolmeterCallback,
}

impl std::fmt::Debug for VolmeterCallbackEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolmeterCallbackEntry")
            .field("param", &self.param)
            .finish_non_exhaustive()
    }
}

/// The shared volmeter core (C: the `obs_volmeter` allocation; the two
/// [`RefCell`]s are C's `mutex` + `callback_mutex`).
pub struct VolmeterCore {
    state: RefCell<VolmeterState>,
    callbacks: RefCell<Vec<VolmeterCallbackEntry>>,
}

impl std::fmt::Debug for VolmeterCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolmeterCore")
            .field("state", &*self.state.borrow())
            .field("callbacks", &self.callbacks.borrow().len())
            .finish()
    }
}

/// A volmeter (C: `obs_volmeter_t *`): a handle on the shared core.
#[derive(Clone)]
pub struct Volmeter {
    token: HandlerToken,
    core: Rc<VolmeterCore>,
}

impl std::fmt::Debug for Volmeter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Volmeter")
            .field("core", &self.core)
            .finish()
    }
}

impl Volmeter {
    /// C `obs_volmeter_create` (R50): the type is stored but **unused** —
    /// creation never fails on it (C: `bzalloc`; no `default:` failure arm
    /// like the fader's).
    #[must_use]
    pub fn create(fader_type: u32) -> Self {
        Self {
            token: HandlerToken::new(),
            core: Rc::new(VolmeterCore {
                state: RefCell::new(VolmeterState {
                    fader_type,
                    ..Default::default()
                }),
                callbacks: RefCell::new(Vec::new()),
            }),
        }
    }

    /// The attached source (C: `volmeter->source`).
    #[must_use]
    pub fn attached_source(&self) -> Option<SourceId> {
        self.core.state.borrow().source
    }

    /// R55 `obs_volmeter_set_peak_meter_type` (stored under the "meter
    /// lock").
    pub fn set_peak_meter_type(&self, peak_meter_type: PeakMeterType) {
        self.core.state.borrow_mut().peak_meter_type = peak_meter_type;
    }

    /// R50 `obs_volmeter_get_nr_channels`:
    /// `clamp(get_audio_channels(source.sample_info.speakers) or 0 when
    /// unattached, 0, get_audio_channels(output speakers))`. C's
    /// "no audio info → 2" fallback is unreachable in the port (the
    /// [`OutputInfo`](crate::mixer::OutputInfo) always exists — every
    /// script `init`s the core); the vectors only exercise the clamp.
    #[must_use]
    pub fn get_nr_channels(
        &self,
        source: Option<&Source>,
        output_speakers: SpeakerLayout,
    ) -> usize {
        let source_nr = source
            .map(|s| get_audio_channels(s.sample_info.2) as usize)
            .unwrap_or(0);
        let obs_nr = get_audio_channels(output_speakers) as usize;
        source_nr.clamp(0, obs_nr)
    }

    /// R47-shaped attach (R50): connect the `"volume"` handler (updates
    /// `cur_db`), the `"destroy"` handler (detach) **and** the
    /// audio-capture callback (R14), then read the source volume
    /// (C: `obs_source_get_volume` = `user_volume`) into `cur_db`.
    ///
    /// C first detaches from `volmeter->source` — the **old** source. The
    /// port's [`detach`](Self::detach) can only reach the source it is
    /// handed, so attaching to a second source leaves the first source's
    /// registrations in place — but **inert**: every closure captures the
    /// id it was registered for and compares it against `state.source`,
    /// so a registration displaced by a re-attach returns without
    /// touching the meter (the old source's volume signal no longer moves
    /// `cur_db`, its audio no longer meters into the channel state, and
    /// its `"destroy"` no longer clobbers the new attachment).
    pub fn attach(&self, source: &mut Source, id: SourceId) {
        self.detach(source);

        let core = Rc::clone(&self.core);
        let handler: VolumeHandler = Box::new(move |vol: f32| {
            // R50: the "volume" handler updates `cur_db` — no ignore arm
            // (the volmeter has no `set_db`). A registration displaced by
            // a re-attach to another source is inert.
            let mut s = core.state.borrow_mut();
            if s.source != Some(id) {
                return vol;
            }
            s.cur_db = mul_to_db(vol);
            vol
        });
        source.volume_handlers.push(VolumeHandlerSlot {
            token: self.token.clone(),
            handler,
        });

        let core = Rc::clone(&self.core);
        source.destroy_handlers.push(DestroyHandlerSlot {
            token: self.token.clone(),
            handler: Box::new(move || {
                // A registration displaced by a re-attach to another
                // source is inert — the dying old source must not clobber
                // the new attachment.
                let mut s = core.state.borrow_mut();
                if s.source == Some(id) {
                    s.source = None;
                }
            }),
        });

        let core = Rc::clone(&self.core);
        let callback: AudioCaptureCallback = Box::new(
            move |store: &AudioDataStore, muted: bool, user_muted: bool| {
                // R14/R51: the capture path — the port passes the source
                // fields the C callback reads (`user_muted`) instead of the
                // source. A registration displaced by a re-attach to
                // another source is inert — the meter must not meter two
                // sources into one channel state.
                if core.state.borrow().source != Some(id) {
                    return;
                }
                let planes = MeterPlanes::from_store(store);
                core.data_received(&planes, muted, user_muted);
            },
        );
        source.audio_capture_callbacks.push(CaptureCallbackSlot {
            token: self.token.clone(),
            callback,
        });

        let vol = source.user_volume;
        let mut s = self.core.state.borrow_mut();
        s.source = Some(id);
        s.cur_db = mul_to_db(vol);
    }

    /// R50 `obs_volmeter_detach_source` (idempotent): drop this meter's
    /// `"volume"` / `"destroy"` connections **and** its audio-capture
    /// callback from the source and forget it (C:
    /// `obs_source_remove_audio_capture_callback`).
    pub fn detach(&self, source: &mut Source) {
        source
            .volume_handlers
            .retain(|slot| !slot.token.eq(&self.token));
        source
            .destroy_handlers
            .retain(|slot| !slot.token.eq(&self.token));
        source
            .audio_capture_callbacks
            .retain(|slot| !slot.token.eq(&self.token));
        self.core.state.borrow_mut().source = None;
    }

    /// C `obs_volmeter_add_callback` (R55): push the registration.
    pub fn add_callback(&self, param: impl Into<String>, func: VolmeterCallback) {
        self.core
            .callbacks
            .borrow_mut()
            .push(VolmeterCallbackEntry {
                param: param.into(),
                func,
            });
    }

    /// C `obs_volmeter_remove_callback` (R55): erase the **first** entry
    /// whose param equals.
    pub fn remove_callback(&self, param: &str) {
        let mut cbs = self.core.callbacks.borrow_mut();
        if let Some(i) = cbs.iter().position(|e| e.param == param) {
            cbs.remove(i);
        }
    }

    /// R51 `volmeter_source_data_received` (the capture callback body):
    /// under the "meter lock" process the peak (R52, incl. the R54 history
    /// update) and the magnitude (R53), scale by
    /// `mul = (muted && !user_muted) ? 0 : db_to_mul(cur_db)` and convert
    /// to dB — `magnitude_db[ch] = mul_to_db(magnitude[ch] * mul)`,
    /// `peak_db[ch] = mul_to_db(peak[ch] * mul)`,
    /// `input_peak_db[ch] = mul_to_db(peak[ch])` (the input peak is **not**
    /// volume-scaled) — then invoke the callbacks (newest registration
    /// first) outside the state borrow (C fires under the
    /// `callback_mutex`, after releasing the meter mutex).
    pub fn data_received(&self, data: &MeterPlanes<'_>, muted: bool, user_muted: bool) {
        self.core.data_received(data, muted, user_muted)
    }
}

impl VolmeterCore {
    /// The R51 body (see [`Volmeter::data_received`]).
    pub fn data_received(&self, data: &MeterPlanes<'_>, muted: bool, user_muted: bool) {
        let (magnitude_db, peak_db, input_peak_db) = {
            let mut s = self.state.borrow_mut();
            let nr = nr_channels_from_planes(data);
            process_peak(&mut s, data, nr);
            process_magnitude(&mut s, data, nr);
            let mul = if muted && !user_muted {
                0.0
            } else {
                db_to_mul(s.cur_db)
            };
            let mut mag = [0.0f32; MAX_AUDIO_CHANNELS];
            let mut pk = [0.0f32; MAX_AUDIO_CHANNELS];
            let mut ip = [0.0f32; MAX_AUDIO_CHANNELS];
            for ch in 0..MAX_AUDIO_CHANNELS {
                mag[ch] = mul_to_db(s.magnitude[ch] * mul);
                pk[ch] = mul_to_db(s.peak[ch] * mul);
                ip[ch] = mul_to_db(s.peak[ch]);
            }
            (mag, pk, ip)
        };
        let mut cbs = self.callbacks.borrow_mut();
        for entry in cbs.iter_mut().rev() {
            (entry.func)(&magnitude_db, &peak_db, &input_peak_db);
        }
    }
}

/// R52 *peak* (+ the R54 history update): iterate the planes in index
/// order, skipping null planes, assigning meter channel numbers `0,1,..`
/// to the non-null ones until `nr` are done; per channel the sample peak
/// (or the §6.2 true peak) over the history + `floor(n/4)*4` samples;
/// channels `nr..7` get `peak = 0`.
fn process_peak(s: &mut VolmeterState, data: &MeterPlanes<'_>, nr: usize) {
    let frames = data.frames as usize;
    let mut channel_nr = 0;
    for plane in data.planes.iter() {
        if channel_nr >= nr {
            break;
        }
        let Some(samples) = *plane else { continue };
        // D-1: the port's planes are always aligned — the C's
        // misalignment diagnostic / `peak = 1.0` path is not reproduced
        // (the spec allows it; the vector does not compare the values).
        let previous = s.prev_samples[channel_nr];
        let peak = match s.peak_meter_type {
            PeakMeterType::TruePeak => get_true_peak(previous, samples, frames),
            PeakMeterType::Sample => get_sample_peak(previous, samples, frames),
        };
        update_history(&mut s.prev_samples[channel_nr], samples, frames);
        s.peak[channel_nr] = peak;
        channel_nr += 1;
    }

    // Clear the peak of the channels that have not been handled (the
    // magnitudes are **not** cleared — Q-4).
    for peak in s.peak.iter_mut().skip(channel_nr) {
        *peak = 0.0;
    }
}

/// R53 *magnitude*: per non-null plane/channel, `sum = Σ s*s` (f32, in
/// order), `magnitude = sqrtf(sum / n)` — `frames == 0` gives NaN.
/// Channels `>= nr` keep their previous magnitude (Q-4: never reset).
fn process_magnitude(s: &mut VolmeterState, data: &MeterPlanes<'_>, nr: usize) {
    let frames = data.frames as usize;
    let mut channel_nr = 0;
    for plane in data.planes.iter() {
        if channel_nr >= nr {
            break;
        }
        let Some(samples) = *plane else { continue };
        let mut sum = 0.0f32;
        for &sample in samples.iter().take(frames) {
            sum += sample * sample;
        }
        s.magnitude[channel_nr] = (sum / frames as f32).sqrt();
        channel_nr += 1;
    }
}

#[cfg(test)]
#[allow(
    // The pinned expectations are the C vectors' `%.9g` values (9
    // significant digits — the exact f32 round-trip of the committed
    // goldens; truncating them could shift the comparison at the rounding
    // boundary).
    clippy::excessive_precision
)]
mod tests {
    use super::*;
    use crate::mixer::{LogLevel, LogSink, OutputInfo};
    use crate::source::{AudioPacket, SourceCtx, SourceKind};
    use obs_media_io::enums::AudioFormat;

    struct NullLog;
    impl LogSink for NullLog {
        fn log(&mut self, _level: LogLevel, _msg: &str) {}
    }

    fn src() -> Source {
        Source::new("a", SourceKind::Input)
    }

    /// The conformance runner's `gen_fill` sine (f64 arithmetic, `scale =
    /// 1 - 0.25 * ch`, f32 result — bit-exact against the C generator).
    fn sine(ch: usize, frames: u32, freq: f64, amp: f64, start: f64, rate: u32) -> Vec<f32> {
        let scale = 1.0 - 0.25 * ch as f64;
        (0..frames)
            .map(|i| {
                (amp * (2.0 * std::f64::consts::PI * freq * (start + i as f64) / rate as f64).sin()
                    * scale) as f32
            })
            .collect()
    }

    fn meter_planes(planes: &[Vec<f32>], frames: u32) -> MeterPlanes<'_> {
        let mut p: [Option<&[f32]>; MAX_AUDIO_CHANNELS] = [None; MAX_AUDIO_CHANNELS];
        for (slot, plane) in p.iter_mut().zip(planes) {
            *slot = Some(plane);
        }
        MeterPlanes { planes: p, frames }
    }

    /// P2-14.2 done-when: a sine input yields the expected dB — the
    /// `50_volmeter_basic` first block (1 kHz, amplitude 0.5, 1024 frames,
    /// volume 1): the RMS magnitude and the sample peak, per channel (the
    /// channel scale `1 - 0.25*ch`).
    #[test]
    fn sine_input_yields_expected_db() {
        let m = Volmeter::create(0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        {
            let seen = Rc::clone(&seen);
            m.add_callback(
                "cb",
                Box::new(move |mag, pk, ip| {
                    seen.borrow_mut()
                        .push((mag[0], mag[1], pk[0], pk[1], ip[0]));
                }),
            );
        }

        let ch0 = sine(0, 1024, 1000.0, 0.5, 0.0, 48_000);
        let ch1 = sine(1, 1024, 1000.0, 0.5, 0.0, 48_000);
        m.data_received(&meter_planes(&[ch0, ch1], 1024), false, false);
        let (mag0, mag1, pk0, pk1, ip0) = seen.borrow()[0];
        assert_eq!(mag0, -9.02014446); // RMS of the 0.5 sine
        assert_eq!(mag1, -11.518919); // the 0.75-scaled channel
        assert_eq!(pk0, -6.02060032); // sample peak 0.5
        assert_eq!(pk1, -8.51937485); // 0.375
        assert_eq!(ip0, -6.02060032); // the input peak (never volume-scaled)

        // The vector's second block: the source volume at 0.5 — the
        // magnitude/peak scale by the volume, the input peak does not.
        m.core.state.borrow_mut().cur_db = mul_to_db(0.5);
        let ch0 = sine(0, 1024, 1000.0, 0.5, 1024.0, 48_000);
        let ch1 = sine(1, 1024, 1000.0, 0.5, 1024.0, 48_000);
        m.data_received(&meter_planes(&[ch0, ch1], 1024), false, false);
        let (mag0, _mag1, pk0, _pk1, ip0) = seen.borrow()[1];
        assert_eq!(mag0, -15.0794897);
        assert_eq!(pk0, -12.0412006);
        assert_eq!(ip0, -6.02060032);
    }

    /// P2-14.3 done-when: the true-peak reading of the
    /// `51_volmeter_peak_types` test signals — the 16-frame impulse (the
    /// interpolated points stay below the sample value) and the 11 kHz
    /// sine (the inter-sample peak **above** the sample peak), in both
    /// peak modes.
    #[test]
    fn true_peak_test_signal_reading() {
        let m = Volmeter::create(0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        {
            let seen = Rc::clone(&seen);
            m.add_callback(
                "cb",
                Box::new(move |mag, pk, _ip| {
                    seen.borrow_mut().push((mag[0], mag[1], pk[0], pk[1]))
                }),
            );
        }

        // impulse 5 1, 16 frames (the vector's block; the history starts
        // zero and the impulse block leaves it zero again).
        let mut impulse = vec![0.0f32; 16];
        impulse[5] = 1.0;
        let impulse_scaled: Vec<f32> = impulse.iter().map(|v| v * 0.75).collect();
        let planes = [impulse, impulse_scaled];
        let data = meter_planes(&planes, 16);

        // Sample peak: the impulse dominates (1.0 / 0.75).
        m.data_received(&data, false, false);
        {
            let (mag0, mag1, pk0, pk1) = seen.borrow()[0];
            assert_eq!(mag0, -12.0412006); // sqrt(1/16)
            assert_eq!(mag1, -14.5399752);
            assert_eq!(pk0, 0.0);
            assert_eq!(pk1, -2.49877477);
        }

        // True peak, same impulse: the interpolated points (max 0.935489
        // for ch0) stay below the sample value — the reading is unchanged.
        m.set_peak_meter_type(PeakMeterType::TruePeak);
        m.data_received(&data, false, false);
        {
            let (_, _, pk0, pk1) = seen.borrow()[1];
            assert_eq!(pk0, 0.0);
            assert_eq!(pk1, -2.49877477);
        }

        // True peak of the 11 kHz / 0.8 sine: the inter-sample peak
        // exceeds the sample peak (the vector's reading).
        let s0 = sine(0, 16, 11_000.0, 0.8, 0.0, 48_000);
        let s1 = sine(1, 16, 11_000.0, 0.8, 0.0, 48_000);
        let planes = [s0, s1];
        let data = meter_planes(&planes, 16);
        m.data_received(&data, false, false);
        {
            let (mag0, mag1, pk0, pk1) = seen.borrow()[2];
            assert_eq!(mag0, -5.17326641);
            assert_eq!(mag1, -7.67204189);
            assert_eq!(pk0, -0.4968611); // 0.94491 — above the 0.8 sample peak
            assert_eq!(pk1, -2.99563622);
        }

        // Sample peak of the same sine: 0.8 / 0.6.
        m.set_peak_meter_type(PeakMeterType::Sample);
        m.data_received(&data, false, false);
        {
            let (_, _, pk0, pk1) = seen.borrow()[3];
            assert_eq!(pk0, -1.93820012);
            assert_eq!(pk1, -4.43697453);
        }
    }

    /// Q-4 / R54: the frame-count quirks of `52_volmeter_framecount` —
    /// only complete groups of four feed the block's own peak, the trailing
    /// samples live in the 4-sample history (and surface in the next
    /// peak), `frames == 0` gives a NaN magnitude and an unchanged history.
    #[test]
    fn frame_count_and_history_quirks() {
        let m = Volmeter::create(0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        {
            let seen = Rc::clone(&seen);
            m.add_callback(
                "cb",
                Box::new(move |mag, pk, _ip| seen.borrow_mut().push((mag[0], pk[0]))),
            );
        }
        let feed = |m: &Volmeter, plane: Vec<f32>, n: u32| {
            let arr = [plane];
            let data = meter_planes(&arr, n);
            m.data_received(&data, false, false);
        };

        // ramp 0.1 + 0.1*i over 5 frames (the gen_fill f64 arithmetic):
        // 0.1..0.5; the peak covers the first 4 (floor(5/4)*4) → 0.4; the
        // history keeps the last 4.
        let ramp: Vec<f32> = (0..5).map(|i| (0.1 + 0.1 * f64::from(i)) as f32).collect();
        feed(&m, ramp, 5);
        assert_eq!(seen.borrow()[0], (-9.58607292, -7.95880032)); // RMS 0.33166, peak 0.4

        // 3 frames const 0.9: no complete group → the peak is the history
        // max (0.5); the history becomes [0.5, 0.9, 0.9, 0.9].
        feed(&m, vec![0.9; 3], 3);
        assert_eq!(seen.borrow()[1], (-0.915150046, -6.02060032));

        // 1 frame const 0.2: the peak is the history max (0.9).
        feed(&m, vec![0.2; 1], 1);
        assert_eq!(seen.borrow()[2], (-13.9794006, -0.915150046));

        // 2 frames const 0.3 → peak still 0.9; 4 frames const 0.05 → the
        // history is now all 0.05.
        feed(&m, vec![0.3; 2], 2);
        assert_eq!(seen.borrow()[3], (-10.4575739, -0.915150046));
        feed(&m, vec![0.05; 4], 4);
        assert_eq!(seen.borrow()[4], (-26.0206013, -0.915150046));

        // 7 frames const 0.05: one complete group (0.05) + the history
        // (0.05) → 0.05.
        feed(&m, vec![0.05; 7], 7);
        assert_eq!(seen.borrow()[5], (-26.0206013, -26.0206013));

        // 0 frames: the magnitude is sqrt(0/0) = NaN; the peak keeps the
        // history (0.05); the history is unchanged.
        feed(&m, vec![0.05; 1], 0);
        let (mag, pk) = seen.borrow()[6];
        assert!(mag.is_nan());
        assert_eq!(pk, -26.0206013);
        assert_eq!(m.core.state.borrow().prev_samples[0], [0.05; 4]);
    }

    /// Q-4: the channel magnitudes beyond the current plane count are
    /// never cleared (only the peaks are) — the `53_volmeter_channels`
    /// shape: 8 planes, then 2 planes (the values here are the exact
    /// binary fractions so the expected dBs are exact).
    #[test]
    fn magnitudes_beyond_plane_count_are_stale() {
        let m = Volmeter::create(0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        {
            let seen = Rc::clone(&seen);
            m.add_callback(
                "cb",
                Box::new(move |mag, pk, _ip| {
                    seen.borrow_mut().push((mag.to_vec(), pk.to_vec()));
                }),
            );
        }

        // 8 planes: the channel scales 1, 0.75, 0.5, 0.25, 0, -0.125, ...
        // at level 0.5 → 0.5, 0.375, 0.25, 0.125, 0, ... (all exact).
        let levels = [0.5f32, 0.375, 0.25, 0.125, 0.0, -0.125, -0.25, -0.375];
        let planes: Vec<Vec<f32>> = levels.iter().map(|&v| vec![v; 8]).collect();
        m.data_received(&meter_planes(&planes, 8), false, false);

        // 2 planes const 0.25/0.1875: channels 0/1 update; channels 2..7
        // keep the stale magnitudes (Q-4) while their peaks are zeroed.
        let planes2 = vec![vec![0.25; 8], vec![0.1875; 8]];
        m.data_received(&meter_planes(&planes2, 8), false, false);
        let (mag, pk) = seen.borrow()[1].clone();
        assert_eq!(mag[0], -12.0412006); // 0.25
        assert_eq!(mag[1], -14.5399752); // 0.1875
        assert_eq!(mag[2], -12.0412006); // stale (0.25)
        assert_eq!(mag[3], -18.0618); // stale (0.125)
        assert!(mag[4].is_infinite() && mag[4] < 0.0); // stale 0 → -inf
        assert_eq!(mag[5], -18.0618); // stale (|-0.125|)
        assert_eq!(mag[6], -12.0412006);
        assert_eq!(mag[7], -8.51937485);
        for (ch, v) in pk.iter().enumerate().skip(2) {
            assert!(v.is_infinite(), "peak {ch} zeroed");
        }
    }

    /// R51 (the `55_volmeter_muted_flag` shape): the callback `muted` flag
    /// with `!user_muted` zeroes the multiplier (push-to-mute/disable); a
    /// **user** mute leaves the levels unscaled; the input peak is never
    /// scaled.
    #[test]
    fn muted_flag_semantics() {
        let m = Volmeter::create(0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        {
            let seen = Rc::clone(&seen);
            m.add_callback(
                "cb",
                Box::new(move |mag, pk, ip| seen.borrow_mut().push((mag[0], pk[0], ip[0]))),
            );
        }
        let plane = vec![0.5; 4];
        let arr = [plane];
        let data = meter_planes(&arr, 4);

        // muted = true, user_muted = false → mul 0.
        m.data_received(&data, true, false);
        let (mag, pk, ip) = seen.borrow()[0];
        assert!(mag.is_infinite() && mag < 0.0);
        assert!(pk.is_infinite() && pk < 0.0);
        assert_eq!(ip, -6.02060032); // the input peak unscaled

        // muted = true, user_muted = true → unscaled.
        m.data_received(&data, true, true);
        let (mag, pk, ip) = seen.borrow()[1];
        assert_eq!(mag, -6.02060032);
        assert_eq!(pk, -6.02060032);
        assert_eq!(ip, -6.02060032);
    }

    /// R50: `get_nr_channels` clamps the source's channel count to the
    /// output's (0 while unattached or before the first packet).
    #[test]
    fn nr_channels_clamping() {
        let m = Volmeter::create(0);
        let mut source = src();
        // Unattached → 0 (the C reads no source).
        assert_eq!(m.get_nr_channels(None, SpeakerLayout::Stereo), 0);
        // Attached but no packet yet: sample_info is zero → 0.
        m.attach(&mut source, 0);
        assert_eq!(m.get_nr_channels(Some(&source), SpeakerLayout::Stereo), 0);
        // After a stereo packet: 2.
        source.sample_info = (48_000, AudioFormat::FloatPlanar, SpeakerLayout::Stereo);
        assert_eq!(m.get_nr_channels(Some(&source), SpeakerLayout::Stereo), 2);
        // A 5.1 source clamps to a stereo output.
        source.sample_info = (48_000, AudioFormat::FloatPlanar, SpeakerLayout::Point51);
        assert_eq!(m.get_nr_channels(Some(&source), SpeakerLayout::Stereo), 2);
        assert_eq!(m.get_nr_channels(Some(&source), SpeakerLayout::Point51), 6);
    }

    /// R55/R48: the callbacks fire newest registration first; removal
    /// erases the first matching param.
    #[test]
    fn callback_order_and_removal() {
        let m = Volmeter::create(0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        for tag in ["first", "second"] {
            let seen = Rc::clone(&seen);
            m.add_callback(
                tag,
                Box::new(move |mag, _pk, _ip| seen.borrow_mut().push((tag.to_owned(), mag[0]))),
            );
        }
        let plane = vec![0.5; 4];
        let arr = [plane];
        let data = meter_planes(&arr, 4);
        m.data_received(&data, false, false);
        let order: Vec<String> = seen.borrow().iter().map(|(t, _)| t.clone()).collect();
        assert_eq!(order, vec!["second", "first"]);

        m.remove_callback("first");
        seen.borrow_mut().clear();
        m.data_received(&data, false, false);
        let order: Vec<String> = seen.borrow().iter().map(|(t, _)| t.clone()).collect();
        assert_eq!(order, vec!["second"]);
    }

    /// D-1 (the documented deviation): the port's planes are aligned — a
    /// plane the C would reject as misaligned is processed normally (the
    /// vector does not compare the values).
    #[test]
    fn unaligned_planes_treated_as_aligned() {
        let m = Volmeter::create(0);
        m.data_received(&meter_planes(&[vec![0.0; 8]], 8), false, false);
        let s = m.core.state.borrow();
        assert_eq!(s.peak[0], 0.0); // not the C's 1.0
        assert_eq!(s.prev_samples[0], [0.0; 4]); // the history *is* updated
    }

    /// The capture path (R14/R22) through the source: `output_audio` fires
    /// the registered capture callbacks with the unadjusted packet and the
    /// `source_muted` flag; a user mute leaves the levels unscaled (R51).
    #[test]
    fn capture_path_through_output_audio() {
        let mut log = NullLog;
        let output = OutputInfo {
            sample_rate: 48_000,
            format: AudioFormat::FloatPlanar,
            speakers: SpeakerLayout::Stereo,
        };
        let mut source = src();
        let m = Volmeter::create(0);
        m.attach(&mut source, 0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        {
            let seen = Rc::clone(&seen);
            m.add_callback(
                "cb",
                Box::new(move |mag, pk, _ip| seen.borrow_mut().push((mag[0], pk[0]))),
            );
        }

        let pkt = AudioPacket {
            samples_per_sec: 48_000,
            format: AudioFormat::FloatPlanar,
            speakers: SpeakerLayout::Stereo,
            frames: 1024,
            timestamp: 1_000_000_000,
            planes: vec![
                sine(0, 1024, 1000.0, 0.5, 0.0, 48_000),
                sine(1, 1024, 1000.0, 0.5, 0.0, 48_000),
            ],
        };
        let mut ctx = SourceCtx {
            output,
            clock_ns: 1_000_000_000,
            log: &mut log,
        };
        source.output_audio(&pkt, &mut ctx);
        assert_eq!(seen.borrow()[0], (-9.02014446, -6.02060032));

        // A user mute leaves the levels unscaled (R51: muted && !user_muted).
        source.set_muted(true, 1_000_000_000);
        source.output_audio(&pkt, &mut ctx);
        assert_eq!(seen.borrow()[1], (-9.02014446, -6.02060032));
    }

    /// P2-14 fix round: re-attaching the meter to a *different* source
    /// leaves the old source's registrations in place (the port's `detach`
    /// can only reach the source it is handed; C's detach reads
    /// `volmeter->source` — the old one), but a displaced registration is
    /// inert: the old source's volume signal neither moves `cur_db` nor
    /// meters its audio into the channel state, and destroying the old
    /// source does not clobber the new attachment. (No committed vector
    /// re-attaches — latent edge.)
    #[test]
    fn cross_source_reattach_displaces_old_registrations() {
        let mut log = NullLog;
        let output = OutputInfo {
            sample_rate: 48_000,
            format: AudioFormat::FloatPlanar,
            speakers: SpeakerLayout::Stereo,
        };
        let mut a = src();
        let mut b = src();
        let m = Volmeter::create(0);
        m.attach(&mut a, 0);
        m.attach(&mut b, 1); // re-attach to a different source
        assert_eq!(m.attached_source(), Some(1));

        let seen = Rc::new(RefCell::new(Vec::new()));
        {
            let seen = Rc::clone(&seen);
            m.add_callback(
                "cb",
                Box::new(move |mag, pk, _ip| seen.borrow_mut().push((mag[0], pk[0]))),
            );
        }

        let pkt = AudioPacket {
            samples_per_sec: 48_000,
            format: AudioFormat::FloatPlanar,
            speakers: SpeakerLayout::Stereo,
            frames: 4,
            timestamp: 1_000_000_000,
            planes: vec![vec![0.5; 4], vec![0.5; 4]],
        };
        let mut ctx = SourceCtx {
            output,
            clock_ns: 1_000_000_000,
            log: &mut log,
        };

        // The old source's audio is inert — it does not meter.
        a.output_audio(&pkt, &mut ctx);
        assert!(seen.borrow().is_empty());

        // The old source's volume signal is inert — it does not move
        // `cur_db` (a 0.25 rewrite would scale the metered block to
        // -18.0618 instead).
        a.set_volume(0.25, 0);
        b.output_audio(&pkt, &mut ctx);
        assert_eq!(seen.borrow()[0], (-6.02060032, -6.02060032)); // cur_db still 0

        // Destroying the old source does not clobber the new attachment.
        a.destroy();
        assert_eq!(m.attached_source(), Some(1));
    }

    /// P2-14 fix round: a plane **shorter** than the declared frame count
    /// (`AudioPacket.planes` / `frames` are independent public fields — the
    /// public API allows the mismatch; the C reads past the plane — a heap
    /// OOB, UB). The port clamps to the samples that exist (mirroring the
    /// ingestion path's `src.len().min(frames)` guard) instead of panicking.
    /// Unreachable from every in-tree producer — latent edge.
    #[test]
    fn short_plane_clamped_to_its_length() {
        let m = Volmeter::create(0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        {
            let seen = Rc::clone(&seen);
            m.add_callback(
                "cb",
                Box::new(move |mag, pk, _ip| seen.borrow_mut().push((mag[0], pk[0]))),
            );
        }

        // A full 4-frame block first: the history holds the last four.
        m.data_received(&meter_planes(&[vec![0.5, 0.4, 0.3, 0.2]], 4), false, false);

        // Then 4 declared frames against a 2-sample plane: the C reads
        // samples[2..4] out of bounds; the port clamps — no complete group,
        // the peak is the history max (0.5) and the history shifts by the
        // two samples that exist.
        m.data_received(&meter_planes(&[vec![0.9, 0.8]], 4), false, false);
        {
            let (mag, pk) = seen.borrow()[1];
            assert_eq!(pk, -6.02060032); // the history max (0.5)
            assert_eq!(mag, -4.4069195); // sqrt((0.9² + 0.8²) / 4)
        }
        assert_eq!(m.core.state.borrow().prev_samples[0], [0.3, 0.2, 0.9, 0.8]);

        // The true-peak path clamps the same way (no complete group → the
        // peak is the history max, now 0.9).
        m.set_peak_meter_type(PeakMeterType::TruePeak);
        m.data_received(&meter_planes(&[vec![0.1, 0.1]], 4), false, false);
        {
            let (_, pk) = seen.borrow()[2];
            assert_eq!(pk, -0.915150046); // the history max (0.9)
        }
    }
}
