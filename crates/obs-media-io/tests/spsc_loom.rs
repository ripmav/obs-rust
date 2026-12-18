//! P2-11.3: loom model-check of the SPSC ring's push/pop interleavings
//! (`crates/obs-media-io/src/spsc.rs`, `SpscRing::try_push` / `try_pop`).
//!
//! **Why a test double (the P2-08 `audio_output_loom.rs` / P2-09
//! `video_output_loom.rs` precedent):** those files modelled a production
//! structure because loom cannot see `std::sync`. Here the production
//! ring is built on `std::sync::atomic`, which loom also does *not*
//! intercept — so an exhaustive-interleaving proof needs a model whose
//! indices are `loom` atomics. `ModelRing` below mirrors the production
//! index discipline exactly — same full/empty checks, same
//! `Relaxed`/`Acquire`/`Release` ordering chain, same slot-take mechanics
//! — with loom atomics and loom `UnsafeCell` slots (the wait predicate
//! is blocking scaffolding, `Relaxed`-only — see below), and loom
//! explores **every** interleaving.
//!
//! **The split that makes the model-check non-vacuous:** there is no
//! critical section at all — every `head`/`tail` load/store and every
//! slot access happens lock-free, exactly as in the production `try_*`
//! (which holds no lock at all); the `not_full`/`not_empty` loom
//! `Notify` pairs exist SOLELY for the blocking wait (the P2-11.2
//! wake-up shape). The two mock threads therefore access the loom
//! atomics truly concurrently, loom explores every interleaving of those
//! accesses, and the `Acquire`/`Release` chain is exercised — weakening
//! one of them (e.g. the cross-index `Acquire` to `Relaxed`) changes what
//! loom sees. The slots are loom `cell::UnsafeCell`s, whose accesses loom
//! tracks: a slot touched by both threads in an overlapping,
//! unsynchronised way fails the model rather than passing silently.
//!
//! **Why `Notify` and not `Mutex`+condvar for the wait (measured, not
//! guessed):** the blocking handshake must not lose wakeups. loom's
//! `Notify` provides exactly that: `notify()` stores a permit (a
//! `notify` that lands before the waiter's `wait` is consumed by it — no
//! lost wakeup — while a waiter already blocked is woken), and the
//! notify/wait pair establishes an acquire/release synchronisation
//! point, so the predicate store that precedes a `notify` is visible to
//! the loads after the matching `wait` returns; spurious wakeups are
//! explored and handled by the predicate re-check. A `Mutex`+condvar
//! shaping of the same discipline is correct
//! but inflates the explored state space past feasibility for this model
//! (the mutex/guard/condvar object states multiply every interleaving;
//! the smaller model below did not exhaust its exploration in 240 s),
//! while `Notify` keeps the exhaustive check tractable. Each `Notify`
//! pair has exactly one waiter (`not_full`: the producer, `not_empty`:
//! the consumer), which loom enforces.
//!
//! **Model sizing (exhaustive, measured):** with the index protocol
//! outside any critical section, loom's exploration grows with every
//! scheduling point, so the models are sized to the largest
//! configurations that still exhaust in seconds: capacity 2 with 2
//! elements and capacity 1 with 2 elements (~4 s each on a 4-core
//! runner). Bigger shapes do not exhaust — capacity 2 with 3 elements
//! ran past 150 s, capacity 1 with 3 elements past 240 s — and a
//! bounded exploration would weaken the "every interleaving" claim
//! below, so the slot-reuse edge is carried by the capacity-1 model
//! (every interleaving there reuses the single slot) and multi-slot
//! reuse by the real-thread test on the production ring.
//!
//! **Why the model blocks instead of spinning (loom constraint):** the
//! production ring's `try_*` API returns `Err`/`None` when full/empty and
//! lets the *caller* decide how to wait (the P2-11.2 swap pairs it with
//! the wake-semaphore pattern of `video_output.rs`/`audio_output.rs`).
//! A retry/spin loop around `try_*` makes loom branch on every load —
//! "Model exceeded maximum number of branches ... algorithms requiring
//! the processor to make progress" — so the model wraps the same index
//! protocol in the canonical blocking shape: the producer waits on the
//! `not_full` notification when the ring is full, the consumer waits on
//! `not_empty` when it is empty. That is exactly the integrated
//! ring+wakeup discipline P2-11.2 will land, and loom explores it without
//! branch explosion. The wait predicate uses `Relaxed` loads on both
//! indices — it is blocking scaffolding, deliberately *not* part of the
//! production ordering chain: the permit/notify handshake cannot lose a
//! wakeup, every wait re-checks the predicate (including after the
//! spurious wakeups loom explores), and the `Notify` acquire/release
//! point makes the predicate stores visible to the loads after a
//! wakeup. Keeping the predicate `Relaxed` is what makes the check
//! bite: an `Acquire`-load predicate would add a second synchronisation
//! edge production's `try_*` does not have, so a weakened protocol
//! ordering would still be covered by the predicate and the model would
//! pass a bug production would have. Verified by mutation: with an
//! `Acquire` predicate, weakening the protocol's cross-index `Acquire`
//! to `Relaxed` passed both models; with this `Relaxed` predicate the
//! same weakening fails loom with a causality violation on the slot
//! cell. The protocol under the wait carries production's chain exactly:
//! own-index `Relaxed` load, cross-index `Acquire` load, `Release`
//! publish — `try_push`/`try_pop` line for line.
//!
//! What loom checks over every interleaving:
//!
//! 1. **No data race / no UB in the index protocol** — the model's
//!    `head`/`tail` are loom atomics that both threads access with no
//!    critical section at all, under the production release/acquire
//!    chain, and the slot accesses go through loom-tracked `UnsafeCell`s,
//!    so every interleaving of the two threads' index/slot operations is
//!    explored and an unsynchronised slot access fails the model. This is
//!    the production module's SAFETY argument, `src/spsc.rs` §1–2,
//!    exercised rather than asserted.
//! 2. **No lost or duplicated element** — the sequence the consumer
//!    receives is exactly the sequence the producer sent, in order.
//! 3. **SPSC discipline** — the full check never lets the producer
//!    overwrite an unfilled slot and the empty check never lets the
//!    consumer read a vacant one (the model's structural asserts; in
//!    production these are `debug_assert`s).
//! 4. **No deadlock** — the producer/consumer always settle.
//!
//! The third check drives the **production** `SpscRing` itself on real
//! OS threads (bounded, non-blocking work — it cannot deadlock: every
//! loop carries a budget, and the full-ring retry yields so a throttled
//! or single-core scheduler can run the consumer) for the structural
//! checks the loom models cannot make: the `UnsafeCell` slot mechanics
//! and the production `debug_assert`s (no slot overwrite, no vacant
//! read, exact FIFO). It runs **outside** `loom::model` on purpose:
//! `loom::thread` is a mock scheduler, and the production ring's `std`
//! atomics give loom no scheduling points, so a spinning producer would
//! starve the mock consumer under the model runtime ("algorithms
//! requiring the processor to make progress").

use std::sync::Arc as StdArc;
use std::sync::Mutex as StdMutex;

use loom::cell::UnsafeCell;
use loom::sync::atomic::{AtomicUsize, Ordering as LoomOrdering};
use loom::sync::{Arc as LoomArc, Notify};
use loom::thread;

/// The model's shared state. The two indices are loom atomics under the
/// same release/acquire chain as production (`tail` published with
/// `Release`, read with `Acquire`; `head` likewise) and the slots are
/// loom `UnsafeCell`s whose accesses loom tracks — with **no critical
/// section at all**: `not_full`/`not_empty` (loom `Notify` pairs) exist
/// solely for the blocking wait (the P2-11.2 wake-up shape), so the two
/// threads' index/slot accesses interleave exactly as they do in the
/// lock-free production ring.
///
/// `UnsafeCell<Option<usize>>` slots stand in for the production
/// `UnsafeCell<Option<T>>` slots: the structural asserts below fire if
/// the protocol lets a slot be overwritten or read vacant, and loom's
/// cell tracking additionally fails on overlapping unsynchronised slot
/// accesses.
struct ModelRing {
    head: AtomicUsize,
    tail: AtomicUsize,
    capacity: usize,
    mask: usize,
    slots: Box<[UnsafeCell<Option<usize>>]>,
    /// The blocking-wait discipline: loom `Notify` pairs (the permit +
    /// acquire/release handshake that makes notify-then-wait and
    /// wait-then-notify both safe — see the module docs). Each pair has
    /// exactly one waiter: `not_full` for the producer, `not_empty` for
    /// the consumer.
    not_full: Notify,
    not_empty: Notify,
}

impl ModelRing {
    fn new(capacity: usize) -> Self {
        Self {
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            capacity,
            mask: capacity - 1,
            slots: (0..capacity)
                .map(|_| UnsafeCell::new(None))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            not_full: Notify::new(),
            not_empty: Notify::new(),
        }
    }

    /// The blocking push (the P2-11.2 integrated shape): wait on
    /// `not_full` while the ring reads full (`Relaxed` predicate —
    /// scaffolding), then the production `try_push` protocol — full
    /// check on the *acquire* head load, slot write, `Release` tail
    /// store, `not_empty` notify — with no critical section anywhere, so
    /// loom explores it as a true concurrent interleaving with the
    /// consumer.
    fn push(&self, item: usize) {
        // Wait while full — the `Relaxed`-load predicate is blocking
        // scaffolding (see the module docs); the full check that carries
        // the ordering chain is the protocol's, below. `Notify::wait`
        // blocks the mock thread until the consumer publishes space (or a
        // stored permit / spurious wakeup returns).
        while self
            .tail
            .load(LoomOrdering::Relaxed)
            .wrapping_sub(self.head.load(LoomOrdering::Relaxed))
            == self.capacity
        {
            self.not_full.wait();
        }
        // Only this thread advances `tail`, and the consumer can only
        // advance `head` (which frees space), so the ring cannot have
        // become full between the wait's exit and here.
        let tail = self.tail.load(LoomOrdering::Relaxed);
        let head = self.head.load(LoomOrdering::Acquire);
        assert_ne!(
            tail.wrapping_sub(head),
            self.capacity,
            "model: push while full"
        );
        let idx = tail & self.mask;
        // SAFETY: the protocol invariant — `tail - head < capacity`
        // means slot `tail & mask` was consumed at least `capacity`
        // operations ago (or the ring is fresh), so no other thread is
        // touching it; the `Acquire` head load above orders the write
        // after that check and the `Release` tail store below publishes
        // it (the production SAFETY argument, `src/spsc.rs` §1–2).
        self.slots[idx].with_mut(|slot| {
            // SAFETY: the same invariant — exclusive ownership of this
            // slot for the duration of this access.
            unsafe {
                assert!((*slot).is_none(), "model: slot overwritten while unfilled");
                *slot = Some(item);
            }
        });
        self.tail.store(tail.wrapping_add(1), LoomOrdering::Release);
        self.not_empty.notify();
    }

    /// The blocking pop (the P2-11.2 integrated shape): wait on
    /// `not_empty` while the ring reads empty (`Relaxed` predicate —
    /// scaffolding), then the production `try_pop` protocol — empty
    /// check on the *acquire* tail load, slot take, `Release` head
    /// store, `not_full` notify — with no critical section anywhere
    /// (same split as `push`).
    fn pop(&self) -> usize {
        // Wait while empty — `Relaxed`-load predicate, blocking
        // scaffolding (see `push` and the module docs).
        while self.head.load(LoomOrdering::Relaxed) == self.tail.load(LoomOrdering::Relaxed) {
            self.not_empty.wait();
        }
        // Only this thread advances `head`, and the producer can only
        // advance `tail` (which fills space), so the ring cannot have
        // become empty between the wait's exit and here.
        let head = self.head.load(LoomOrdering::Relaxed);
        let tail = self.tail.load(LoomOrdering::Acquire);
        assert_ne!(head, tail, "model: pop while empty");
        let idx = head & self.mask;
        // SAFETY: the protocol invariant — `head != tail` means slot
        // `head & mask` holds an element the producer wrote before its
        // `Release` tail store (which this `Acquire` load read), and the
        // producer cannot lap the ring to rewrite the slot while the
        // element is still here (`src/spsc.rs` §1–2).
        let item = self.slots[idx].with_mut(|slot| {
            // SAFETY: the same invariant — exclusive ownership of this
            // slot for the duration of this access.
            unsafe { (*slot).take() }
        });
        assert!(item.is_some(), "model: slot read while vacant");
        self.head.store(head.wrapping_add(1), LoomOrdering::Release);
        self.not_full.notify();
        item.expect("slot was non-vacant")
    }
}

/// The P2-08/P2-09 loom pattern: producer thread pushes `N` elements,
/// consumer thread pops exactly `N`, then both settle. Checks no
/// lost/duplicated element, FIFO order and no deadlock over **every**
/// interleaving — exhaustive at this size. Capacity 2 with 2 elements
/// exercises the multi-slot rotation and the consumer's blocking wait
/// (the producer's `not_full` wait is reachable only at capacity 1); the
/// slot-reuse edge lives in the capacity-1 model below (and multi-slot
/// reuse on the production ring is covered by the real-thread test) —
/// larger loom configurations explode past feasibility (capacity 2 with
/// 3 elements did not exhaust its exploration in 150 s; see the module
/// docs).
#[test]
fn producer_consumer_no_loss_no_dup() {
    const CAPACITY: usize = 2;
    const N: usize = 2;

    loom::model(|| {
        let ring = LoomArc::new(ModelRing::new(CAPACITY));
        let sent = LoomArc::new(StdMutex::new(Vec::new()));
        let received = LoomArc::new(StdMutex::new(Vec::new()));

        // The producer: push 0..N.
        let prod_ring = LoomArc::clone(&ring);
        let prod_sent = LoomArc::clone(&sent);
        let producer = thread::spawn(move || {
            for item in 0..N {
                prod_ring.push(item);
                prod_sent.lock().expect("sent mutex").push(item);
            }
        });

        // The consumer: pop exactly N elements.
        let cons_ring = LoomArc::clone(&ring);
        let cons_received = LoomArc::clone(&received);
        let consumer = thread::spawn(move || {
            for _ in 0..N {
                let item = cons_ring.pop();
                cons_received.lock().expect("received mutex").push(item);
            }
        });

        producer.join().expect("producer thread");
        consumer.join().expect("consumer thread");

        // No loss, no duplication, FIFO order.
        let sent = sent.lock().expect("sent mutex");
        let received = received.lock().expect("received mutex");
        assert_eq!(*sent, (0..N).collect::<Vec<_>>());
        assert_eq!(*received, (0..N).collect::<Vec<_>>());
    });
}

/// The capacity-1 mailbox shape (the audio pending-buffer hand-off the
/// ring will replace): the producer refills only after the consumer
/// drained, and vice versa — checks the full/empty discipline at the
/// smallest possible capacity, where every interleaving is a slot-reuse
/// edge.
#[test]
fn capacity_one_mailbox_alternation() {
    const N: usize = 2;

    loom::model(|| {
        let ring = LoomArc::new(ModelRing::new(1));
        let received = LoomArc::new(StdMutex::new(Vec::new()));

        let prod_ring = LoomArc::clone(&ring);
        let producer = thread::spawn(move || {
            for item in 0..N {
                prod_ring.push(item);
            }
        });

        let cons_ring = LoomArc::clone(&ring);
        let cons_received = LoomArc::clone(&received);
        let consumer = thread::spawn(move || {
            for _ in 0..N {
                let item = cons_ring.pop();
                cons_received.lock().expect("received mutex").push(item);
            }
        });

        producer.join().expect("producer thread");
        consumer.join().expect("consumer thread");

        let received = received.lock().expect("received mutex");
        assert_eq!(*received, (0..N).collect::<Vec<_>>());
    });
}

/// The production ring on real OS threads: the real `SpscRing`'s
/// `debug_assert`s (no slot overwrite, no vacant read) plus exact FIFO,
/// over real thread interleavings. Both `try_*` loops are bounded and
/// non-blocking, so the run cannot deadlock (no locks are held across a
/// spin; a budget exhaust would itself be the finding). The producer's
/// full-ring retry yields each round, so a single-core or
/// cgroup-CPU-throttled scheduler can run the consumer before the retry
/// instead of burning the budget inside one throttle window. This is the
/// structural companion to the loom models — not a loom model itself
/// (see the file docs for why the production ring cannot run under
/// `loom::model`).
#[test]
fn production_ring_real_thread_structural() {
    use std::thread;

    use obs_media_io::spsc::SpscRing;

    const CAPACITY: usize = 2;
    const N: usize = 4;
    const BUDGET: usize = 1_000_000;

    let ring = StdArc::new(SpscRing::<usize>::new(CAPACITY).expect("capacity"));
    let received = StdArc::new(StdMutex::new(Vec::new()));

    let prod_ring = StdArc::clone(&ring);
    let producer = thread::spawn(move || {
        let mut next = 0usize;
        while next < N {
            let mut tries = 0usize;
            while prod_ring.try_push(next).is_err() {
                // Full — yield so the consumer gets scheduled before the
                // retry (a pure spin can exhaust the budget inside one
                // throttle window on a single-core/throttled runner);
                // the consumer drains before the retry.
                thread::yield_now();
                tries += 1;
                assert!(tries <= BUDGET, "production ring: push starved");
            }
            next += 1;
        }
    });

    let cons_ring = StdArc::clone(&ring);
    let cons_received = StdArc::clone(&received);
    let consumer = thread::spawn(move || {
        let mut tries = 0usize;
        while cons_received.lock().expect("received mutex").len() < N {
            if let Some(item) = cons_ring.try_pop() {
                cons_received.lock().expect("received mutex").push(item);
            }
            tries += 1;
            assert!(tries <= BUDGET, "production ring: pop starved");
        }
    });

    producer.join().expect("producer thread");
    consumer.join().expect("consumer thread");

    let received = received.lock().expect("received mutex");
    assert_eq!(*received, (0..N).collect::<Vec<_>>());
    assert!(ring.is_empty());
}
