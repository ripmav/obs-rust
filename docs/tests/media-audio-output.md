# Test matrix: obs-media-io audio output core (P2-08)

- Test file: `crates/obs-media-io/tests/audio_output_loom.rs`
- Task: P2-08.4 (live input modification — loom model-check of the
  input-list lock discipline)
- Golden files: none

Spec: S-044 §5.9–§5.10 (R74–R86), §7 (the concurrency contract), §8
(Q-2), §9 (the snapshot-release-reborrow pattern). Crate:
`crates/obs-media-io`, module `audio_output` (`src/audio_output.rs`,
inline `#[cfg(test)] mod tests` — out of the mechanical scope of
`tools/test-matrix-check.py`, listed for completeness).

| Case                                               | Input                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | Expected                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | Platforms             | Status |
| -------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `loom_no_input_lost_during_concurrent_disconnects` | model: inputs [1,2,3,4] connected before the threads start; thread A runs one delivery pass (`Inner::deliver`'s shape: count under the lock, per-index snapshot under the lock, callback outside it, shifted-out indices skipped); thread B disconnects 2 and 4, racing the pass — loom explores every interleaving (89 permutations at loom 0.7.3)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | no deadlock over every interleaving (the model panics otherwise); the final list is exactly [1,3] in registration order; the survivors 1 and 3 are each delivered at least once (no lost input — the cross-thread counterpart of Q-2); no unknown param is ever delivered                                                                                                                                                                                                                                                                                                                 | Linux, Windows, macOS | pass   |
| `loom_connect_during_delivery_then_next_pass`      | model: inputs [1,2]; thread B connects 3 while pass 1 runs; pass 2 runs after B joins — loom explores every interleaving                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | no deadlock; the append never corrupts the pass (in-bounds snapshots, the get-or-skip discipline); the final list is [1,2,3]; input 3 is delivered by a later pass (an input connected during a tick is delivered from a later tick); no unknown param is ever delivered                                                                                                                                                                                                                                                                                                                  | Linux, Windows, macOS | pass   |
| `audio_output` unit tests (14)                     | `src/audio_output.rs` inline tests: open validation + geometry (R70/R71), loop timing incl. the 44100 Hz truncation pitfall and the simulated 60 s run (R80, 2812 ticks / 2879488 samples), connect identity/defaults/resampler condition (R74–R76), resampler destroy on disconnect/close (R77/R90), tick mask/new_ts/close (R81/R84/R85, Q-5/Q-6), the mix pass — mask 0x09, cross-mix order, per-tick buffer clearing, clamp (-3 → -1) and the plane-1 NaN/±inf arms `0/1/-1` (R81/R82/R84), clamp regions for all four vector formats — FLOAT_PLANAR 1024, 16BIT_PLANAR 512, FLOAT interleaved 2048-float spill, U8BIT_PLANAR 256 (R82, Q-3), the cross-mix unclamped plane-1 case (`-9` kept raw, vector `audio_clip`), the no-tick-alloc clamp guard (P2-08.5), the resampler delivery path (R83), the `audio_reentrancy` vector order 3,3,2 (Q-2), D-4 NULL-safe free forms — driven through the production code by the lock-step `FakeClock` seam | each vector's expected values pinned inline (the avio `audio_*` scripts' expectations, incl. the configurable `aprobe` index sets and plane-1 probes); the clamp active-set is the stack `u32` mask (the counting-allocator guard fails on a `Vec` regression); the delivery order last→first with the index re-read after each callback; the mix/delivery plane pointers carry writable provenance (the input-callback feed path writes through them with no const-to-mut cast); a panicking test fails fast — the `Gated` drop guard releases the gated clock so the `join` never hangs | Linux, Windows, macOS | pass   |

Notes:

- Why a test double: loom models `std::sync`/`loom` primitives by
  intercepting their operations; the production module's `std::sync::Mutex`
  is invisible to loom, so the production `AudioOutput` cannot be
  model-checked directly. `audio_output_loom.rs` mirrors the production
  lock structure 1:1 (the same lock, the same acquire/release points —
  count read under the lock, per-index snapshot under the lock, callback
  **outside** it, connect/disconnect mutate under it) with `loom::Mutex`,
  the P1-22.3 `signal_loom.rs` precedent. The production never holds the
  `inputs` and `mixes` locks at the same time (no lock-order edge), and
  the deterministic single-threaded vector expectations (the
  `audio_reentrancy` order, delivery order, self-removal safety) are
  covered against the **production** code by the `FakeClock`-driven unit
  tests listed above.
- The models connect every input **before** spawning the threads, so the
  "present at pass start" precondition of the no-lost-input invariant
  holds; inputs appended during a pass are deliberately outside it
  (production delivers them from a later tick — the second model checks
  exactly that).
- The invariant's proof sketch (no lost input): the cursor takes every
  index value `count-1 … 0`, one per iteration; a surviving element's
  index can only decrease, and only via a removal at or below it; each
  such removal lowers the count too and removals are finite, so the
  cursor eventually reads the element's index. An element may therefore
  be delivered several times (Q-2), never zero.
- `#[cfg_attr(miri, ignore)]` on both models: loom calls the foreign fn
  `getrlimit` (thread-pool sizing), which Miri cannot execute — the same
  annotation and reason as `crates/obs-signal/tests/signal_loom.rs`; the
  models are verified by plain `cargo test` / `cargo nextest run`.
- P2-08.5 (RT audit) — delivered with P2-12.2-audio: the tick runs under
  the P2-12 `assert_no_alloc` harness (`crates/obs-media-io/tests/
  rt_audit.rs`, `audio_tick_steady_state_does_not_alloc` — zero allocations
  on the audio worker in steady state) via the `AudioOutput::
  worker_thread_id` seam; the preallocate-at-open/connect discipline is
  noted in the module docs. As a test-side counterpart, the inline tests
  carry a counting global allocator (delegating to `System`, gated off by
  default) and `clamp_tick_path_no_alloc` asserts the clamp path allocates
  nothing (the active-set is the stack `u32` mask, not a `Vec`). The C-side
  avio runner (`test/conformance/run.sh`, area `avio`) is the reference the
  vectors come from; the Rust replay of the avio `audio_*` scripts is the
  P2-08 follow-up (the unit tests pin their expectations inline for now).
- The P2-08 bug-review fixes (2026-12): the clamp active-set is a `u32`
  mask (no per-tick heap alloc); the mix/delivery plane pointers are
  `*mut` with writable provenance (C's `float *data[]` / `uint8_t *data[]`
  contract — one `as_mut_ptr` derivation per buffer, plane rows as `.add`
  offsets, so the input-callback write path is not read-only-provenance
  UB); the non-reentrancy requirement (C's recursive `input_mutex` vs the
  port's `std::sync::Mutex`) is documented on `ResamplerFactory` /
  `LogErrorSink` / `AudioOutput::close` (self-close-from-callback edge —
  the join panics and the audio thread dies; see the `close` docs).
- The P2-08 fix round 2 (2026-12, the bug re-review's four LOW findings):
  the `close` self-close doc states the verified std behaviour — the
  self-`join` **panics** (the unix sys impl asserts `pthread_join == 0`;
  glibc returns `EDEADLK`; std's `JoinHandle::join` docs: "may panic on
  some platforms if a thread attempts to join itself"), the panic is caught
  at the thread root (no abort — the "(abort edge)" heading is dropped), the
  audio thread dies as panicked and the un-joined, un-detached pthread leaks
  until process exit. Test hardening: `open_validation_r70` takes the
  `scenario` lock (its allocations must not land inside another test's
  `count_allocs` window under `cargo test`); `count_allocs` restores
  `ALLOC_COUNTING` via a drop guard on unwind; `clamp_tick_path_no_alloc`
  seeds inactive-mix sentinels (mixes 1/5: `4.0` / `-4.0`) and asserts they
  stay put — the old `0.0` asserts were tautological (verified: a
  mask-ignoring `clamp` mutation now fails the test). The `deliver`
  resampler-read provenance caveat (strict SB only; sound under Tree Borrows
  and the C model; no write path through the retagged pointer today) is
  documented at the `in_planes` SAFETY comment with the `-Zmiri-tree-borrows`
  guidance.
