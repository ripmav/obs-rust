# Test matrix: typed signals `Signal<A>` / `Connection` (obs-signal)

- Test file: `crates/obs-signal/src/typed.rs` (unit tests of the typed
  module, P1-23)
- Task: P1-23 (spec S-002 byte layout, S-003 declarations, S-004
  handler semantics; design per ADR 0002 Amendment 1)
- Golden files: none (the C-packed bytes are hand-computed from S-002 §4,
  W = 8 little-endian; the C conformance scripts stay in
  `test/conformance/scripts/signal/`)

| Case                              | Input                                                                   | Expected                                                                                                                                                        | Platforms             | Status |
| --------------------------------- | ----------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| bytes_match_c_packing             | `void t(int a, float f, bool b, ptr p, string s)` written via Rust      | exact 126-byte S-002 §4 stack (record sizes 26/26/19/26/21 + 8 terminator) — byte-identical to the C packing                                                    | Linux, Windows, macOS | pass   |
| round_trip                        | all five types written, then read back (`-7`, `2.25`, `true`, ptr, str) | Rust type → calldata → Rust type equal (P1-23.2 round trip)                                                                                                     | Linux, Windows, macOS | pass   |
| missing_params_take_c_defaults    | partial calldata (only `a` present); then 1-byte `a` read as 8-byte     | C defaults: float `0.0`, bool `false`, ptr `NULL`, string `NULL` (S-002 `calldata_int` family); mis-sized payload is absent (Q-1)                               | Linux, Windows, macOS | pass   |
| connection_raii_drop_disconnects  | connect → emit (runs) → drop guard → emit                               | cb_count 1 → 0 on drop; second emit does not run (T2: no leaked C-side connection; drop = disconnect)                                                           | Linux, Windows, macOS | pass   |
| distinct_closures_no_dedupe       | two equal closures connected, emit, drop each                           | both run (C identity is (cb, data), S-004-R21 — unique box pointers, no accidental dedupe); counts 2 → 1 → 0                                                    | Linux, Windows, macOS | pass   |
| emit_on_reuses_capacity           | caller-owned calldata, two `emit_on`                                    | no reallocation after the first write (T6 real-time path; S-002-R13 append, capacity unchanged)                                                                 | Linux, Windows, macOS | pass   |
| guard_outlives_handler_destroy    | connect → `signal_handler_destroy` (refs → 0) → drop guard              | dead-handler disconnect is a no-op (S-004 module docs); closure box still freed exactly once (Miri: no double free)                                             | Linux, Windows, macOS | pass   |
| drop_other_connection_during_emit | two connections; A's callback drops B's guard mid-emit                  | B marked (S-004-R30), skipped in this emit (R45), erased at its end; Box freed once; A stays connected; counts 1/0 → 2/0 (the drop-ordering proof, ADR 0002 A1) | Linux, Windows, macOS | pass   |
| send_sync_statically              | compile-time `Send`/`Sync` assertions for handle and guard              | always `Send + Sync` even for a non-`Sync` argument type (P1-23.1 "no Send/Sync surprises"; requires `SignalHandler: Sync`, ADR 0002 A1)                        | Linux, Windows, macOS | pass   |

Notes / findings:

- **Toolchain note (Rust 1.99):** raw pointers and `NonNull` carry
  negated auto-trait impls (`!Send`/`!Sync` unconditionally), so
  `DataToken` needs manual `unsafe impl Send + Sync` (SAFETY comments at
  the impls) and `SignalHandler` is `Sync` (explicit) but **not** `Send`
  — the `Box<SignalHandler>` stays on its creating thread; shared
  references and the typed handles cross threads. Recorded in ADR 0002
  Amendment 1.
- **Self-disconnect test mechanics:** a `'static` closure cannot capture
  a guard tied to a shorter handler borrow, so the guard and its handler
  live in dedicated statics (`Box::leak` + a static reference keeps the
  handler reachable — Miri leak check: not a leak).
- **Miri:** no foreign calls in the module (pure Rust + `parking_lot` +
  std alloc), so no `#[cfg_attr(miri, ignore)]`. The CI Miri job caught
  the original `drop_inside_its_own_callback` test: dropping a guard from
  inside its **own** callback frees the running closure object
  (stacked-borrows UB — the trampoline borrows the closure for the call;
  in C the callback code is separate from the `data` payload). The API
  contract now forbids that (use `signal_handler_remove_current()` or
  defer the drop — `Connection` docs, ADR 0002 A1) and the test pins the
  sound variant above.
- **Drop-ordering proof corrected (WP-33-B1, 2026-11-30):** the original
  proof (module docs + ADR 0002 A1) claimed a cross-thread `Connection::drop`
  is safe because the erase "sees `signalling == true` and marks instead of
  erasing" — false: the Rust emit did not hold the per-signal lock across the
  callback pass (C does — signal.c:298-321), so a cross-thread
  `disconnect_gen` could erase + free the closure box mid-pass (a Miri data
  race). The emit now holds the per-signal `ReentrantMutex` across the whole
  pass, released before the global pass; a cross-thread drop blocks until the
  pass ends, then erases. The `drop_other_connection_during_emit` row above
  pins the same-thread (re-entrant) mark/erase case (R30/R45), which is
  unchanged; the cross-thread case is pinned by
  `drop_connection_cross_thread_mid_emit` in `signal_threads.rs` (see
  `docs/tests/signal.md`). The proof in `typed.rs` and ADR 0002 A1 now state
  the whole-pass-lock invariant.
- **WP-33 bug-fix round 2 (2026-12-01):** the merged round-1 fix did not
  release the per-signal lock before the global pass (the guard was alive to
  function end), so a global callback's nested emit of another signal
  deadlocked against a thread parked mid-emit of it (proven: exit 124 in the
  re-audit's two-thread repro). The fix adds the `drop` before the global
  pass (C signal.c:321 → :323), and the drop-ordering proof in `typed.rs` +
  ADR 0002 A1 now state that release point too. No typed-layer test changed:
  the cross-thread regression is
  `global_cb_nested_emit_two_signals` in `signal_threads.rs` plus the
  two-signal loom model (see `docs/tests/signal.md`).
- **Not in this WP:** C-ABI exports for the typed API (no C surface —
  the typed API is Rust-only by design, ADR 0002 Amendment 1), a
  `Signal<()>` blanket impl for parameterless signals (deliberately
  skipped — a one-liner per plugin if ever needed), and a `Proc`
  counterpart (P1-21's recipe half, later WP).
