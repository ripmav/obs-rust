//! P2-09: loom model-check of the video-io input-list lock discipline
//! (`crates/obs-media-io/src/video_output.rs`, `cur_frame` phase 2 +
//! `VideoOutput::connect2` / `disconnect2`).
//!
//! **Why a test double (documented deviation, the `signal_loom.rs` /
//! P2-08 `audio_output_loom.rs` precedent):** loom models `std::sync`/`loom`
//! primitives by intercepting their operations; the production module's
//! `std::sync::Mutex` is invisible to loom, so running the production
//! `VideoOutput` under `loom::model` would model none of its locks. This
//! file is the same shape: a model that mirrors the production **lock
//! structure** — the same lock, the same acquire/release points, the same
//! lock order — with `loom::Mutex`, and the real-thread behaviour is
//! covered by the deterministic `wait_for_wakes`-driven unit tests in
//! `src/video_output.rs` (including the `video_reentrancy` Q-1 order) and
//! `tests/video_output_thread.rs`.
//!
//! The mirrored structure (production lock points, in order):
//!
//! - `cur_frame` phase 2 (the delivery pass): per index `i`, ascending:
//!   `inputs` lock → **re-read the list length** (Q-1: the length is
//!   re-read after every callback) → read the input at the cursor →
//!   advance its divisor counter (post-increment, reset at the divisor —
//!   R21) → if the pre-increment value was non-zero, `i += 1` and continue
//!   **holding the lock** (no scaling, no callback) → else snapshot the
//!   input (`Arc` clone in production; the param here) → **release** →
//!   the callback runs **outside** the lock (the module docs' Q-1 pattern:
//!   re-borrow and re-check the length — a callback that removes an input
//!   shifts the list and the next index re-read skips the input that moved
//!   into the vacated slot) → `i += 1`.
//! - `connect2` / `disconnect2`: `inputs` lock → mutate (append / remove
//!   the first identity match, order preserved) → release. The model uses
//!   the param as the identity stand-in; the duplicate-`(callback, param)`
//!   rejection (R32) is orthogonal to the concurrency contract and
//!   unit-tested.
//! - The production also takes the `data` lock for the pass's two short
//!   ring sections and the `stop`/counter atomics — neither interacts with
//!   the input list, so there is no lock-order edge to model here (the
//!   two locks are never held at the same time in production).
//!
//! What loom checks over **every interleaving** of the pass and the
//! mutator thread:
//!
//! 1. **No deadlock** — the pass never holds `inputs` across its
//!    "callbacks", and neither mutator path nests locks.
//! 2. **List integrity** — after the pass and the mutator settle, the
//!    list is exactly the connected set minus the removed set plus the
//!    appended set, in registration order; no out-of-bounds cursor read
//!    (the re-read-length discipline) and no delivery of an input that
//!    was never connected.
//! 3. **No duplicate delivery within one pass** — the cursor advances
//!    monotonically while element indices only ever decrease (removals
//!    shift down), so an element is read at most once per pass.
//!
//! What loom does **not** check (and why that is sound): whether a
//! *removed* input is delivered — Q-1 makes that genuinely interleaving-
//! dependent (an input removed mid-pass may already have been snapshotted,
//! and an input shifted into a passed-over index is skipped); the
//! single-threaded Q-1 order is pinned by the production unit tests
//! (`reentrant_disconnect_skips_shifted_input`, the `video_reentrancy`
//! vector).

use std::sync::Arc as StdArc;

use loom::sync::Mutex;
use loom::sync::atomic::{AtomicUsize, Ordering as LoomOrdering};
use loom::thread;

/// The model's input: param (the identity stand-in), divisor and the
/// post-incremented divisor counter (R21).
#[derive(Clone, Debug)]
struct ModelInput {
    param: usize,
    divisor: u32,
    counter: usize,
}

/// The model's shared state: the input list (the production `input_mutex`)
/// and the delivery log the "callback" appends to (the production test
/// log — written **outside** the input lock, like production).
struct Model {
    inputs: Mutex<Vec<ModelInput>>,
    delivered: Mutex<Vec<usize>>,
    /// Set when the mutator's removals/appends are done (the pass may
    /// still be running; the joins order the checks).
    mutator_done: AtomicUsize,
}

impl Model {
    /// The production `cur_frame` phase 2 (R21): the ascending pass with
    /// the re-read length and the counter advance under the lock; the
    /// "callback" records outside it.
    fn pass(&self) {
        let mut i = 0usize;
        loop {
            let run: Option<usize> = {
                // ONE acquisition per iteration (the production shape:
                // bounds check + counter advance + snapshot under the same
                // guard, release before the callback).
                let mut inputs = self.inputs.lock().expect("inputs mutex");
                // Q-1: the list length is re-read after every callback.
                if i >= inputs.len() {
                    break;
                }
                let input = &mut inputs[i];
                // R21: post-increment the divisor counter; reset at the
                // divisor; a non-zero pre-increment value skips this
                // input's callback for this pass (the counter advanced).
                let skip = input.counter;
                let next = skip + 1;
                input.counter = if next == input.divisor as usize {
                    0
                } else {
                    next
                };
                if skip != 0 {
                    i += 1;
                    continue;
                }
                Some(input.param)
            };
            let Some(param) = run else {
                continue;
            };
            // The callback runs outside the lock (the production Q-1
            // pattern): it records the delivery.
            self.delivered.lock().expect("delivered mutex").push(param);
            i += 1;
        }
    }
}

/// The production `disconnect2` shape: remove the first identity match,
/// order preserved.
fn model_disconnect(model: &Model, param: usize) {
    let mut inputs = model.inputs.lock().expect("inputs mutex");
    if let Some(idx) = inputs.iter().position(|input| input.param == param) {
        inputs.remove(idx);
    }
}

/// The production `connect2` shape: append, order preserved.
fn model_connect(model: &Model, param: usize, divisor: u32) {
    let mut inputs = model.inputs.lock().expect("inputs mutex");
    inputs.push(ModelInput {
        param,
        divisor,
        counter: 0,
    });
}

#[test]
fn input_list_discipline() {
    loom::model(|| {
        let model = StdArc::new(Model {
            inputs: Mutex::new(vec![
                ModelInput {
                    param: 1,
                    divisor: 1,
                    counter: 0,
                },
                ModelInput {
                    param: 2,
                    divisor: 2,
                    counter: 0,
                },
                ModelInput {
                    param: 3,
                    divisor: 1,
                    counter: 0,
                },
            ]),
            delivered: Mutex::new(Vec::new()),
            mutator_done: AtomicUsize::new(0),
        });

        // The mutator: remove input 2, append input 4 (the production
        // allows connect/disconnect from any thread; the pass re-reads the
        // list at every index).
        let mutator_model = StdArc::clone(&model);
        let mutator = thread::spawn(move || {
            model_disconnect(&mutator_model, 2);
            model_connect(&mutator_model, 4, 1);
            mutator_model.mutator_done.store(1, LoomOrdering::SeqCst);
        });

        // The delivery pass (one frame, one pass — the multi-pass loop of
        // R22 re-runs `pass()` and adds nothing new to the lock structure).
        let pass_model = StdArc::clone(&model);
        let pass = thread::spawn(move || pass_model.pass());

        pass.join().expect("pass thread");
        mutator.join().expect("mutator thread");

        // Invariant 2: list integrity — initial \ removed + appended,
        // order preserved.
        let final_params: Vec<usize> = model
            .inputs
            .lock()
            .expect("inputs mutex")
            .iter()
            .map(|input| input.param)
            .collect();
        assert_eq!(final_params, vec![1, 3, 4]);

        // Invariant 2 (cont.): no delivery of an unknown input.
        let delivered = model.delivered.lock().expect("delivered mutex");
        for param in delivered.iter() {
            assert!(
                matches!(param, 1..=4),
                "delivered an input that was never connected: {param}"
            );
        }

        // Invariant 3: no duplicate delivery within one pass (the cursor
        // is monotonic; element indices only decrease).
        let mut seen = std::collections::HashSet::new();
        for param in delivered.iter() {
            assert!(seen.insert(*param), "duplicate delivery of param {param}");
        }
    });
}

/// The Q-1 cross-thread shape: the pass is mid-flight when the mutator
/// removes an input **at or below** the running cursor — the shifted
/// input is skipped for this pass (its divisor counter not advanced), the
/// input that moved into the vacated index is read. The model checks the
/// discipline holds (no OOB, no duplicate, list integrity) for every
/// interleaving; the exact single-threaded order is pinned by the
/// production unit tests.
#[test]
fn q1_removal_during_pass() {
    loom::model(|| {
        let model = StdArc::new(Model {
            inputs: Mutex::new(vec![
                ModelInput {
                    param: 1,
                    divisor: 1,
                    counter: 0,
                },
                ModelInput {
                    param: 2,
                    divisor: 1,
                    counter: 0,
                },
                ModelInput {
                    param: 3,
                    divisor: 1,
                    counter: 0,
                },
            ]),
            delivered: Mutex::new(Vec::new()),
            mutator_done: AtomicUsize::new(0),
        });

        // The mutator removes input 1 (the production's `disconnect_self`
        // hook shape: an earlier-in-list removal while the pass runs).
        let mutator_model = StdArc::clone(&model);
        let mutator = thread::spawn(move || {
            model_disconnect(&mutator_model, 1);
            mutator_model.mutator_done.store(1, LoomOrdering::SeqCst);
        });

        let pass_model = StdArc::clone(&model);
        let pass = thread::spawn(move || pass_model.pass());

        pass.join().expect("pass thread");
        mutator.join().expect("mutator thread");

        // List integrity: input 1 gone, 2/3 preserved in order.
        let final_params: Vec<usize> = model
            .inputs
            .lock()
            .expect("inputs mutex")
            .iter()
            .map(|input| input.param)
            .collect();
        assert_eq!(final_params, vec![2, 3]);

        let delivered = model.delivered.lock().expect("delivered mutex");
        for param in delivered.iter() {
            assert!(matches!(param, 1..=3));
        }
        let mut seen = std::collections::HashSet::new();
        for param in delivered.iter() {
            assert!(seen.insert(*param), "duplicate delivery of param {param}");
        }
    });
}
