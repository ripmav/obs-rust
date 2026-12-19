# 0007. SPSC hand-off: a custom lock-free ring, not an external queue crate

- Status: Accepted (landed with P2-11.1/.3 — PR for `feat/p2-11-lockfree-queues`)
- Date: 2026-12-15
- Supersedes: —
- Superseded by: —

## Context

The C core hands data between the real-time threads and the consumer
threads through `struct deque` (`libobs/util/deque.h`, a growable byte
ring) plus a mutex — e.g. `obs-video.c`'s `gpu_encoder_queue` /
`gpu_encoder_avail_queue` / `vframe_info_buffer` deques and
`obs-encoder.c`'s per-track `audio_input_buffer` deques (the audio
callback pushes into them, the encoder threads pop from them), and the
`deque + input_mutex` shape in `media-io/audio-io.c`. ADR 0006's lock
hierarchy forbids that on the hot path: the RT threads (levels 0–2 in the
table) "hold **no lock at all**: producers and consumers exchange data
through SPSC lock-free queues only", and the replacement table maps
"mutex + condition variable on a data path" to "SPSC `crossbeam` ring (or
`OsEvent` equivalent) + event-driven wakeup".

Two constraints shape what "SPSC ring" can mean here:

1. **No new external dependencies.** The rewrite crates are std-only;
   ADR 0005's dependency allow-list requires a recorded rejection of the
   standard-library alternative before any crate is admitted, and the
   Phase-2 crates (`obs-media-io` and friends) currently pull in no
   third-party runtime deps at all (`loom` is a dev-dep for the model
   checks only). The "crossbeam ring" wording in ADR 0006 predates the
   dependency-free discipline settling and is not an admission.
1. **No spec yet.** Threading primitives are spec gap S-061
   (`docs/rust-rewrite/specs/S-061-threading-primitives.md`, Draft,
   decision D-27 in `docs/rust-rewrite/DECISIONS-NEEDED.md` — resolved
   2026-11-05 by writing S-061). S-061 covers `os_event`/`os_sem`, not
   the queue hand-off, so there is no `S-xxx` requirement the ring must
   conform to; this ADR is the design record until a queue spec (if ever
   written) supersedes it. The only normative reference is the C pattern
   being replaced.

P2-11 (`docs/rust-rewrite/subtasks/phase-2-subtasks.md`) asks to "choose
`rtrb` or a custom SPSC ring; write the justification as an ADR note".

## Decision

Implement a **custom fixed-capacity single-producer/single-consumer
ring** — `SpscRing<T>` in `crates/obs-media-io/src/spsc.rs` (P2-11.1) —
in pure `std`, with no external queue crate:

- fixed capacity, power of two, rejected otherwise (`new` returns `None`);
- two monotonically increasing indices (`head`/`tail`) in separate cache
  lines, distance = element count (wrapping `usize` arithmetic);
- slots are `UnsafeCell<Option<T>>` (drop-safe, no `MaybeUninit`
  bookkeeping); the single-producer/single-consumer discipline plus the
  release/acquire index chain is the soundness argument (documented as
  SAFETY in the module);
- `try_push` / `try_pop` — non-blocking, `Err`/`None` on full/empty; the
  caller owns the wait/wake policy (the P2-08/P2-09 wake-semaphore
  pattern), which keeps the ring itself allocation-free and syscall-free
  (the ADR 0006 RT rule);
- verified by loom models (`crates/obs-media-io/tests/spsc_loom.rs`,
  P2-11.3): the blocking-discipline model (loom atomics + `UnsafeCell`
  slots with the `try_push`/`try_pop` protocol running outside any
  critical section — the integrated ring+wakeup shape P2-11.2 will
  land, with loom `Notify` pairs as the blocking wait) proves no lost /
  duplicated element, FIFO order, and no deadlock over every
  interleaving, exhaustively at the model's sizes — and is
  mutation-verified to fail on a weakened ordering chain; the
  production ring's `debug_assert`s (no slot overwrite, no vacant read)
  are exercised by a bounded real-thread test.

**P2-11.2 (the swap into the audio pending-buffer and video cache paths)
is deferred**: the audio path lives on the unmerged `feat/p2-08-audio-io`
branch and the video cache path is still being stacked on
`feat/p2-09`/`P2-10`; swapping into a path that is not in this branch's
tree cannot land cleanly. The swap lands after P2-08/P2-09 merge to
main, with the P2-11.2 done-when (benchmark unchanged or better) still
owed.

## Alternatives

1. **`rtrb` (the subtask's first candidate).**
   Rejected: (a) it is a new external dependency, which the dependency-
   free constraint (ADR 0005's admission checklist; the Phase-2 crates
   carry no third-party runtime deps) does not allow for a ~150-line
   structure; (b) its value-add (MPSC/MPMC variants, bounded/unbounded
   flavors, `Block` adapters) is unused here — every hot-path hand-off in
   the rewrite is SPSC by the ADR 0006 thread model, and the wait/wake
   policy belongs to the caller's semaphore, not the queue; (c) an extra
   crate adds a CI surface (deny.toml, audits, renovate) for code the
   loom models already cover.
1. **`crossbeam-channel` / `crossbeam-deque` (the ADR 0006 wording).**
   Rejected: same dependency admission as `rtrb`, plus (a) channels carry
   allocation and block-on-empty semantics that the RT rule pushes onto
   the caller anyway; (b) the ADR 0006 row said "crossbeam ring **or**
   `OsEvent` equivalent" — the normative part is "SPSC lock-free", not
   the crate name, and this ADR closes that wording.
1. **Keep the C `deque + mutex` shape (port it 1:1).**
   Rejected: (a) a mutex on the audio/video hand-off path is exactly the
   xrun/contention risk ADR 0006 exists to remove (the L0 rule); (b) the
   growable byte-ring semantics (realloc, `start_pos`/`end_pos` byte
   offsets) are dead weight for fixed-size frame/sample hand-offs — the
   replacement preallocates at connect.
1. **A spec-first route (write an `S-xxx` queue spec before coding).**
   Rejected for P2-11: the subtask explicitly scopes the queue as
   "no spec yet (S-061/D-27)" and the C reference is the only normative
   input; the ring's contract is small enough that this ADR + the loom
   models + the unit tests pin it. If a later subtask needs MPMC or
   blocking-queue specs, they get an `S-xxx` and supersede this note.

## Consequences

- Easier: the RT threads have one hand-off primitive with a documented
  safety argument, a loom-checked protocol, and zero dependencies; the
  encoder swap site reduces to "ring + the existing wake semaphore" (the
  audio-io + video-io paths turned out not to be SPSC item queues — see
  D-41).
- Harder / new risk: the ring is `unsafe` by construction (the
  `UnsafeCell` slots + `Send`/`Sync` impls). Mitigations: the SAFETY
  argument is written next to the code, the unit tests pin the mechanics
  (fill/drain, wrap, capacity boundary), loom proves the index protocol,
  and the `debug_assert`s turn a discipline violation into a loud
  debug-build abort. Miri covers the slot mechanics in the unit tests.
- The swap (P2-11.2) is **not applicable as scoped** (D-41, 2026-12-19):
  the merged tree has no audio pending-buffer to swap (P2-08/#141 is a
  synchronous push/callback model) and the video cache is a credit+fold
  slot pool, not an SPSC item queue. Re-scope to the encoder
  `audio_input_buffer` hand-off once ported — the one genuine SPSC site
  here. The video cache, if a lock-free hand-off is still wanted, needs
  its own design (slot-pool ownership + credit + 0..16 modulus + R23
  fold), not a SpscRing swap.
- Revisit if: a non-SPSC hand-off ever becomes necessary (the ADR 0006
  thread model says it should not — if one appears, this ADR is amended
  with an MPMC design or a spec); or the dependency posture changes
  (a future ADR admitting a queue crate would supersede this one — the
  custom ring is ~150 lines, so the migration cost stays small).

## Links

- Subtask: P2-11.1/.2/.3 (`docs/rust-rewrite/subtasks/phase-2-subtasks.md`)
- Spec gap: S-061 (`docs/rust-rewrite/specs/S-061-threading-primitives.md`);
  decision D-27 (`docs/rust-rewrite/DECISIONS-NEEDED.md`, resolved
  2026-11-05)
- ADR 0005 (dependency admission), ADR 0006 (lock hierarchy, the L0
  "SPSC queues only" rule; the "crossbeam ring" wording is superseded by
  this note)
- C reference: `libobs/util/deque.h` (the replaced `deque + mutex`
  pattern), `libobs/obs-video.c` (`gpu_encoder_queue`,
  `vframe_info_buffer`), `libobs/obs-encoder.c` (`audio_input_buffer`),
  `libobs/media-io/audio-io.c` (`input_mutex`)
- Code: `crates/obs-media-io/src/spsc.rs` (ring + unit tests),
  `crates/obs-media-io/tests/spsc_loom.rs` (loom models),
  test matrix `docs/tests/media-spsc.md`
