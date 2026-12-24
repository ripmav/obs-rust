# Test matrix: obs-audio-monitor null backend (P2-15.4)

- Test files: `crates/obs-audio-monitor/tests/null.rs`
- Task: P2-15.4
- Golden files: none (expected values are the **normative** S-065 §3 /
  S-065-R01 outcomes of C
  `libobs/audio-monitoring/null/null-audio-monitoring.c`, 35 lines)

Spec: S-065 §3 (the null backend), §6 (the shared contract §2). Crate:
`crates/obs-audio-monitor` — the null backend lives with the trait
(P2-15.1 placement; the P2-15.4 reconciliation keeps it there — no second
null implementation). The unit tests in `src/lib.rs` (`mod tests`) pin the
same semantics from inside the crate; this file pins them from the
**integration** side through the public `null` module.

## Reconciliation outcome (S-065 §3 vs the P2-15.1 implementation)

The C's six functions (`null-audio-monitoring.c`): `available → false`;
`enum_devices` delivers nothing (both arguments `UNUSED_PARAMETER`);
`create → NULL`; `reset` / `destroy` no-op for **any** pointer
(including non-NULL — `UNUSED_PARAMETER`); `devices_match → false` for
any arguments. The P2-15.1 test-double implementation was
**equivalent** — no behavioural difference existed to reconcile. The only
change is placement: the implementation was promoted from the crate's
`#[cfg(test)]` module to the public [`null`](../../../crates/obs-audio-monitor/src/lib.rs)
module (the trait interface is untouched) so the contract is testable from
integration tests and usable as the stub shape the platform backends'
non-native builds mirror (the pulse/wasapi/coreaudio stubs).

## `tests/null.rs` (integration, contract)

| Case                                 | Input                                                                             | Expected                                                                                                                       | Platforms             | Status |
| ------------------------------------ | --------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------ | --------------------- | ------ |
| `available_is_false`                 | `NullBackend::is_available()`                                                     | `false` (C `obs_audio_monitoring_available`)                                                                                   | Linux, Windows, macOS | pass   |
| `enum_devices_delivers_nothing`      | a callback that returns `true`, then one that returns `false`                     | the callback is **never invoked** in either case (the C's body only `UNUSED_PARAMETER`s both arguments)                        | Linux, Windows, macOS | pass   |
| `create_returns_none`                | any `Source`                                                                      | `None` (C `audio_monitor_create → NULL`)                                                                                       | Linux, Windows, macOS | pass   |
| `reset_is_a_no_op`                   | any monitor + any source                                                          | no state change — the monitor is still destroyable afterwards (C: `UNUSED_PARAMETER(monitor)`)                                 | Linux, Windows, macOS | pass   |
| `destroy_is_a_no_op_for_any_pointer` | `Some(monitor)` (a **foreign** pointer shape), `None`, then `Some(monitor)` again | all no-ops; the value is untouched and still valid (C: `UNUSED_PARAMETER(monitor)` — the reference accepts anything, S-065 §3) | Linux, Windows, macOS | pass   |
| `devices_match_is_always_false`      | `(None, None)`, mixed `None`/`"default"`, two `"default"`s, two equal ids         | `false` for **every** pair — including the pairs the real backends would resolve to a match (S-065-R01)                        | Linux, Windows, macOS | pass   |
| `null_monitor_is_a_source`           | the `Source` marker bound                                                         | `NullMonitor` implements `Source` (C's `source` argument is simply unused)                                                     | Linux, Windows, macOS | pass   |

Notes: the null backend is the runtime fallback (CMake links it where no
real backend is wanted — S-055 §9), so these semantics are the contract;
the platform backends' non-native stubs mirror them (their own contract
matrices pin the stub shape).
