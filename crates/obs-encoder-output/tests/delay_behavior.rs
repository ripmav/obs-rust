//! The P2-23 delay behaviour tests — the subtasks' done-whens pinned
//! value-wise (the [`common::delay`] harness drives the real
//! [`obs_encoder_output::delay`] production code against the conformance
//! fake core; the clock is injected — **no test sleeps real time**, the
//! "20 s delay" is simulated):
//!
//! - **P2-23.1 (done-when: delay of N seconds measured)** —
//!   [`delay_of_20_seconds_measured`]: a 20 s delay (the P2-23.3 smoke's
//!   number) measured through the injected clock: a packet emitted at
//!   `ts` releases at the first arrival with `now - ts > 20 s`
//!   (strictly greater — the exactly-20 s arrival holds), the measured
//!   release delay is 20 s + 1 ns, per packet, twice. This is also the
//!   P2-23.3 smoke's **substitute**: the "20 s delay recording smoke"
//!   needs the full output/recording pipeline (the output object —
//!   P4-23, the file/mux output — P5); the delay behaviour is pinned
//!   here + by the `dl_*` vectors instead (see
//!   `docs/tests/obs-encoder-output-delay_behavior.md`).
//! - **Q-9** — [`delayed_stop_never_completes_without_packets`]: a
//!   delayed stop never completes without further packets (no timer —
//!   the drain is packet-arrival-driven); when one arrives, the STOP
//!   releases with the stop request's timestamp.
//! - **Q-8** — [`force_stop_emits_stop_signal_twice`]: force_stop of a
//!   delayed output emits the `stop` signal twice (the core's
//!   `end_data_capture` + the plugin's autoend `end_data_capture`);
//!   [`force_stop_before_start_release_skips_plugin_stop`]: R74's
//!   `call_stop = delay_capturing` (the plugin `stop` is skipped when
//!   the delayed START has not been released yet).
//! - **P2-23.2 (done-when: test)** —
//!   [`preserve_grows_the_active_delay_with_the_outage`]: while
//!   reconnecting with `OBS_OUTPUT_DELAY_PRESERVE` the front entry is
//!   not released and `active_delay_ns = now - front.ts` (the delay
//!   grows with the outage);
//!   [`no_preserve_keeps_delay_and_drops_outage_packets`]: without the
//!   flag the delay stays at the configured value and the outage packets
//!   are consumed-and-dropped (R75).

mod common;

use common::delay::DelayHarness;
use obs_encoder_output::delay::OBS_OUTPUT_DELAY_PRESERVE;

// ── command builders (the runner's script commands) ────────────────────────

fn clock_cmd(ns: u64) -> Vec<String> {
    vec!["clock".to_string(), ns.to_string()]
}
fn stop_cmd(name: &str) -> Vec<String> {
    vec!["stop".to_string(), name.to_string()]
}
fn force_stop_cmd(name: &str) -> Vec<String> {
    vec!["force_stop".to_string(), name.to_string()]
}
fn signal_stop_cmd(name: &str, code: i32) -> Vec<String> {
    vec![
        "signal_stop".to_string(),
        name.to_string(),
        code.to_string(),
    ]
}
fn reconnect_cfg_cmd(name: &str, max: u32, sec: u32) -> Vec<String> {
    vec![
        "reconnect_cfg".to_string(),
        name.to_string(),
        max.to_string(),
        sec.to_string(),
    ]
}

fn has_line(h: &DelayHarness, line: &str) -> bool {
    h.lines().iter().any(|l| l == line)
}
fn count_lines(h: &DelayHarness, line: &str) -> usize {
    h.lines().iter().filter(|l| l.as_str() == line).count()
}

// ── P2-23.1: the delay of N seconds measured (the done-when) ───────────────

/// The done-when: **delay of N seconds measured** — N = 20 (the P2-23.3
/// smoke's number; the clock is injected, the test takes microseconds).
///
/// Timeline (t0 = 1 s): START queued at t0; P1 emitted at t0; at
/// t0 + 20 s exactly the elapsed time EQUALS the delay → strictly
/// greater required → held (the START has not released either); one
/// nanosecond later both release — P1's measured delay is 20 s + 1 ns.
/// P2 (emitted at t0 + 20 s) measures the same at the next
/// post-20 s arrival. `get_active_delay` reads the configured 20.
#[test]
fn delay_of_20_seconds_measured() {
    let mut h = DelayHarness::new();
    h.setup_delayed("o", 20, 0);
    let t0 = 1_000_000_000u64;
    h.cmd_clock(&clock_cmd(t0));
    h.output_mut("o").unwrap().output_start();
    h.settle();

    // P1 at t0 (the START message is ahead of it — held too).
    h.emit("a", 0, 0, false);
    assert_eq!(h.deliveries("o").len(), 0);
    assert!(!has_line(&h, "plugin out o start"));

    // Exactly 20 s later: elapsed == delay → NOT released (strictly
    // greater — R72).
    h.cmd_clock(&clock_cmd(t0 + 20_000_000_000));
    h.emit("a", 1, 1, false);
    assert_eq!(h.deliveries("o").len(), 0, "elapsed == delay must hold");
    assert!(!has_line(&h, "plugin out o start"));

    // One nanosecond more: the START releases (the plugin start runs)
    // and P1 delivers — P1's delay measured: 20 s + 1 ns.
    h.cmd_clock(&clock_cmd(t0 + 20_000_000_001));
    h.emit("a", 2, 2, false);
    assert_eq!(h.deliveries("o").len(), 1);
    assert_eq!(
        h.deliveries("o")[0].pts,
        0,
        "P1 (the ts-t0 packet) delivers"
    );
    // Bug-2 pin: the record's payload is the callback-time copy — the
    // queued owner is dropped right after the callback returns, so the
    // bytes must already be in the record (the first emit's serial
    // fill, size 4).
    assert_eq!(
        h.deliveries("o")[0].payload,
        vec![1, 1, 1, 1],
        "the payload copy is intact after the owner's drop"
    );
    let measured_ns = (t0 + 20_000_000_001).wrapping_sub(t0);
    assert_eq!(measured_ns, 20_000_000_001);
    assert_eq!(h.output_mut("o").unwrap().get_active_delay(), 20);
    assert_eq!(h.output_mut("o").unwrap().state().delay_ns, 20_000_000_000);

    // P2 (ts = t0 + 20 s) measures the same: held at t0 + 40 s (elapsed
    // == delay), delivered one nanosecond later.
    h.cmd_clock(&clock_cmd(t0 + 40_000_000_000));
    h.emit("a", 3, 3, false);
    assert_eq!(h.deliveries("o").len(), 1, "P2 held at elapsed == delay");
    h.cmd_clock(&clock_cmd(t0 + 40_000_000_001));
    h.emit("a", 4, 4, false);
    assert_eq!(h.deliveries("o").len(), 2);
    assert_eq!(h.deliveries("o")[1].pts, 1, "P2 delivers");
    // The second emit's serial fill (the copy holds per-record bytes).
    assert_eq!(h.deliveries("o")[1].payload, vec![2, 2, 2, 2]);
}

// ── Q-9: the delayed stop needs a later packet ─────────────────────────────

/// Q-9: a delayed stop never completes without further packets (the
/// queue drains only on packet arrival — no timer). An hour passes
/// (simulated): nothing completes. When a packet arrives, the earlier
/// packet drains and the STOP releases with the STOP REQUEST's
/// timestamp (R73), not the release time.
#[test]
fn delayed_stop_never_completes_without_packets() {
    let mut h = DelayHarness::new();
    h.setup_delayed("o", 2, 0);
    h.cmd_clock(&clock_cmd(0));
    h.output_mut("o").unwrap().output_start();
    h.settle();
    h.cmd_clock(&clock_cmd(2_000_000_001));
    h.emit("a", 0, 0, false); // the START releases
    assert!(has_line(&h, "plugin out o start"));

    // Stop requested at 3 s: only the STOP message + "stopping".
    h.cmd_clock(&clock_cmd(3_000_000_000));
    h.cmd_stop(&stop_cmd("o"));
    h.settle();
    assert!(has_line(&h, "signal o stopping"));
    assert!(
        !h.lines().iter().any(|l| l.starts_with("plugin out o stop")),
        "Q-9: the delayed stop must not complete without a packet"
    );
    assert_eq!(h.output_mut("o").unwrap().state().queue_len, 2);

    // An hour passes (simulated clock) — no timer: still nothing.
    h.cmd_clock(&clock_cmd(3_600_000_000_000));
    h.settle();
    assert!(!h.lines().iter().any(|l| l.starts_with("plugin out o stop")));
    assert_eq!(h.output_mut("o").unwrap().state().queue_len, 2);

    // A later packet arrives: the earlier packet drains and the STOP
    // releases with the stop request's stamp (3 s).
    h.emit("a", 1, 1, false);
    assert_eq!(h.deliveries("o").len(), 1);
    assert!(
        has_line(&h, "plugin out o stop ts=3000000000"),
        "the plugin stop receives the STOP request's timestamp (R73)"
    );
}

// ── Q-8 + R74: the force-stop paths ────────────────────────────────────────

/// Q-8: force_stop of a delayed output (START released — capturing)
/// emits the `stop` signal TWICE: once from the core's
/// `end_data_capture` (the force branch) and once from the plugin's
/// autoend `end_data_capture` on the now-inactive output. The queue is
/// dropped, the plugin `stop` runs with ts = 0.
#[test]
fn force_stop_emits_stop_signal_twice() {
    let mut h = DelayHarness::new();
    h.setup_delayed("o", 2, 0);
    h.cmd_clock(&clock_cmd(0));
    h.output_mut("o").unwrap().output_start();
    h.settle();
    h.cmd_clock(&clock_cmd(2_000_000_001));
    h.emit("a", 0, 0, false); // the START releases (capturing)
    assert!(h.output_mut("o").unwrap().state().delay_capturing);

    h.cmd_force_stop(&force_stop_cmd("o"));
    h.settle();

    assert_eq!(
        count_lines(&h, "signal o stop code=0 last_error=-"),
        2,
        "Q-8: force_stop of a delayed output emits the stop signal twice"
    );
    assert!(has_line(&h, "plugin out o stop ts=0"));
    let st = h.output_mut("o").unwrap().state();
    assert!(!st.delay_active);
    assert!(!st.delay_capturing);
    assert_eq!(st.queue_len, 0, "the delay queue is dropped (R74)");
    assert_eq!(st.delay_ns, 0);
}

/// R74: force_stop BEFORE the delayed START released —
/// `call_stop = delay_capturing` is false → the plugin `stop` is
/// skipped (and with it Q-8's second signal — no autoend call). The
/// queue is still dropped.
#[test]
fn force_stop_before_start_release_skips_plugin_stop() {
    let mut h = DelayHarness::new();
    h.setup_delayed("o", 2, 0);
    h.cmd_clock(&clock_cmd(0));
    h.output_mut("o").unwrap().output_start();
    h.settle();
    // No packet arrives: the START is still queued, capturing false.
    assert!(!h.output_mut("o").unwrap().state().delay_capturing);

    h.cmd_force_stop(&force_stop_cmd("o"));
    h.settle();

    assert_eq!(
        count_lines(&h, "signal o stop code=0 last_error=-"),
        1,
        "no plugin autoend → no second stop signal"
    );
    assert!(
        !h.lines().iter().any(|l| l.starts_with("plugin out o stop")),
        "call_stop = delay_capturing = false → the plugin stop is skipped"
    );
    let st = h.output_mut("o").unwrap().state();
    assert_eq!(st.queue_len, 0);
    assert!(!st.delay_active);
}

// ── P2-23.2: PRESERVE / no-PRESERVE across a reconnect ─────────────────────

/// P2-23.2's done-when (test): while reconnecting with
/// `OBS_OUTPUT_DELAY_PRESERVE` the front entry is NOT released and
/// `active_delay_ns = now - front.ts` — the delay grows with the
/// outage (R72/R75); `delay_restart_refs` is 1 during the outage and 0
/// after the successful restart's `actual_start`; the buffer survives
/// and drains afterwards.
#[test]
fn preserve_grows_the_active_delay_with_the_outage() {
    let mut h = DelayHarness::new();
    h.setup_delayed("o", 2, OBS_OUTPUT_DELAY_PRESERVE);
    h.cmd_reconnect_cfg(&reconnect_cfg_cmd("o", 3, 1));
    h.cmd_clock(&clock_cmd(0));
    h.output_mut("o").unwrap().output_start();
    h.settle();
    h.cmd_clock(&clock_cmd(2_000_000_001));
    h.emit("a", 0, 0, false); // the START releases (capturing)
    assert!(h.output_mut("o").unwrap().state().delay_capturing);

    // The connection drops (R75: refs++, the queue + delay_active kept,
    // capturing cleared).
    h.cmd_signal_stop(&signal_stop_cmd("o", -5));
    h.settle();
    assert!(has_line(&h, "signal o reconnect timeout_sec=1"));
    let st = h.output_mut("o").unwrap().state();
    assert!(st.reconnecting);
    assert_eq!(st.refs, 1);
    assert!(!st.delay_capturing);

    // Outage packet at 6 s: the front (ts 2.000000001 s) is NOT
    // released; the active delay follows its age.
    h.cmd_clock(&clock_cmd(6_000_000_000));
    h.emit("a", 1, 1, false);
    let st = h.output_mut("o").unwrap().state();
    assert_eq!(st.delay_ns, 3_999_999_999, "now - front.ts (R72)");
    assert_eq!(h.output_mut("o").unwrap().get_active_delay(), 3);
    assert!(h.deliveries("o").is_empty(), "the front is not released");
    assert_eq!(st.queue_len, 2);

    // The outage ages further: the delay grows.
    h.cmd_clock(&clock_cmd(8_000_000_000));
    h.emit("a", 2, 2, false);
    assert_eq!(
        h.output_mut("o").unwrap().state().delay_ns,
        5_999_999_999,
        "the delay grows with the outage"
    );

    // The attempt succeeds (R62/R75): reconnect_success, capturing
    // restored, refs decremented, the buffer intact.
    h.cmd_fire();
    h.settle();
    assert!(has_line(&h, "signal o reconnect_success"));
    let st = h.output_mut("o").unwrap().state();
    assert!(!st.reconnecting);
    assert!(st.delay_capturing);
    assert_eq!(st.refs, 0);
    assert_eq!(st.queue_len, 3);

    // The buffer drains afterwards (the active delay stays grown until
    // the entries release — PRESERVE's point: no flush during the
    // outage): the front (elapsed 7.999... s > 5.999... s) delivers.
    h.cmd_clock(&clock_cmd(10_000_000_000));
    h.emit("a", 3, 3, false);
    assert_eq!(h.deliveries("o").len(), 1);
}

/// P2-23.2's other half: without PRESERVE the active delay stays at the
/// configured value while reconnecting, and the packets arriving during
/// the outage are consumed from the queue and dropped (not delivered —
/// R75); after the restart the buffer drains normally.
#[test]
fn no_preserve_keeps_delay_and_drops_outage_packets() {
    let mut h = DelayHarness::new();
    h.setup_delayed("o", 2, 0); // no PRESERVE
    h.cmd_reconnect_cfg(&reconnect_cfg_cmd("o", 3, 1));
    h.cmd_clock(&clock_cmd(0));
    h.output_mut("o").unwrap().output_start();
    h.settle();
    h.cmd_clock(&clock_cmd(2_000_000_001));
    h.emit("a", 0, 0, false);
    assert!(h.output_mut("o").unwrap().state().delay_capturing);

    h.cmd_signal_stop(&signal_stop_cmd("o", -5));
    h.settle();
    assert!(h.output_mut("o").unwrap().state().reconnecting);

    // Outage packet at 6 s: elapsed (3.999... s) > 2 s → the front
    // releases — but capturing is false → consumed-and-dropped.
    h.cmd_clock(&clock_cmd(6_000_000_000));
    h.emit("a", 1, 1, false);
    let st = h.output_mut("o").unwrap().state();
    assert_eq!(st.delay_ns, 2_000_000_000, "the delay stays configured");
    assert_eq!(h.output_mut("o").unwrap().get_active_delay(), 2);
    assert!(h.deliveries("o").is_empty(), "R75: dropped, not delivered");
    assert_eq!(st.queue_len, 1, "the front was consumed");

    h.cmd_fire();
    h.settle();
    assert!(has_line(&h, "signal o reconnect_success"));
    assert!(h.output_mut("o").unwrap().state().delay_capturing);

    // After the restart the buffer drains normally (elapsed 2.000000001 s).
    h.cmd_clock(&clock_cmd(8_000_000_001));
    h.emit("a", 2, 2, false);
    assert_eq!(h.deliveries("o").len(), 1);
}
