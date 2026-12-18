//! Faders (P2-14.1): the cubic / IEC 60268-18 / logarithmic conversion
//! curves and the `obs_fader` API — spec S-032 §5.7 R45–R49, ported from
//! `libobs/obs-audio-controls.c`.
//!
//! # What this module is (and is not)
//!
//! In the C build an [`Fader`] is a standalone object (created with
//! `obs_fader_create`) that connects to a source's `"volume"` / `"destroy"`
//! signal handlers and drives the source with `obs_source_set_volume`. The
//! phase-2 port keeps that shape with the crate's single-threaded
//! conventions (spec §7: the vectors are single-threaded; C's `mutex` /
//! `callback_mutex` become per-call [`RefCell`] borrows):
//!
//! - the fader owns its state behind an [`Rc<RefCell<..>>`] ([`FaderCore`])
//!   so the source-side handler closures can reach it (C: the signal
//!   handler's `void *param` **is** the fader pointer);
//! - `attach_source` registers the [`Source::volume_handlers`] /
//!   [`Source::destroy_handlers`] entries (identity: the
//!   [`HandlerToken`](crate::source::HandlerToken) — C's (function, param)
//!   pair); the owner applies the volume `set_db` wants (the fader does not
//!   own the mixer) through [`Source::set_volume`], which fires the signal
//!   — the fader's own handler then swallows it (**Q-6** is preserved:
//!   `set_db` arms `ignore_next_signal` before the signal, even with no
//!   source attached);
//! - C's two mutexes map to the two [`RefCell`]s of [`FaderCore`]: the
//!   state (`mutex`) and the callback list (`callback_mutex`, held while
//!   the callbacks run — a callback that re-enters the list panics here
//!   where C would deadlock on the non-recursive mutex; the vectors never
//!   re-enter).
//!
//! The conversion curves are the faithful port of R45 (the arithmetic
//! order — `(def - 1.0f) / 0.25f * 9.0f` etc. — and the `f32` constants are
//! preserved; **Q-5**: the IEC `db_to_def` is *not* the inverse of
//! `def_to_db` below −60 dB, the piecewise tables decide).
//!
//! Matrix: `docs/tests/obs-audio-mix-fader.md`.

use std::cell::RefCell;
use std::rc::Rc;

use obs_media_io::audio_math::{db_to_mul, mul_to_db};

use crate::mixer::SourceId;
use crate::source::{DestroyHandlerSlot, HandlerToken, Source, VolumeHandler, VolumeHandlerSlot};

/// C `LOG_OFFSET_DB` (`obs-audio-controls.c`).
pub const LOG_OFFSET_DB: f32 = 6.0;
/// C `LOG_RANGE_DB`.
pub const LOG_RANGE_DB: f32 = 96.0;
/// C `LOG_OFFSET_VAL` — "equals -log10f(LOG_OFFSET_DB)" (the literal is
/// what the C uses; the f32 rounding of the decimal is identical on both
/// sides — the precision is the C source's, not excessive by choice).
// The C writes these two constants with 17 significant digits; the port
// keeps the exact C literals (truncating them could shift the f32 at the
// rounding boundary).
#[allow(clippy::excessive_precision)]
pub const LOG_OFFSET_VAL: f32 = -0.77815125038364363;
/// C `LOG_RANGE_VAL` — "equals -log10f(-LOG_RANGE_DB + LOG_OFFSET_DB)".
#[allow(clippy::excessive_precision)]
pub const LOG_RANGE_VAL: f32 = -2.00860017176191756;

/// C `cubic_def_to_db` (R45): `def == 1 → 0`, `def <= 0 → -inf`, else
/// `mul_to_db(def³)` (the cube is `(def * def) * def` — C's left
/// association).
#[must_use]
pub fn cubic_def_to_db(def: f32) -> f32 {
    if def == 1.0 {
        0.0
    } else if def <= 0.0 {
        f32::NEG_INFINITY
    } else {
        mul_to_db(def * def * def)
    }
}

/// C `cubic_db_to_def` (R45): `db == 0 → 1`, `db == -inf → 0`, else
/// `cbrtf(db_to_mul(db))`.
#[must_use]
pub fn cubic_db_to_def(db: f32) -> f32 {
    if db == 0.0 {
        1.0
    } else if db == f32::NEG_INFINITY {
        0.0
    } else {
        db_to_mul(db).cbrt()
    }
}

/// C `iec_def_to_db` (R45, the IEC 60268-18 table): the segment boundaries
/// are `0.75 / 0.5 / 0.3 / 0.15 / 0.075 / 0.025 / 0.001`; below `0.001`
/// (and at/below `0`) → `-inf`, `1` → `0`, above `1` the first segment
/// continues (positive dB).
#[must_use]
pub fn iec_def_to_db(def: f32) -> f32 {
    if def == 1.0 {
        0.0
    } else if def <= 0.0 {
        f32::NEG_INFINITY
    } else if def >= 0.75 {
        (def - 1.0) / 0.25 * 9.0
    } else if def >= 0.5 {
        (def - 0.75) / 0.25 * 11.0 - 9.0
    } else if def >= 0.3 {
        (def - 0.5) / 0.2 * 10.0 - 20.0
    } else if def >= 0.15 {
        (def - 0.3) / 0.15 * 10.0 - 30.0
    } else if def >= 0.075 {
        (def - 0.15) / 0.075 * 10.0 - 40.0
    } else if def >= 0.025 {
        (def - 0.075) / 0.05 * 10.0 - 50.0
    } else if def >= 0.001 {
        (def - 0.025) / 0.025 * 90.0 - 60.0
    } else {
        f32::NEG_INFINITY
    }
}

/// C `iec_db_to_def` (R45): the inverse table — the pieces are **not**
/// continuous at −60/−114 (**Q-5**: `db_to_def` is not the inverse of
/// `def_to_db` below −60 dB; `41_fader_curve_iec` pins the values). Above
/// `0` dB the first piece continues (deflection > 1).
#[must_use]
pub fn iec_db_to_def(db: f32) -> f32 {
    if db == 0.0 {
        1.0
    } else if db == f32::NEG_INFINITY {
        0.0
    } else if db >= -9.0 {
        (db + 9.0) / 9.0 * 0.25 + 0.75
    } else if db >= -20.0 {
        (db + 20.0) / 11.0 * 0.25 + 0.5
    } else if db >= -30.0 {
        (db + 30.0) / 10.0 * 0.2 + 0.3
    } else if db >= -40.0 {
        (db + 40.0) / 10.0 * 0.15 + 0.15
    } else if db >= -50.0 {
        (db + 50.0) / 10.0 * 0.075 + 0.075
    } else if db >= -60.0 {
        (db + 60.0) / 10.0 * 0.05 + 0.025
    } else if db >= -114.0 {
        (db + 150.0) / 90.0 * 0.025
    } else {
        0.0
    }
}

/// C `log_def_to_db` (R45): `-(LOG_RANGE_DB + LOG_OFFSET_DB) *
/// powf((LOG_RANGE_DB + LOG_OFFSET_DB) / LOG_OFFSET_DB, -def) +
/// LOG_OFFSET_DB` — `def >= 1 → 0`, `def <= 0 → -inf`.
#[must_use]
pub fn log_def_to_db(def: f32) -> f32 {
    if def >= 1.0 {
        0.0
    } else if def <= 0.0 {
        f32::NEG_INFINITY
    } else {
        -(LOG_RANGE_DB + LOG_OFFSET_DB)
            * ((LOG_RANGE_DB + LOG_OFFSET_DB) / LOG_OFFSET_DB).powf(-def)
            + LOG_OFFSET_DB
    }
}

/// C `log_db_to_def` (R45): `db >= 0 → 1`, `db <= -96 → 0`, else
/// `(-log10f(-db + LOG_OFFSET_DB) - LOG_RANGE_VAL) / (LOG_OFFSET_VAL -
/// LOG_RANGE_VAL)`.
#[must_use]
pub fn log_db_to_def(db: f32) -> f32 {
    if db >= 0.0 {
        1.0
    } else if db <= -96.0 {
        0.0
    } else {
        (-(-db + LOG_OFFSET_DB).log10() - LOG_RANGE_VAL) / (LOG_OFFSET_VAL - LOG_RANGE_VAL)
    }
}

/// C `enum obs_fader_type` (R45): the three curve families and their
/// `[min_db, max_db]` limits. `obs_fader_create` rejects every other value
/// (the runner's `fader_null` checks `create(7) == NULL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FaderType {
    /// `OBS_FADER_CUBIC` (0).
    Cubic,
    /// `OBS_FADER_IEC` (1) — IEC 60268-18.
    Iec,
    /// `OBS_FADER_LOG` (2).
    Log,
}

impl FaderType {
    /// The curve pair (R45) — C stores the two function pointers in the
    /// fader; the port dispatches on the enum.
    #[must_use]
    pub fn def_to_db(self, def: f32) -> f32 {
        match self {
            Self::Cubic => cubic_def_to_db(def),
            Self::Iec => iec_def_to_db(def),
            Self::Log => log_def_to_db(def),
        }
    }

    /// R49 `obs_fader_db_to_def` — the curve's inverse direction.
    #[must_use]
    pub fn db_to_def(self, db: f32) -> f32 {
        match self {
            Self::Cubic => cubic_db_to_def(db),
            Self::Iec => iec_db_to_def(db),
            Self::Log => log_db_to_def(db),
        }
    }

    /// `(max_db, min_db)` (R45): cubic/IEC `[−inf, 0]`, log `[-96, 0]`.
    #[must_use]
    pub const fn limits(self) -> (f32, f32) {
        match self {
            Self::Log => (0.0, -96.0),
            Self::Cubic | Self::Iec => (0.0, f32::NEG_INFINITY),
        }
    }
}

impl TryFrom<u32> for FaderType {
    type Error = InvalidFaderType;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Cubic),
            1 => Ok(Self::Iec),
            2 => Ok(Self::Log),
            other => Err(InvalidFaderType(other)),
        }
    }
}

/// The `obs_fader_create` failure for an unknown type (C: the `default:`
/// arm → NULL).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidFaderType(pub u32);

/// A registered fader callback (C: `obs_fader_changed_t` — `(param, db)`;
/// the port's callback closes over its own param and receives the new dB).
pub type FaderCallback = Box<dyn FnMut(f32)>;

/// The fader state behind the shared cell (C: `struct obs_fader` — the
/// `mutex`-protected fields).
#[derive(Debug)]
struct FaderState {
    type_: FaderType,
    max_db: f32,
    min_db: f32,
    /// `cur_db` — a fresh fader is `0` (C: `bzalloc`, `obs_fader_create`
    /// never writes it).
    cur_db: f32,
    /// `ignore_next_signal` (R46/R48; **Q-6**).
    ignore_next_signal: bool,
    /// The attached source (C: `fader->source`).
    source: Option<SourceId>,
}

/// One callback registration (C: `struct fader_cb` in the `callback_mutex`-
/// protected `DARRAY`). The port matches removals on the param alone — C
/// erases the first entry equal to the `(function, param)` pair and the
/// conformance runner registers a single callback function, so the param is
/// the identity here.
struct FaderCallbackEntry {
    param: String,
    func: FaderCallback,
}

impl std::fmt::Debug for FaderCallbackEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FaderCallbackEntry")
            .field("param", &self.param)
            .finish_non_exhaustive()
    }
}

/// The shared fader core (C: the `obs_fader` allocation; the two
/// [`RefCell`]s are C's `mutex` + `callback_mutex`).
pub struct FaderCore {
    state: RefCell<FaderState>,
    callbacks: RefCell<Vec<FaderCallbackEntry>>,
}

impl std::fmt::Debug for FaderCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FaderCore")
            .field("state", &*self.state.borrow())
            .field("callbacks", &self.callbacks.borrow().len())
            .finish()
    }
}

/// A fader (C: `obs_fader_t *`): a handle on the shared core. Clone the
/// handle to reach the same fader from several places (the source-side
/// closures hold their own [`Rc`] clones — C: the signal handler's param).
#[derive(Clone)]
pub struct Fader {
    token: HandlerToken,
    core: Rc<FaderCore>,
}

impl std::fmt::Debug for Fader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fader").field("core", &self.core).finish()
    }
}

/// The outcome of [`Fader::set_db`] (R46): C's return value plus the volume
/// the owner must apply to the attached source (the fader does not own the
/// mixer — C calls `obs_source_set_volume` itself after releasing the lock).
#[derive(Debug, Clone, Copy)]
pub struct SetDbOutcome {
    /// C's return: `!clamped` (false when `cur_db` hit a limit).
    pub ok: bool,
    /// `db_to_mul(cur_db)` when a source was attached — the owner applies
    /// it via [`Source::set_volume`], whose `"volume"` signal the fader's
    /// own handler then swallows (**Q-6**: `ignore_next_signal` was armed
    /// before the signal).
    pub source_volume: Option<f32>,
}

impl Fader {
    /// C `obs_fader_create` (R45): an unknown type fails (the caller maps
    /// [`InvalidFaderType`] to C's NULL).
    #[must_use]
    pub fn create(type_: FaderType) -> Self {
        let (max_db, min_db) = type_.limits();
        Self {
            token: HandlerToken::new(),
            core: Rc::new(FaderCore {
                state: RefCell::new(FaderState {
                    type_,
                    max_db,
                    min_db,
                    cur_db: 0.0,
                    ignore_next_signal: false,
                    source: None,
                }),
                callbacks: RefCell::new(Vec::new()),
            }),
        }
    }

    /// `obs_fader_create` with the runner's unchecked integer (the
    /// `default:` arm → NULL).
    #[must_use]
    pub fn create_checked(raw: u32) -> Option<Self> {
        FaderType::try_from(raw).ok().map(Self::create)
    }

    /// The curve family (R45).
    #[must_use]
    pub fn fader_type(&self) -> FaderType {
        self.core.state.borrow().type_
    }

    /// The attached source (C: `fader->source`; the owner resolves it —
    /// the fader holds no registry).
    #[must_use]
    pub fn attached_source(&self) -> Option<SourceId> {
        self.core.state.borrow().source
    }

    /// R46 `obs_fader_set_db`: clamp `cur_db` to `[min_db, max_db]` (the
    /// lower clamp sets `-inf`, not `min_db` — the C writes
    /// `-INFINITY`), arm `ignore_next_signal` (**even with no source** —
    /// **Q-6**) and report the source volume to apply. The owner then calls
    /// [`Source::set_volume`] (C: `obs_source_set_volume(src, mul)` after
    /// releasing the lock); the signal fires the fader's handler, which
    /// swallows it and leaves `cur_db` as set.
    pub fn set_db(&self, db: f32) -> SetDbOutcome {
        let (clamped, source, mul) = {
            let mut s = self.core.state.borrow_mut();
            let mut clamped = false;
            s.cur_db = db;
            if s.cur_db > s.max_db {
                s.cur_db = s.max_db;
                clamped = true;
            }
            if s.cur_db < s.min_db {
                s.cur_db = f32::NEG_INFINITY;
                clamped = true;
            }
            s.ignore_next_signal = true;
            (clamped, s.source, db_to_mul(s.cur_db))
        };
        SetDbOutcome {
            ok: !clamped,
            source_volume: source.map(|_| mul),
        }
    }

    /// R46 `obs_fader_set_deflection` = `set_db(def_to_db(def))`.
    pub fn set_deflection(&self, def: f32) -> SetDbOutcome {
        let db = self.fader_type().def_to_db(def);
        self.set_db(db)
    }

    /// R46 `obs_fader_set_mul` = `set_db(mul_to_db(mul))`.
    pub fn set_mul(&self, mul: f32) -> SetDbOutcome {
        let db = mul_to_db(mul);
        self.set_db(db)
    }

    /// R46 `obs_fader_get_db` (C: `0.0` for a NULL fader — the caller maps
    /// the `Option`).
    #[must_use]
    pub fn get_db(&self) -> f32 {
        self.core.state.borrow().cur_db
    }

    /// R46 `obs_fader_get_deflection` = `db_to_def(cur_db)` of the fader's
    /// curve (R49).
    #[must_use]
    pub fn get_deflection(&self) -> f32 {
        let s = self.core.state.borrow();
        s.type_.db_to_def(s.cur_db)
    }

    /// R46 `obs_fader_get_mul` = `db_to_mul(cur_db)`.
    #[must_use]
    pub fn get_mul(&self) -> f32 {
        db_to_mul(self.get_db())
    }

    /// R49 `obs_fader_db_to_def(fader)`: the curve itself (C: the function
    /// pointer; the port: the enum dispatch).
    #[must_use]
    pub fn db_to_def(&self, db: f32) -> f32 {
        self.fader_type().db_to_def(db)
    }

    /// R47 `obs_fader_attach_source`: connect the `"volume"` (R48) and
    /// `"destroy"` handlers on the source and read the source volume
    /// (C: `obs_source_get_volume` = `user_volume`) into `cur_db`.
    ///
    /// C first detaches from `fader->source` — the **old** source. The
    /// port's [`detach`](Self::detach) can only reach the source it is
    /// handed, so attaching to a second source leaves the first source's
    /// registrations in place — but **inert**: every closure captures the
    /// id it was registered for and compares it against `state.source`,
    /// so a registration displaced by a re-attach returns without
    /// touching the fader (a volume signal on the old source no longer
    /// moves `cur_db` / fires the callbacks, and the old source's
    /// `"destroy"` no longer clobbers the new attachment).
    pub fn attach(&self, source: &mut Source, id: SourceId) {
        self.detach(source);

        let token = self.token.clone();
        let core = Rc::clone(&self.core);
        let handler: VolumeHandler = Box::new(move |vol: f32| {
            // R48 `fader_source_volume_changed`: swallow the first signal
            // after a `set_db` (**Q-6**), else track the new dB and invoke
            // the callbacks newest registration first. C updates `cur_db`
            // under the state mutex, releases it, then fires the callbacks
            // under the `callback_mutex` — the port releases the state
            // borrow first (a callback may read the fader state; re-entering
            // the callback list panics here where C would deadlock on the
            // non-recursive mutex).
            let db = {
                let mut s = core.state.borrow_mut();
                // Displaced by a re-attach to another source (C's detach
                // removed this registration from the old source; the port
                // cannot reach it here) — inert, and it must not consume
                // the `ignore_next_signal` arm either.
                if s.source != Some(id) {
                    return vol;
                }
                if s.ignore_next_signal {
                    s.ignore_next_signal = false;
                    return vol;
                }
                s.cur_db = mul_to_db(vol);
                s.cur_db
            };
            let mut cbs = core.callbacks.borrow_mut();
            for entry in cbs.iter_mut().rev() {
                (entry.func)(db);
            }
            vol
        });
        source
            .volume_handlers
            .push(VolumeHandlerSlot { token, handler });

        let token = self.token.clone();
        let core = Rc::clone(&self.core);
        source.destroy_handlers.push(DestroyHandlerSlot {
            token,
            handler: Box::new(move || {
                // C: `fader_source_destroyed` → `obs_fader_detach_source` —
                // the fader forgets the (dying) source; the source drops the
                // rest of the connections in [`Source::destroy`]. A
                // registration displaced by a re-attach to another source
                // is inert — the dying old source must not clobber the new
                // attachment.
                let mut s = core.state.borrow_mut();
                if s.source == Some(id) {
                    s.source = None;
                }
            }),
        });

        let vol = source.user_volume;
        let mut s = self.core.state.borrow_mut();
        s.source = Some(id);
        s.cur_db = mul_to_db(vol);
    }

    /// R47 `obs_fader_detach_source` (idempotent): drop this fader's
    /// `"volume"` / `"destroy"` connections from the source and forget it.
    /// The owner resolves the attached source (C: the fader remembers the
    /// pointer; the port holds a [`SourceId`] the owner maps).
    pub fn detach(&self, source: &mut Source) {
        source
            .volume_handlers
            .retain(|slot| !slot.token.eq(&self.token));
        source
            .destroy_handlers
            .retain(|slot| !slot.token.eq(&self.token));
        self.core.state.borrow_mut().source = None;
    }

    /// C `obs_fader_add_callback`: push the registration (the param
    /// identifies it for [`Self::remove_callback`]).
    pub fn add_callback(&self, param: impl Into<String>, func: FaderCallback) {
        self.core.callbacks.borrow_mut().push(FaderCallbackEntry {
            param: param.into(),
            func,
        });
    }

    /// C `obs_fader_remove_callback`: erase the **first** entry whose param
    /// equals (C: `da_erase_item` on the `(function, param)` pair — the
    /// runner registers one function, so the param is the identity).
    pub fn remove_callback(&self, param: &str) {
        let mut cbs = self.core.callbacks.borrow_mut();
        if let Some(i) = cbs.iter().position(|e| e.param == param) {
            cbs.remove(i);
        }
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
    use crate::source::SourceKind;

    fn src() -> Source {
        Source::new("a", SourceKind::Input)
    }

    /// Pin the committed C vector values (`40_fader_curve_cubic`,
    /// `41_fader_curve_iec`, `42_fader_curve_log`) — the dense 1001-point
    /// sweeps live in `46_fader_curve_1001`.
    #[test]
    fn curves_match_the_c_vectors() {
        // cubic: def → db
        assert_eq!(cubic_def_to_db(0.0), f32::NEG_INFINITY);
        assert_eq!(cubic_def_to_db(0.001), -180.0);
        assert_eq!(cubic_def_to_db(0.5), -18.0618);
        assert_eq!(cubic_def_to_db(1.0), 0.0);
        assert_eq!(cubic_def_to_db(1.5), 10.5654755);
        assert_eq!(cubic_def_to_db(-1.0), f32::NEG_INFINITY);
        // cubic: db → def
        assert_eq!(cubic_db_to_def(0.0), 1.0);
        assert_eq!(cubic_db_to_def(-6.0), 0.794328213);
        assert_eq!(cubic_db_to_def(-200.0), 0.000464158889);
        assert_eq!(cubic_db_to_def(6.0), 1.25892544);
        assert_eq!(cubic_db_to_def(f32::NEG_INFINITY), 0.0);

        // IEC: the segment table + boundaries (Q-5 territory below −60).
        assert_eq!(iec_def_to_db(0.0005), f32::NEG_INFINITY);
        assert_eq!(iec_def_to_db(0.001), -146.399994);
        assert_eq!(iec_def_to_db(0.025), -60.0);
        assert_eq!(iec_def_to_db(0.075), -50.0);
        assert_eq!(iec_def_to_db(0.15), -40.0);
        assert_eq!(iec_def_to_db(0.3), -30.0);
        assert_eq!(iec_def_to_db(0.5), -20.0);
        assert_eq!(iec_def_to_db(0.75), -9.0);
        assert_eq!(iec_def_to_db(1.0), 0.0);
        assert_eq!(iec_def_to_db(2.0), 36.0);
        assert_eq!(iec_db_to_def(-9.0), 0.75);
        assert_eq!(iec_db_to_def(-60.0), 0.0250000004);
        assert_eq!(iec_db_to_def(-80.0), 0.0194444451);
        assert_eq!(iec_db_to_def(-114.0), 0.0100000007);
        assert_eq!(iec_db_to_def(-114.5), 0.0);
        assert_eq!(iec_db_to_def(6.0), 1.16666663);
        assert_eq!(iec_db_to_def(f32::NEG_INFINITY), 0.0);

        // log: the constants + the −96 floor.
        assert_eq!(log_def_to_db(0.0), f32::NEG_INFINITY);
        assert_eq!(log_def_to_db(0.001), -95.7114258);
        assert_eq!(log_def_to_db(0.5), -18.7386341);
        assert_eq!(log_def_to_db(1.0), 0.0);
        assert_eq!(log_def_to_db(1.5), 0.0);
        assert_eq!(log_db_to_def(-95.0), 0.00347750983);
        assert_eq!(log_db_to_def(-96.0), 0.0);
        assert_eq!(log_db_to_def(3.0), 1.0);
    }

    /// **Q-5**: the IEC `db_to_def` is not the inverse of `def_to_db`
    /// below −60 dB — a deflection below `0.001` maps to −inf and back to
    /// `0`, and any dB below −114 maps to `0` and back to −inf.
    #[test]
    fn iec_db_to_def_is_not_the_inverse_below_minus_60() {
        let db = iec_def_to_db(0.0005);
        assert_eq!(db, f32::NEG_INFINITY);
        assert_ne!(iec_db_to_def(db), 0.0005); // 0.0 ≠ 0.0005
        let def = iec_db_to_def(-150.0);
        assert_eq!(def, 0.0);
        assert_eq!(iec_def_to_db(def), f32::NEG_INFINITY); // ≠ −150
        // Above −60 the round trips hold (the pieces are continuous there).
        for def in [0.025f32, 0.1, 0.5, 0.9] {
            let db = iec_def_to_db(def);
            assert!((iec_db_to_def(db) - def).abs() < 1e-6, "def {def}");
        }
    }

    /// R46: the clamping (the lower clamp writes −inf, the return is
    /// `!clamped`) and the getters (`43_fader_state`).
    #[test]
    fn set_db_clamps_and_reports() {
        let cubic = Fader::create(FaderType::Cubic);
        assert!(cubic.set_db(-6.0).ok);
        assert_eq!(cubic.get_db(), -6.0);
        assert!(!cubic.set_db(3.0).ok); // above max_db 0
        assert_eq!(cubic.get_db(), 0.0);
        assert!(cubic.set_db(f32::NEG_INFINITY).ok);
        assert_eq!(cubic.get_db(), f32::NEG_INFINITY);
        assert_eq!(cubic.get_deflection(), 0.0);
        assert_eq!(cubic.get_mul(), 0.0);

        let log = Fader::create(FaderType::Log);
        assert!(!log.set_db(-100.0).ok); // below min_db −96
        assert_eq!(log.get_db(), f32::NEG_INFINITY);
        assert!(log.set_db(-96.0).ok);
        assert_eq!(log.get_db(), -96.0);
        assert_eq!(log.get_mul(), 1.58489256e-05);
    }

    /// R46/R47/R48 + **Q-6** on the fake source: `attach` reads
    /// `user_volume`; `set_db` drives the source (the owner applies the
    /// returned volume) and the source's own `"volume"` signal is swallowed
    /// by the fader; an external change updates `cur_db` and fires the
    /// callbacks newest first; `remove_callback` erases the first match.
    #[test]
    fn attach_set_source_volume_and_callbacks() {
        let mut source = src();
        source.user_volume = 0.5;
        let fader = Fader::create(FaderType::Cubic);
        fader.attach(&mut source, 0);
        assert_eq!(fader.get_db(), -6.02060032); // mul_to_db(0.5)
        assert_eq!(fader.attached_source(), Some(0));

        let seen = Rc::new(RefCell::new(Vec::new()));
        for tag in ["one", "two"] {
            let seen = Rc::clone(&seen);
            fader.add_callback(
                tag,
                Box::new(move |db| seen.borrow_mut().push((tag.to_owned(), db))),
            );
        }

        // set_db → the owner applies the volume; the fader's own handler
        // swallows it (Q-6) → no callback, cur_db as set.
        let outcome = fader.set_db(-12.0);
        assert!(outcome.ok);
        source.set_volume(outcome.source_volume.expect("attached"), 0);
        assert_eq!(source.user_volume, 0.251188636);
        assert!(seen.borrow().is_empty());
        assert_eq!(fader.get_db(), -12.0);

        // An external change fires both callbacks, newest first.
        source.set_volume(0.25, 0);
        let log: Vec<(String, f32)> = seen.borrow().clone();
        assert_eq!(
            log,
            vec![
                ("two".to_owned(), -12.0412006),
                ("one".to_owned(), -12.0412006)
            ]
        );
        assert_eq!(fader.get_db(), -12.0412006);

        // remove erases the first matching param.
        fader.remove_callback("one");
        seen.borrow_mut().clear();
        source.set_volume(0.125, 0);
        assert_eq!(seen.borrow().len(), 1);
        assert_eq!(seen.borrow()[0].0, "two");
        assert_eq!(fader.get_db(), -18.0618);

        // detach stops the signal.
        fader.detach(&mut source);
        assert_eq!(fader.attached_source(), None);
        source.set_volume(1.0, 0);
        assert_eq!(fader.get_db(), -18.0618);
    }

    /// **Q-6** verbatim (the `45_fader_ignore_quirk` shape): `set_db` arms
    /// `ignore_next_signal` with **no source attached**; a later `attach`
    /// keeps the arm, so the first external volume change after the attach
    /// is swallowed (the fader keeps its old dB, no callback).
    #[test]
    fn set_db_arms_ignore_even_without_source() {
        let mut source = src();
        let fader = Fader::create(FaderType::Cubic);
        let seen = Rc::new(RefCell::new(0u32));
        {
            let seen = Rc::clone(&seen);
            fader.add_callback("cb", Box::new(move |_db| *seen.borrow_mut() += 1));
        }
        assert!(fader.set_db(-6.0).ok); // no source → nothing to apply
        fader.attach(&mut source, 0); // attach reads user_volume 1.0
        assert_eq!(fader.get_db(), 0.0);
        source.set_volume(0.25, 0); // swallowed (Q-6)
        assert_eq!(fader.get_db(), 0.0);
        assert_eq!(*seen.borrow(), 0);
        source.set_volume(0.25, 0); // the second one lands
        assert_eq!(fader.get_db(), -12.0412006);
        assert_eq!(*seen.borrow(), 1);
    }

    /// Q-3 (the `45_fader_ignore_quirk` `sig_halve`): a handler connected
    /// *after* the fader rewrites the calldata — the fader sees the value
    /// at its position in the connection order, `user_volume` takes the
    /// rewritten one, the queued action keeps the original.
    #[test]
    fn volume_handler_order_and_calldata_rewrite() {
        let mut source = src();
        let fader = Fader::create(FaderType::Cubic);
        fader.attach(&mut source, 0);
        // The runner's `sig_halve`: a later-connected handler halves the
        // calldata volume.
        source
            .volume_handlers
            .push(VolumeHandlerSlot::anonymous(Box::new(|v| v * 0.5)));
        source.set_volume(0.8, 0);
        assert_eq!(fader.get_db(), -1.93820012); // mul_to_db(0.8) — pre-halve
        assert_eq!(source.user_volume, 0.4); // the rewritten value
        assert_eq!(source.audio_actions.back().expect("action").vol(), 0.8); // Q-3
    }

    /// R47: the `"destroy"` signal detaches the fader (the source drops the
    /// connections in [`Source::destroy`]).
    #[test]
    fn source_destroy_detaches() {
        let mut source = src();
        let fader = Fader::create(FaderType::Cubic);
        fader.attach(&mut source, 0);
        source.destroy();
        assert_eq!(fader.attached_source(), None);
        assert!(source.volume_handlers.is_empty());
        assert!(source.destroy_handlers.is_empty());
    }

    /// P2-14 fix round: re-attaching the fader to a *different* source
    /// leaves the old source's registrations in place (the port's `detach`
    /// can only reach the source it is handed; C's `obs_fader_detach_source`
    /// reads `fader->source` — the old one), but a displaced registration
    /// is inert: the old source's volume signal neither moves `cur_db` nor
    /// fires the callbacks nor swallows `set_db`'s ignore arm, and
    /// destroying the old source does not clobber the new attachment.
    /// (No committed vector re-attaches — latent edge.)
    #[test]
    fn cross_source_reattach_displaces_old_registrations() {
        let mut a = src();
        let mut b = src();
        a.user_volume = 0.5;
        b.user_volume = 0.25;
        let fader = Fader::create(FaderType::Cubic);
        fader.attach(&mut a, 0);
        assert_eq!(fader.get_db(), -6.02060032); // mul_to_db(0.5)
        fader.attach(&mut b, 1); // re-attach to a different source
        assert_eq!(fader.attached_source(), Some(1));
        assert_eq!(fader.get_db(), -12.0412006); // mul_to_db(0.25)

        let seen = Rc::new(RefCell::new(0u32));
        {
            let seen = Rc::clone(&seen);
            fader.add_callback("cb", Box::new(move |_db| *seen.borrow_mut() += 1));
        }

        // The old source's signal is inert: no cur_db move, no callback.
        a.set_volume(0.125, 0);
        assert_eq!(fader.get_db(), -12.0412006);
        assert_eq!(*seen.borrow(), 0);

        // The old signal must not swallow `set_db`'s ignore arm either
        // (Q-6 stays with the *current* source).
        fader.set_db(-6.0);
        a.set_volume(0.0625, 0);
        assert_eq!(fader.get_db(), -6.0); // the arm is still set
        assert_eq!(*seen.borrow(), 0);
        b.set_volume(0.5, 0); // the current source swallows it (Q-6)
        assert_eq!(fader.get_db(), -6.0);
        assert_eq!(*seen.borrow(), 0);

        // Destroying the old source does not clobber the new attachment.
        a.destroy();
        assert_eq!(fader.attached_source(), Some(1));

        // The current source is still live.
        b.set_volume(0.25, 0);
        assert_eq!(fader.get_db(), -12.0412006);
        assert_eq!(*seen.borrow(), 1);
        b.destroy();
        assert_eq!(fader.attached_source(), None);
    }

    /// R49: `db_to_def` exposes the fader's curve.
    #[test]
    fn db_to_def_curve_access() {
        let iec = Fader::create(FaderType::Iec);
        assert_eq!(iec.db_to_def(-30.0), 0.300000012);
        let log = Fader::create(FaderType::Log);
        assert_eq!(log.db_to_def(-60.0), 0.153648213);
    }

    /// `create_checked` rejects the unknown type (C: `create(7) == NULL`).
    #[test]
    fn unknown_type_rejected() {
        assert!(Fader::create_checked(7).is_none());
        assert!(Fader::create_checked(0).is_some());
    }
}
