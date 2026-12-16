//! P2-11.1: a fixed-capacity single-producer / single-consumer (SPSC)
//! lock-free ring buffer — the replacement for the C `deque + mutex`
//! hand-off pattern (`libobs/util/deque.h`; see ADR 0007 and the
//! `docs/adr/0006-concurrency.md` lock hierarchy: RT threads exchange
//! data through SPSC queues only, never through a lock).
//!
//! The ring replaces the byte-ring-plus-mutex pattern the C code uses to
//! hand data between threads (e.g. `obs-video.c`'s `gpu_encoder_queue` /
//! `vframe_info_buffer` deques and the encoder `audio_input_buffer` deques
//! in `obs-encoder.c`, which the audio callback pushes into and the encoder
//! thread pops from). One thread only ever calls [`SpscRing::try_push`]
//! (the producer) and one thread only ever calls [`SpscRing::try_pop`]
//! (the consumer); both are non-blocking (`try_*`, never park), which is
//! what the P2-12 RT rule requires on the hot path.
//!
//! # Design
//!
//! - Fixed capacity, power of two; the slot index is `index & mask`
//!   (no modulo, no division). [`SpscRing::new`] rejects a zero or
//!   non-power-of-two capacity with `None`.
//! - Two monotonically increasing indices (`head` = next slot to read,
//!   `tail` = next slot to write) in separate cache lines
//!   ([`CachePadded`]); the *distance* `tail - head` (wrapping) is the
//!   element count, so a full ring is `distance == capacity` and an empty
//!   ring is `distance == 0`. The counters are plain `usize` wrapping
//!   arithmetic — they may wrap after 2^64 operations; the distance check
//!   stays exact because capacity << 2^63.
//! - Slots are `UnsafeCell<Option<T>>`: `None` = vacant, `Some` = filled.
//!   `Option::take`/`replace` keeps the ring drop-safe (no `MaybeUninit`
//!   bookkeeping) at the cost of one discriminant word per slot.
//! - Orderings (the classic SPSC release/acquire chain):
//!   - producer: `head.load(Acquire)` (full check — the acquire keeps the
//!     slot write below from being reordered before the check, so it can
//!     never race the consumer's read of that slot), slot write,
//!     `tail.store(Release)` (publishes the slot to the consumer);
//!   - consumer: `tail.load(Acquire)` (empty check + slot-read
//!     ordering), slot read, `head.store(Release)`.
//!
//!   The `Acquire`/`Release` pair on each index synchronises the slot
//!   access with the other thread; no `Relaxed` ordering is used for any
//!   cross-thread synchronisation — in the `try_*` protocol, `Relaxed`
//!   appears only on the loads of each side's own index (`tail` in
//!   `try_push`, `head` in `try_pop`; aside from the `len`/`is_empty`
//!   debug sampling, which loads both) — which keeps the SAFETY argument
//!   (below) simple.
//!
//! # SAFETY (the `unsafe` in this module)
//!
//! The only `unsafe` is the `Send`/`Sync` impls and the `UnsafeCell`
//! accesses inside `try_push`/`try_pop`. The soundness argument:
//!
//! 1. **Exclusive slot ownership by discipline.** The producer writes
//!    slot `i` only when `tail - head < capacity`, i.e. only while the
//!    consumer has *not yet* consumed slot `i`; the consumer reads slot
//!    `i` only when `head != tail`. Because each index moves forward only
//!    after the corresponding slot access completed (program order), the
//!    producer and the consumer can never hold the same slot at the same
//!    time — the `UnsafeCell` is never aliased.
//! 2. **Cross-thread visibility.** The producer's slot write is
//!    sequenced-before its `tail` `Release` store and the consumer's
//!    `tail` `Acquire` load reads it (or a later value), so the write
//!    happens-before the consumer's slot read. Symmetrically for
//!    `head`.
//! 3. **Single producer, single consumer.** [`SpscRing`] does *not* track
//!    thread identities (that would cost an atomic per call); the API is
//!    `&self` precisely so the owning structure can stay `Send`/`Sync`
//!    while the *discipline* (one `try_push` caller, one `try_pop` caller)
//!    is the caller's responsibility — the same contract as `rtrb`/
//!    `crossbeam` SPSC queues. Violating it is a data race by the caller,
//!    not a soundness hole the type can close without a thread-id check.
//!
//! The model is verified for every interleaving by loom
//! (`tests/spsc_loom.rs`, P2-11.3) and runs under Miri (the unit tests in
//! this module are single-threaded and Miri-clean).
//!
//! # Not here yet
//!
//! The swap into the audio pending-buffer and video cache paths
//! (P2-11.2) is **deferred**: the audio path lives on the unmerged
//! `feat/p2-08-audio-io` branch and the video cache swap must not race the
//! P2-09/P2-10 stack — see ADR 0007 §Consequences.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A cache-line-padded atomic index (head and tail must not share a line —
/// false sharing between the producer and the consumer is exactly what the
/// ring exists to avoid). 64 bytes covers the x86-64 and aarch64 cache
/// lines this crate targets.
#[repr(align(64))]
struct CachePadded(AtomicUsize);

/// A fixed-capacity single-producer / single-consumer lock-free ring.
///
/// See the [module docs](self) for the design and the safety argument.
/// `try_push` is callable from exactly one producer thread and `try_pop`
/// from exactly one consumer thread; both take `&self`.
pub struct SpscRing<T> {
    /// Consumer-side index: the next slot to read.
    head: CachePadded,
    /// Producer-side index: the next slot to write.
    tail: CachePadded,
    /// `capacity - 1` (capacity is a power of two).
    mask: usize,
    /// The slots; `None` = vacant, `Some` = filled. Access is governed by
    /// the module-level SAFETY argument (single-producer/single-consumer
    /// discipline + the release/acquire index chain).
    slots: Box<[UnsafeCell<Option<T>>]>,
}

// SAFETY: see the module-level SAFETY argument — slot access is
// single-producer/single-consumer by discipline and synchronised through
// the release/acquire index chain, so the ring may be shared between the
// two threads (and moved) as long as `T: Send`.
unsafe impl<T: Send> Send for SpscRing<T> {}

// SAFETY: see the module-level SAFETY argument and the `Send` impl above
// — the same single-producer/single-consumer discipline and
// release/acquire index chain make the ring safe to share between the
// two threads.
unsafe impl<T: Send> Sync for SpscRing<T> {}

impl<T> SpscRing<T> {
    /// Creates a ring with the given capacity. Returns `None` if
    /// `capacity` is zero or not a power of two (the index masking
    /// requires a power of two; a zero capacity would make every push
    /// fail forever).
    #[must_use]
    pub fn new(capacity: usize) -> Option<Self> {
        if capacity == 0 || !capacity.is_power_of_two() {
            return None;
        }
        let mut slots = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            slots.push(UnsafeCell::new(None));
        }
        Some(Self {
            head: CachePadded(AtomicUsize::new(0)),
            tail: CachePadded(AtomicUsize::new(0)),
            mask: capacity - 1,
            slots: slots.into_boxed_slice(),
        })
    }

    /// The ring's capacity (element count).
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.mask + 1
    }

    /// An upper bound on the element count, sampled non-atomically across
    /// the two indices (exact only when no other thread is mid-operation).
    /// For tests/debug/logging — never for a full/empty decision (use
    /// `try_push`/`try_pop`, which are exact).
    #[must_use]
    pub fn len(&self) -> usize {
        let head = self.head.0.load(Ordering::Relaxed);
        let tail = self.tail.0.load(Ordering::Relaxed);
        tail.wrapping_sub(head)
    }

    /// Whether the ring is (probably) empty — see [`SpscRing::len`].
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Pushes `item`, returning it back as `Err(item)` when the ring is
    /// full. Call from **exactly one** producer thread. Non-blocking.
    pub fn try_push(&self, item: T) -> Result<(), T> {
        let tail = self.tail.0.load(Ordering::Relaxed);
        let head = self.head.0.load(Ordering::Acquire);
        if tail.wrapping_sub(head) == self.capacity() {
            return Err(item);
        }
        // SAFETY: `tail - head < capacity`, so slot `tail & mask` was
        // consumed by the consumer at least `capacity` operations ago (or
        // the ring is fresh) — the consumer is not touching it. The
        // `Acquire` head load above orders this write after that check
        // (module SAFETY §1–2); the `Release` tail store below publishes
        // it to the consumer.
        let slot = unsafe { &mut *self.slots[tail & self.mask].get() };
        debug_assert!(slot.is_none(), "SPSC slot overwritten while unfilled");
        *slot = Some(item);
        self.tail.0.store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    /// Pops the oldest element, or `None` when the ring is empty. Call
    /// from **exactly one** consumer thread. Non-blocking.
    pub fn try_pop(&self) -> Option<T> {
        let head = self.head.0.load(Ordering::Relaxed);
        let tail = self.tail.0.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        // SAFETY: `head != tail`, so slot `head & mask` holds an element
        // the producer wrote before its `Release` tail store, which this
        // `Acquire` load read (module SAFETY §1–2) — the producer will not
        // touch the slot until it laps the ring, which cannot happen while
        // the element is still here.
        let slot = unsafe { &mut *self.slots[head & self.mask].get() };
        let item = slot.take();
        debug_assert!(item.is_some(), "SPSC slot read while vacant");
        self.head.0.store(head.wrapping_add(1), Ordering::Release);
        item
    }
}

#[cfg(test)]
mod tests {
    use super::SpscRing;

    #[test]
    fn new_rejects_zero_and_non_power_of_two() {
        assert!(SpscRing::<u8>::new(0).is_none());
        assert!(SpscRing::<u8>::new(3).is_none());
        assert!(SpscRing::<u8>::new(6).is_none());
        assert!(SpscRing::<u8>::new(1).is_some());
        assert!(SpscRing::<u8>::new(4).is_some());
        assert_eq!(SpscRing::<u8>::new(64).expect("64").capacity(), 64);
    }

    #[test]
    fn empty_pop_is_none_and_len_is_zero() {
        let ring = SpscRing::<u32>::new(4).expect("capacity");
        assert!(ring.is_empty());
        assert_eq!(ring.len(), 0);
        assert_eq!(ring.try_pop(), None);
    }

    #[test]
    fn fill_drain_in_order() {
        let ring = SpscRing::<i32>::new(4).expect("capacity");
        for i in 0..4 {
            assert_eq!(ring.try_push(i), Ok(()));
        }
        assert_eq!(ring.len(), 4);
        // Full: the next push fails and returns the item back.
        assert_eq!(ring.try_push(99), Err(99));
        for i in 0..4 {
            assert_eq!(ring.try_pop(), Some(i));
        }
        assert!(ring.is_empty());
        assert_eq!(ring.try_pop(), None);
    }

    #[test]
    fn capacity_one_is_a_mailbox() {
        let ring = SpscRing::<u8>::new(1).expect("capacity");
        assert_eq!(ring.try_push(7), Ok(()));
        assert_eq!(ring.try_push(8), Err(8));
        assert_eq!(ring.try_pop(), Some(7));
        assert_eq!(ring.try_push(8), Ok(()));
        assert_eq!(ring.try_pop(), Some(8));
    }

    #[test]
    fn wraparound_reuses_slots_in_order() {
        let ring = SpscRing::<u16>::new(4).expect("capacity");
        // Several laps: indices wrap while the slot pattern stays exact.
        for lap in 0..1000u16 {
            for i in 0..4u16 {
                assert_eq!(ring.try_push(lap * 4 + i), Ok(()));
            }
            for i in 0..4u16 {
                assert_eq!(ring.try_pop(), Some(lap * 4 + i));
            }
        }
        assert!(ring.is_empty());
    }

    #[test]
    fn partial_drain_keeps_fifo_order() {
        let ring = SpscRing::<&str>::new(4).expect("capacity");
        for s in ["a", "b", "c", "d"] {
            assert_eq!(ring.try_push(s), Ok(()));
        }
        assert_eq!(ring.try_pop(), Some("a"));
        assert_eq!(ring.try_push("e"), Ok(())); // slot reused after "a"
        assert_eq!(ring.try_pop(), Some("b"));
        assert_eq!(ring.try_pop(), Some("c"));
        assert_eq!(ring.try_pop(), Some("d"));
        assert_eq!(ring.try_pop(), Some("e"));
        assert_eq!(ring.try_pop(), None);
    }

    #[test]
    fn len_is_exact_when_quiescent() {
        let ring = SpscRing::<u8>::new(8).expect("capacity");
        for i in 0..5 {
            assert_eq!(ring.try_push(i), Ok(()));
        }
        assert_eq!(ring.len(), 5);
        assert!(!ring.is_empty());
        assert_eq!(ring.try_pop(), Some(0));
        assert_eq!(ring.len(), 4);
    }
}
