//! P2-08.4: loom model-check of the audio-io input-list lock discipline
//! (`crates/obs-media-io/src/audio_output.rs`, `Inner::deliver` /
//! `AudioOutput::connect` / `AudioOutput::disconnect`).
//!
//! **Why a test double (documented deviation, the `signal_loom.rs`
//! precedent):** loom models `std::sync`/`loom` primitives by intercepting
//! their operations; the production module's `std::sync::Mutex` is
//! invisible to loom, so running the production `AudioOutput` under
//! `loom::model` would model none of its locks. This file is the same
//! shape P1-22.3 used for the signal handler: a model that mirrors the
//! production **lock structure** — the same lock, the same
//! acquire/release points, the same lock order — with `loom::Mutex`, and
//! the real-thread behaviour is covered by the deterministic
//! `FakeClock`-driven unit tests in `src/audio_output.rs` (including the
//! `audio_reentrancy` vector order 3,3,2).
//!
//! The mirrored structure (production lock points, in order):
//!
//! - `deliver` (the tick path, one mix): `inputs` lock → read the input
//!   count → **release** → per index, descending: `inputs` lock →
//!   snapshot the input at the cursor (`get(i)`; `None` when the index
//!   has shifted out of the list — skipped, the port's defined behaviour
//!   where C reads a stale array slot) → **release** → the output
//!   callback runs **outside** the lock (the module docs' deviation, the
//!   pattern spec S-044 §9 recommends: "copy the function pointer and
//!   parameter, release the borrow, call, re-borrow and re-check the
//!   length"). The model's "callback" records the param.
//! - `connect` / `disconnect`: `inputs` lock → mutate (append / remove
//!   the first `(callback, param)` match, order preserved) → release.
//!   The model uses the param as the identity stand-in; the duplicate
//!   `(callback, param)` rejection (R74) is orthogonal to the
//!   concurrency contract and unit-tested.
//! - The production also takes `inputs` for the tick's mask scan and the
//!   clamp's active-mix check (read-only scans) and a second `mixes`
//!   lock for the buffer zeroing / plane-pointer extraction — the two
//!   locks are **never held at the same time** in the production (each
//!   section takes its lock, releases, then the next takes its own), so
//!   there is no lock-order edge to model; the read-only scans cannot
//!   corrupt the list the model checks below.
//!
//! What loom checks over **every interleaving** of the two threads (the
//! delivery pass and a concurrent mutator):
//!
//! 1. **No deadlock** — the model panics if an interleaving deadlocks
//!    (the delivery loop never holds `inputs` across its "callbacks",
//!    and neither mutator path nests locks).
//! 2. **No lost input** — an input present when the pass reads the
//!    count and never removed during the pass is delivered **at least
//!    once**. (Sketch: the cursor takes every index value `count-1 … 0`,
//!    one per iteration; a surviving element's index can only decrease,
//!    and only via a removal at or below it; each such removal lowers
//!    the count too, and removals are finite, so the cursor eventually
//!    reads the element's index. This is the cross-thread counterpart of
//!    Q-2's "the running input is called again" — an element may be read
//!    several times, never zero times.) The models connect every input
//!    **before** spawning the threads, so "present at pass start" holds;
//!    inputs *appended* during a pass are deliberately outside this
//!    invariant (production delivers them from a later tick — the second
//!    model below checks exactly that).
//! 3. **List integrity** — after the pass and the mutator settle, the
//!    list is exactly the connected set minus the removed set, in
//!    registration order; no out-of-bounds snapshot (the `get`-or-skip
//!    discipline) and no duplicate delivery record of an unknown param.
//!
//! The deterministic single-threaded vector expectations (the
//! `audio_reentrancy` order 3,3,2, the delivery order last→first, the
//! self-removal safety) live in the `src/audio_output.rs` unit tests,
//! which drive the **production** code through the `FakeClock` seam.

use std::sync::Arc as StdArc;
use std::sync::atomic::{AtomicUsize, Ordering as StdOrdering};

use loom::sync::Mutex;
use loom::sync::MutexGuard;
use loom::thread;

/// loom's `Mutex::lock` returns a `Result` (poisoning is not modeled — a
/// panicking thread inside the model fails the whole run anyway); the
/// model unwraps it at every acquire point (the `signal_loom.rs`
/// pattern).
fn lk<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The model: the production `Inner`'s input-list lock (one lock guards
/// all 6 mixes in production; the model exercises a single mix — the
/// per-mix list discipline is identical) and the delivery records.
struct Model {
    /// The production `inputs` mutex guarding one mix's input list. The
    /// entries are the callback params — the identity stand-in for
    /// `(callback, param)`.
    inputs: Mutex<Vec<usize>>,
    /// The output-callback invocations, in order (production: the
    /// callbacks themselves; the model records each callback's param).
    deliveries: Mutex<Vec<usize>>,
}

impl Model {
    /// `AudioOutput::connect` on an empty-ish list: the lock, the
    /// duplicate check, the append.
    fn connect(&self, param: usize) {
        let mut inputs = lk(&self.inputs);
        if !inputs.contains(&param) {
            inputs.push(param);
        }
    }

    /// `AudioOutput::disconnect`: the lock, the first-match removal
    /// (order of the rest preserved), the release.
    fn disconnect(&self, param: usize) {
        let mut inputs = lk(&self.inputs);
        if let Some(idx) = inputs.iter().position(|&p| p == param) {
            inputs.remove(idx);
        }
    }

    /// `Inner::deliver` for one mix — the production tick path's shape:
    /// the count under the lock, then per descending index the
    /// snapshot-under-lock / callback-outside-lock pair, skipping an
    /// index that has shifted out of the list.
    fn deliver_pass(&self) {
        let count = lk(&self.inputs).len();
        let mut i = count;
        while i > 0 {
            i -= 1;
            let snapshot = lk(&self.inputs).get(i).copied();
            let Some(param) = snapshot else {
                // The index shifted out of the list (a removal at or
                // below the cursor): skip — the production's defined
                // behaviour where C reads a stale array slot.
                continue;
            };
            // The callback runs outside the input lock (production).
            lk(&self.deliveries).push(param);
        }
    }
}

/// W9 pattern (the `signal_loom.rs` precedent): the loom models run
/// sequentially (each `loom::model` call drives its own scheduler; the
/// std mutex keeps the models apart from each other).
static MODEL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Run one loom model; returns the number of permutations explored.
/// A deadlock (or a failed assertion) panics inside `loom::model`.
fn run(name: &str, f: impl Fn() + Send + Sync + 'static) -> usize {
    let _g = MODEL_LOCK.lock().unwrap();
    let perms = StdArc::new(AtomicUsize::new(0));
    let count = StdArc::clone(&perms);
    loom::model(move || {
        count.fetch_add(1, StdOrdering::SeqCst);
        f();
    });
    let n = perms.load(StdOrdering::SeqCst);
    eprintln!("loom {name}: explored {n} permutations, no deadlock");
    n
}

/// **P2-08.4 Done-when (cross-thread half):** disconnect inputs from
/// another thread while a delivery pass runs. Over every interleaving:
/// no deadlock, no lost input (both survivors delivered at least once),
/// and the final list is exactly the survivors in registration order.
#[test]
#[cfg_attr(miri, ignore)] // loom calls the foreign fn `getrlimit` (thread-pool sizing), which Miri cannot execute; the model is verified by plain `cargo test`
fn loom_no_input_lost_during_concurrent_disconnects() {
    let n = run("disconnects-during-delivery", || {
        let m = loom::sync::Arc::new(Model {
            inputs: Mutex::new(vec![1, 2, 3, 4]),
            deliveries: Mutex::new(Vec::new()),
        });
        // The mutator: removes 2 and 4, racing the pass below.
        let remover = loom::sync::Arc::clone(&m);
        let th = thread::spawn(move || {
            remover.disconnect(2);
            remover.disconnect(4);
        });
        // The tick path: one delivery pass (mix 0).
        m.deliver_pass();
        th.join().unwrap();

        // Compute under the lock, assert after (a failing assert must not
        // panic while holding a model lock).
        let list = lk(&m.inputs).clone();
        let deliveries = lk(&m.deliveries).clone();

        // List integrity: the survivors, registration order.
        assert_eq!(
            list,
            vec![1, 3],
            "the removals took effect, order preserved"
        );

        // No lost input: 1 and 3 were present at the pass's count read
        // (connected before the threads started) and never removed —
        // each must have been delivered at least once (the module's
        // Q-2 counterpart: a survivor may be delivered several times,
        // never zero).
        assert!(
            deliveries.iter().filter(|&&p| p == 1).count() >= 1,
            "input 1 survived and was delivered: {deliveries:?}"
        );
        assert!(
            deliveries.iter().filter(|&&p| p == 3).count() >= 1,
            "input 3 survived and was delivered: {deliveries:?}"
        );

        // Only connected params are ever delivered (no stale-slot
        // callback — the get-or-skip discipline).
        assert!(
            deliveries.iter().all(|&p| (1..=4).contains(&p)),
            "unknown param delivered: {deliveries:?}"
        );
    });
    assert!(n > 1, "the model explored more than one interleaving");
}

/// The related case: a **connect** from another thread while a delivery
/// pass runs. The appended input must never corrupt the pass (the
/// cursor's indices stay in bounds — the get-or-skip discipline), and it
/// is delivered by the **next** pass (production semantics: an input
/// connected during a tick is delivered from a later tick — the list is
/// re-read per tick).
#[test]
#[cfg_attr(miri, ignore)] // loom calls the foreign fn `getrlimit` (thread-pool sizing), which Miri cannot execute; the model is verified by plain `cargo test`
fn loom_connect_during_delivery_then_next_pass() {
    let n = run("connect-during-delivery", || {
        let m = loom::sync::Arc::new(Model {
            inputs: Mutex::new(vec![1, 2]),
            deliveries: Mutex::new(Vec::new()),
        });
        // The mutator: appends 3, racing the first pass below.
        let connector = loom::sync::Arc::clone(&m);
        let th = thread::spawn(move || connector.connect(3));
        // Pass 1: 3 may or may not be in the list for parts of it.
        m.deliver_pass();
        th.join().unwrap();
        // Pass 2: 3 is present for the whole pass — the no-lost-input
        // invariant applies to it deterministically from here on.
        m.deliver_pass();

        let list = lk(&m.inputs).clone();
        let deliveries = lk(&m.deliveries).clone();

        // List integrity: appended at the end, order preserved.
        assert_eq!(list, vec![1, 2, 3]);
        // The connect survived into a later pass.
        assert!(
            deliveries.iter().filter(|&&p| p == 3).count() >= 1,
            "input 3 delivered by a later pass: {deliveries:?}"
        );
        assert!(
            deliveries.iter().all(|&p| (1..=3).contains(&p)),
            "unknown param delivered: {deliveries:?}"
        );
    });
    assert!(n > 1, "the model explored more than one interleaving");
}
