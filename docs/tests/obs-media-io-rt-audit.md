# Test matrix: obs-media-io real-time audit (P2-12)

- Test file / issue: `crates/obs-media-io/tests/rt_audit.rs` / —
- Task: P2-12.1 (harness: `assert_no_alloc` + lock-detect, pure std — no
  external `assert_no_alloc` crate), P2-12.2-video (the video tick under
  the harness; P2-12.2-audio deferred — the audio tick lives in
  `audio_output.rs` on the parallel, unmerged `feat/p2-08-audio-io`
  branch, PR #141 — and lands after that merge), P2-12.3 (exceptions
  documented in ADR 0006 §"P2-12 audit results")
- Golden files: none (behavioural audit — the assertions are the
  harness reports, not byte-exact output)

Spec: S-044 §7 (the concurrency contract the audit enforces on the video
worker's hot path); ADR 0006 RT rules (P0-06.4: "no allocation, no
blocking lock, no syscall on the hot path; enforce with the harness from
P2-12"). Crate: `crates/obs-media-io`, integration test
`tests/rt_audit.rs` — the harness (`RtWindow`/`AuditAlloc` +
`AuditMutex`/`AuditRwLock`) and the video-tick runs live in the one
file; the worker-thread seam it needs
(`VideoOutput::worker_thread_id`, the `wait_for_wakes`-seam pattern) is
in `src/video_output.rs`.

| Case                                                 | Input                                                                                                                                                                                                                                                                                                                                                                                                      | Expected                                                                                                                                                                                                                                                                                                                                                     | Platforms             | Status |
| ---------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------- | ------ |
| `harness_count_mode_catches_a_deliberate_alloc`      | count-mode window on the calling thread; the guarded region does one deliberate `Box::new` alloc (P2-12.1's done-when — a `Vec::push` would trip clippy's `useless_vec`, whose array suggestion would remove the very allocation the test is about); then a second window with an allocation-free region (`black_box` arithmetic)                                                                          | the deliberate alloc is caught exactly once (`violations == 1`, `first_size > 0` — the report is what the test asserts on); the allocation-free region reports `violations == 0` (no false positive on nothing)                                                                                                                                              | Linux, Windows, macOS | pass   |
| `harness_assert_mode_fails_on_a_deliberate_alloc`    | assert-mode window on the calling thread; the guarded region does one deliberate `Box::new` alloc, observed through `std::panic::catch_unwind`                                                                                                                                                                                                                                                             | the harness itself fails: the allocator panics on the violating alloc (`P2-12 rt-audit: …` payload — the panic fires after the window disarms, so the panic machinery's own allocations take the fast path; an already-unwinding thread would only record)                                                                                                   | Linux, Windows, macOS | pass   |
| `harness_lock_detect_records_holding_and_contention` | `AuditMutex`: one uncontended lock/unlock; then a holder + a peer thread that locks while held (the holder releases only after the peer's contention probe is observed — deterministic, not sleep-guessed). `AuditRwLock`: a reader holds while a writer thread locks (same probe-then-release ordering)                                                                                                   | uncontended: `acquisitions == 1`, `contentions == 0`, `max_hold_ns > 0` (the hold is timed — measured from *after* the acquire returns, so time blocked waiting is not hold time); contended: exactly one contention recorded per blocked locker (the `try_lock` probe fires before it blocks) + the acquisition lands; the writer's update is visible after | Linux, Windows, macOS | pass   |
| `video_tick_steady_state_does_not_alloc`             | 30/1 fps I420 16x8, cache 3, one input connected with `connect(None, …)` (R34 — no scaler); one warm-up frame (the worker starts, registers its tid — `worker_thread_id()` — and the ring reaches steady state); then 30 frames of `lock_frame` / pixel write / `unlock_frame` / `wait_for_wakes` on the driver thread under a count window audited on {driver, worker}                                    | zero allocations on the audited threads (`violations == 0` — the worker's wake-semaphore loop, `cur_frame`'s three phases, the cache-slot handling and the input callback are allocation-free in steady state); all 30 frames delivered; the wake round-trip stays under 500 ms (the contention proxy — a lock fight or a stalled wake blows it)             | Linux, Windows, macOS | pass   |
| `video_tick_producer_thread_does_not_alloc`          | the same shape with `lock_frame` / pixel write / `unlock_frame` driven from a **separate producer thread** (the graphics-thread shape; keeps ≤ 2 frames in flight in a 4-slot ring so no lock fails — R23); the window audits {driver, worker, producer} — the producer's tid arrives over a channel *before* the window opens (the mpsc packet's own alloc happens while the producer is not yet audited) | zero allocations on the audited threads (`violations == 0`); all 30 producer frames delivered to the callback; the producer thread joins cleanly (bounded waits throughout — fail fast, never park)                                                                                                                                                          | Linux, Windows, macOS | pass   |

Notes:

- **Shared-process robustness** (`cargo test --tests` / `cargo llvm-cov`
  run the tests in one process per binary; `cargo nextest` isolates each
  test): the window is **thread-gated** (only the window's audited threads
  — the opening thread plus the registered set — count; every other
  thread's allocations, the parallel tests', are invisible) and
  **window-gated** (`WINDOW_LOCK` serialises windows crate-wide; the
  closed-state fast path is one relaxed atomic load — the P2-09
  `CountingAlloc` hardening pattern, with a tid registry instead of
  ownership tracking: the no-alloc audit counts *violations*, not live
  blocks). Gating is **registry-only** — there is no window token: P2-09's
  token is checked against a thread-local mirror the calling thread sets
  (`count_live` runs the guarded code on that same thread), but this
  harness audits *other* threads — the production worker never runs
  harness code and can never set a mirror — so a token here could never
  be verified against anything (the `WINDOW` doc in `rt_audit.rs`
  records the choice and the close→reopen boundary limitation). The
  delivery counters are keyed by the input's param, so the
  two video tests running in parallel in one process cannot feed each
  other's counts. Verified with `cargo test --tests -p obs-media-io` in a
  loop (the coverage CI's shared-process mode).
- **The panic-safety rules** (hard-won lesson 2): the window guard is
  RAII — a panicking test closes it via `Drop` (the window never stays
  open process-wide, and `WINDOW_LOCK` is poison-tolerant); every
  cross-thread wait is bounded (`wait_for_wakes`' 30 s timeout, the probe
  deadlines) — a stuck worker fails the test fast instead of parking it.
  No ad-hoc thread repro programs (lesson 3): the concurrency claim rests
  on the production code's own discipline (S-044 §7, pinned by the P2-09
  tests) + these bounded windows.
- **The worker's own locks are production-internal** (`Shared`'s
  `std::sync::Mutex` fields — wrapping them would mean instrumenting the
  code under audit), so the lock-detect wrappers cover the
  harness/test-owned locks; the worker path's lock discipline is pinned
  structurally instead: S-044 §7 (locks never held across a callback),
  the P2-09 thread/loom tests, and the wake round-trip budget above.
- **The exceptions** (P2-12.3 — the one-time setup allocations: `open`'s
  ring frames, `connect2`'s scaler buffers; the short-lived production
  mutexes; the wake semaphore as the designed blocking point; the
  deferred audio tick) are documented in ADR 0006
  (`docs/adr/0006-concurrency.md` §"P2-12 audit results").
