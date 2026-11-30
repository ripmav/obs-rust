//! P1-22.3: real-code thread tests (std threads) for the S-004
//! handler. The loom model (`signal_loom.rs`) proves no deadlock over
//! the modeled lock order; these run the **production** handler under
//! real threads for the Done-when case (connect from another thread
//! during an emit), the Q-2 remove_current-during-nested-emit case,
//! the WP-33 ADR contract (a typed guard outliving the handler's
//! destruction on another thread), and the WP-33 bug-fix round 2
//! lock-order contract (the per-signal lock is released before the
//! global pass — a global callback's nested emit of a second signal
//! must not deadlock against another thread parked mid-emit of it).
//!
//! Like `signal_proc.rs` this is a dedicated binary: the callbacks
//! are `extern "C"` fns with process-global counters, with distinct
//! data tokens per test so the (cb, data) dedupe (R21) never
//! conflates tests.

use std::ffi::c_void;
use std::ptr::with_exposed_provenance;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, mpsc};

use obs_signal::calldata::{Calldata, calldata_get_int, calldata_set_int};
use obs_signal::signal::{
    SignalHandler, signal_handler_add, signal_handler_cb_count, signal_handler_connect,
    signal_handler_connect_gen, signal_handler_connect_global, signal_handler_create,
    signal_handler_destroy, signal_handler_disconnect_gen, signal_handler_is_dead,
    signal_handler_remove_current, signal_handler_signal,
};
use obs_signal::typed::{Signal, SignalArgs};

/// Distinct, stable, non-null `data` identity tokens (never
/// dereferenced) — same helper as `signal_proc.rs`.
fn data_token(n: usize) -> *mut c_void {
    with_exposed_provenance::<c_void>(n).cast_mut()
}

/// `data` carries `handler.as_ptr()` for the emit.
fn handler_data(h: &SignalHandler) -> *mut c_void {
    h as *const SignalHandler as *mut c_void
}

// ── T1: connect from another thread during an emit (Done-when) ───────

static T1_RAN: AtomicUsize = AtomicUsize::new(0);
static T1_RAN2: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn t1_cb(_d: *mut c_void, _p: *mut Calldata) {
    T1_RAN.fetch_add(1, SeqCst);
}
unsafe extern "C" fn t1_cb2(_d: *mut c_void, _p: *mut Calldata) {
    T1_RAN2.fetch_add(1, SeqCst);
}

/// The P1-22.3 Done-when case on the production handler: one thread
/// emits while another connects (and disconnects) a second callback
/// on the same signal. Deadlock = the join would hang; the exact
/// counts pin that the always-connected callback runs once per emit
/// and the transient one is cleaned up (Q-1: it is reached in the
/// emits it lands in, then erased).
#[test]
fn connect_during_emit() {
    let h = signal_handler_create();
    assert!(signal_handler_add(&h, "void s()"));
    signal_handler_connect(&h, "s", t1_cb, data_token(0x1000));

    // `thread::scope` joins at the end: after it returns, the
    // connect/disconnect loop is fully done.
    std::thread::scope(|s| {
        s.spawn(|| {
            // `h` is borrowed for the scope only (the handler is
            // `Sync` per ADR 0002 Amendment 1). The transient uses the
            // generation identity (`connect_gen`/`disconnect_gen`, a
            // plain `u64`) rather than the C `(cb, data)` fn-pointer
            // identity: Miri gives each function-item coercion a
            // different address, so `fn_addr_eq` never matches there
            // and the transient would never be erased (the C-identity
            // path is covered by the `#[cfg(not(miri))]` vectors in
            // `signal_proc.rs`).
            let h: &SignalHandler = &h;
            for _ in 0..200 {
                let generation = signal_handler_connect_gen(h, "s", t1_cb2, data_token(0x2000));
                signal_handler_disconnect_gen(h, "s", generation);
            }
        });
        let mut cd = Calldata::init();
        for _ in 0..200 {
            signal_handler_signal(&h, "s", &mut cd);
        }
    });

    assert_eq!(
        T1_RAN.load(SeqCst),
        200,
        "the always-connected cb ran once per emit"
    );
    // Non-deterministic (Q-1: the transient cb runs only in the emits
    // it is connected during) — read for the log, not asserted.
    let _ = T1_RAN2.load(SeqCst);
    assert_eq!(
        signal_handler_cb_count(&h, "s"),
        Some(1),
        "the transient cb was cleaned up"
    );
    assert!(!signal_handler_destroy(&h), "refs 1 → 0: destroyed");
}

// ── T2: remove_current during a nested emit (S-004 Q-2) ───────────────

static T2_F_RAN: AtomicUsize = AtomicUsize::new(0);
static T2_G_RAN: AtomicUsize = AtomicUsize::new(0);
static T2_U_RAN: AtomicUsize = AtomicUsize::new(0);

/// `g`'s callback: removes **itself** (the current callback of the
/// emitting thread).
unsafe extern "C" fn t2_cb_g(_d: *mut c_void, _p: *mut Calldata) {
    T2_G_RAN.fetch_add(1, SeqCst);
    signal_handler_remove_current();
}

/// `f`'s callback: emits `g` (nested), then calls
/// `remove_current` for itself. Q-2: the nested emit's return
/// **cleared** the thread's current callback (it is not restored), so
/// this must be a no-op — `f`'s entry survives.
unsafe extern "C" fn t2_cb_f(data: *mut c_void, _p: *mut Calldata) {
    T2_F_RAN.fetch_add(1, SeqCst);
    // SAFETY: test — `data` carries `handler.as_ptr()` (registered above).
    let h: &SignalHandler = unsafe { &*(data as *const SignalHandler) };
    let mut cd = Calldata::init();
    signal_handler_signal(h, "g", &mut cd);
    signal_handler_remove_current();
}

unsafe extern "C" fn t2_cb_u(_d: *mut c_void, _p: *mut Calldata) {
    T2_U_RAN.fetch_add(1, SeqCst);
}

/// Q-2 under real threads: the f→g nested-emit scenario runs on the
/// test thread while a second thread hammers an unrelated signal on
/// the same handler (handler-lock contention). The thread-local
/// current-cb record is per thread, and the nested emit's return
/// clears (not restores) it — so `g`'s self-removal erases `g`'s
/// entry and `f`'s own `remove_current` is a no-op.
#[test]
fn remove_current_q2_nested_emit() {
    let h = signal_handler_create();
    assert!(signal_handler_add(&h, "void f()"));
    assert!(signal_handler_add(&h, "void g()"));
    assert!(signal_handler_add(&h, "void u()"));
    signal_handler_connect(&h, "f", t2_cb_f, handler_data(&h));
    signal_handler_connect(&h, "g", t2_cb_g, data_token(0x3000));
    signal_handler_connect(&h, "u", t2_cb_u, data_token(0x4000));

    std::thread::scope(|s| {
        s.spawn(|| {
            // `h` is borrowed for the scope only (the handler is
            // `Sync` per ADR 0002 Amendment 1).
            let h: &SignalHandler = &h;
            let mut cd = Calldata::init();
            for _ in 0..50 {
                signal_handler_signal(h, "u", &mut cd);
            }
        });
        let mut cd = Calldata::init();
        signal_handler_signal(&h, "f", &mut cd);
    });

    assert_eq!(T2_F_RAN.load(SeqCst), 1, "cb_f ran once");
    assert_eq!(T2_G_RAN.load(SeqCst), 1, "cb_g ran once and removed itself");
    assert_eq!(
        T2_U_RAN.load(SeqCst),
        50,
        "the other thread's emits were unaffected"
    );
    assert_eq!(signal_handler_cb_count(&h, "g"), Some(0), "cb_g was erased");
    assert_eq!(
        signal_handler_cb_count(&h, "f"),
        Some(1),
        "Q-2: cb_f's remove_current was a no-op (cleared, not restored)"
    );

    // Second emit: cb_f runs again; cb_g stays gone.
    let mut cd = Calldata::init();
    signal_handler_signal(&h, "f", &mut cd);
    assert_eq!(T2_F_RAN.load(SeqCst), 2);
    assert_eq!(T2_G_RAN.load(SeqCst), 1);
    assert!(!signal_handler_destroy(&h), "refs 1 → 0: destroyed");
}

// ── T3: destroy the handler while a typed guard is alive (WP-33 ADR) ──

/// The P1-23 typed arguments of the T3 signal (one int, S-002 layout).
/// `Copy` so the zero-allocation `Signal` handle is `Copy` too (the T4
/// emitter thread needs a second copy of the same handle).
#[derive(Clone, Copy)]
struct I32Args(i64);

impl SignalArgs for I32Args {
    fn name() -> &'static str {
        "i32s"
    }
    fn decl() -> &'static str {
        "void i32s(int v)"
    }
    fn write(&self, cd: &mut Calldata) {
        calldata_set_int(cd, b"v", self.0);
    }
    fn read(cd: &Calldata) -> Self {
        I32Args(calldata_get_int(cd, b"v").unwrap_or(0))
    }
}

/// Reachable at exit so the leaked handler is not a Miri leak (the
/// same pattern as the `typed` tests' `DROP_HANDLER`).
static T3_HANDLER: std::sync::Mutex<Option<&'static SignalHandler>> = std::sync::Mutex::new(None);
static T3_RAN: AtomicUsize = AtomicUsize::new(0);

/// The WP-33 ADR contract (ADR 0002 Amendment 1) across threads: a
/// `Connection` guard lives on thread B while the handler is
/// destroyed on the main thread. The guard's emit before the destroy
/// runs; everything after (emit, connect, drop) is a documented
/// no-op on the dead handler, and the closure box is still freed
/// exactly once by the drop.
#[test]
fn destroy_handler_while_guard_alive() {
    let h: &'static SignalHandler = Box::leak(signal_handler_create());
    *T3_HANDLER.lock().unwrap() = Some(h);
    assert!(signal_handler_add(h, I32Args::decl()));
    let sig = Signal::<I32Args>::new(h);

    let (connected_tx, connected_rx) = mpsc::channel();
    let (destroyed_tx, destroyed_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let th = std::thread::spawn(move || {
        let sig = Signal::<I32Args>::new(h);
        let conn = sig.connect(|_| {
            T3_RAN.fetch_add(1, SeqCst);
        });
        connected_tx.send(()).unwrap();
        destroyed_rx.recv().unwrap();
        // The handler is dead here and the guard is still alive:
        sig.emit(&I32Args(1)); // no-op (dead handler)
        let conn2 = sig.connect(|_| {
            T3_RAN.fetch_add(1, SeqCst);
        }); // no-op (dead handler)
        drop(conn2); // inert generation: disconnect no-op, box freed once
        drop(conn); // disconnect on the dead handler: no-op, box freed once
        done_tx.send(()).unwrap();
    });
    connected_rx.recv().unwrap();

    sig.emit(&I32Args(7)); // guard alive, handler alive: the guard runs
    assert_eq!(T3_RAN.load(SeqCst), 1);
    assert!(!signal_handler_destroy(h), "refs 1 → 0: destroyed");
    assert!(signal_handler_is_dead(h));
    destroyed_tx.send(()).unwrap();
    done_rx.recv().unwrap();
    th.join().unwrap();

    assert_eq!(
        T3_RAN.load(SeqCst),
        1,
        "post-destroy emits/connections are no-ops"
    );
}

// ── T4: drop a typed guard from another thread mid-emit (WP-33-B1) ────

/// Regression for WP-33-B1 (the Miri-proven use-after-free): a
/// connection's guard is dropped from **another** thread while the
/// emitting thread is inside that connection's callback. Before the fix
/// `signal_handler_signal` did not hold the per-signal lock across the
/// callback pass (each `cb_count`/`cb_at` took it briefly), so the
/// cross-thread `signal_handler_disconnect_gen` marked the entry and
/// returned while the emitter was still inside (or about to make) the
/// trampoline call, and the drop freed the closure box mid-call (Miri:
/// "Undefined Behavior: Data race detected between (1) retag write …
/// and (2) retag read … at signal.rs").
///
/// After the fix the emit holds the per-signal re-entrant lock for the
/// whole pass (C signal.c:298-321), so the cross-thread disconnect
/// blocks until the pass ends and the box is freed only after the last
/// invocation.
///
/// Deterministic (no sleeps): B's closure signals "running" over a
/// channel and blocks on a condvar gate; the drop thread drops B's
/// guard mid-emit; the gate is released afterwards.
static T4_A_RAN: AtomicUsize = AtomicUsize::new(0);
static T4_B_RAN: AtomicUsize = AtomicUsize::new(0);

#[test]
fn drop_connection_cross_thread_mid_emit() {
    let h = signal_handler_create();
    assert!(signal_handler_add(&h, I32Args::decl()));
    let sig = Signal::<I32Args>::new(&h);

    let (b_running_tx, b_running_rx) = mpsc::channel();
    let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));

    let _conn_a = sig.connect(|_| {
        T4_A_RAN.fetch_add(1, SeqCst);
    });
    let gate_b = gate.clone();
    let conn_b = sig.connect(move |_| {
        T4_B_RAN.fetch_add(1, SeqCst);
        b_running_tx.send(()).unwrap();
        let (m, c) = &*gate_b;
        let released = m.lock().unwrap();
        drop(c.wait_while(released, |&mut r| !r));
    });

    std::thread::scope(|s| {
        // T: the emitter. Post-fix it holds the signal lock for the
        // whole pass (and B blocks on the gate inside it).
        let t = s.spawn(move || {
            sig.emit(&I32Args(1));
        });
        // B is running and blocked inside its closure: the emit pass is
        // in progress. Drop B's guard from the drop thread — its
        // disconnect must not free the closure box before the in-flight
        // call has finished.
        b_running_rx.recv().unwrap();
        let (dropped_tx, dropped_rx) = mpsc::channel();
        let d = s.spawn(move || {
            drop(conn_b);
            dropped_tx.send(()).unwrap();
        });
        // Release B's closure so the pass can finish. (The drop thread
        // may already be blocked on the signal lock the emitter holds;
        // it can only proceed once the pass ends.)
        let (m, c) = &*gate;
        {
            let mut released = m.lock().unwrap();
            *released = true;
        }
        c.notify_all();
        dropped_rx.recv().unwrap(); // the drop completed (no hang, no UB)
        t.join().unwrap();
        d.join().unwrap();
    });

    assert_eq!(T4_A_RAN.load(SeqCst), 1, "A ran once in the emit");
    assert_eq!(
        T4_B_RAN.load(SeqCst),
        1,
        "B ran once before its guard dropped"
    );
    // B's entry is disconnected: the next emit runs only A.
    sig.emit(&I32Args(2));
    assert_eq!(T4_A_RAN.load(SeqCst), 2, "A still connected");
    assert_eq!(
        T4_B_RAN.load(SeqCst),
        1,
        "B disconnected by the cross-thread drop"
    );
    assert!(!signal_handler_destroy(&h), "refs 1 → 0: destroyed");
}

// ── T5: global callback's nested emit of a second signal (WP-33-R2) ──

/// Regression for the WP-33 over-hold (bug-fix round 2): the emit must
/// release the per-signal lock **before** the global pass (C
/// signal.c:321 → :323). Before the fix the guard was alive until
/// function end, so this exact scenario deadlocked (C handles it):
/// T_B's emit of `b1s` parks in its callback inside the per-signal
/// pass (holding b1s's lock); T_A's emit of `a1s` reaches the global
/// pass, whose callback nested-emits `b1s` — T_A holds the global lock
/// and wants b1s's, while T_B holds b1s's and wants the global lock
/// for its own global pass.
///
/// Deterministic (flags + condvar gates + mpsc, no sleeps-as-sync) and
/// **bounded**: every hand-off waits with a deadline, so a regression
/// panics (fails the test) instead of hanging CI. The handler is
/// leaked into a static (T3's pattern) so an in-flight emit can never
/// race a dropped handler if a wait times out.
static T5_HANDLER: std::sync::Mutex<Option<&'static SignalHandler>> = std::sync::Mutex::new(None);
static T5_B_PARKED: AtomicBool = AtomicBool::new(false);
static T5_A_PARKED: AtomicBool = AtomicBool::new(false);
static T5_GA_STARTED: AtomicBool = AtomicBool::new(false);
static T5_GA_FIRED: AtomicBool = AtomicBool::new(false);
static T5_A1_RAN: AtomicUsize = AtomicUsize::new(0);
static T5_B1_RAN: AtomicUsize = AtomicUsize::new(0);
static T5_GATE_A: (std::sync::Mutex<bool>, std::sync::Condvar) =
    (std::sync::Mutex::new(false), std::sync::Condvar::new());
static T5_GATE_B: (std::sync::Mutex<bool>, std::sync::Condvar) =
    (std::sync::Mutex::new(false), std::sync::Condvar::new());

/// Bounded wait for a flag: a regressing deadlock must fail the test,
/// not hang CI.
fn t5_wait_flag(f: &AtomicBool, what: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !f.load(SeqCst) {
        if std::time::Instant::now() >= deadline {
            panic!("T5: {what}: no progress within 10 s (deadlock?)");
        }
        std::thread::yield_now();
    }
}

/// Bounded wait for a channel message (`try_recv` polling, 10 s).
fn t5_wait_msg(rx: &mut mpsc::Receiver<()>, what: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match rx.try_recv() {
            Ok(()) => return,
            Err(mpsc::TryRecvError::Disconnected) => panic!("T5: {what}: the sender thread died"),
            Err(mpsc::TryRecvError::Empty) => {
                if std::time::Instant::now() >= deadline {
                    panic!("T5: {what}: no progress within 10 s (deadlock?)");
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

fn t5_wait_gate(g: &'static (std::sync::Mutex<bool>, std::sync::Condvar)) {
    let (m, c) = g;
    let r = m.lock().unwrap();
    drop(c.wait_while(r, |&mut b| !b));
}

fn t5_release_gate(g: &'static (std::sync::Mutex<bool>, std::sync::Condvar)) {
    *g.0.lock().unwrap() = true;
    g.1.notify_all();
}

/// `a1s` callback: park until released (inside the per-signal pass).
unsafe extern "C" fn t5_a1_cb(_d: *mut c_void, _p: *mut Calldata) {
    T5_A1_RAN.fetch_add(1, SeqCst);
    T5_A_PARKED.store(true, SeqCst);
    t5_wait_gate(&T5_GATE_A);
}

/// `b1s` callback: only the first run parks; the nested emit's re-run
/// does not (B1_RAN distinguishes them).
unsafe extern "C" fn t5_b1_cb(_d: *mut c_void, _p: *mut Calldata) {
    if T5_B1_RAN.fetch_add(1, SeqCst) == 0 {
        T5_B_PARKED.store(true, SeqCst);
        t5_wait_gate(&T5_GATE_B);
    }
}

/// Global callback (runs on every emit, as in C): fires once, emitting
/// `b1s` nested while its thread holds the global lock.
unsafe extern "C" fn t5_ga_cb(d: *mut c_void, _sig: *const u8, p: *mut Calldata) {
    if T5_GA_FIRED.swap(true, SeqCst) {
        return;
    }
    T5_GA_STARTED.store(true, SeqCst);
    // SAFETY: `d` is the handler pointer registered above; `p` is the
    // live outer calldata (shared with the nested emit, as in C).
    let h = unsafe { &*(d as *const SignalHandler) };
    // SAFETY: `p` is the live outer calldata (the emit hands it to the
    // global callback, as in C). Reused by the nested emit, as in C.
    let params = unsafe { &mut *p };
    signal_handler_signal(h, "b1s", params);
}

#[test]
fn global_cb_nested_emit_two_signals() {
    let h: &'static SignalHandler = Box::leak(signal_handler_create());
    *T5_HANDLER.lock().unwrap() = Some(h);
    assert!(signal_handler_add(h, "void a1s()"));
    assert!(signal_handler_add(h, "void b1s()"));
    let data = h as *const SignalHandler as *mut c_void;
    signal_handler_connect(h, "a1s", t5_a1_cb, data_token(0x5100));
    signal_handler_connect(h, "b1s", t5_b1_cb, data_token(0x5200));
    signal_handler_connect_global(h, t5_ga_cb, data);

    // Detached (not scoped): a regressing over-hold would deadlock the
    // emit threads, and a scoped join would hang CI with it — the
    // bounded waits below fail the test instead, and the leaked
    // handler keeps the in-flight emits valid. T_A is spawned first
    // but parks until T_B has parked (the waits below), so T_B always
    // holds b1s's lock when T_A enters its global pass.
    let (a_done_tx, mut a_done_rx) = mpsc::channel();
    let t_a = std::thread::spawn(move || {
        let mut cd = Calldata::init();
        signal_handler_signal(h, "a1s", &mut cd);
        let _ = a_done_tx.send(());
    });
    let (b_done_tx, mut b_done_rx) = mpsc::channel();
    let t_b = std::thread::spawn(move || {
        let mut cd = Calldata::init();
        signal_handler_signal(h, "b1s", &mut cd);
        let _ = b_done_tx.send(());
    });

    t5_wait_flag(
        &T5_B_PARKED,
        "T_B parked in b1s's callback (holding b1s's per-signal lock)",
    );
    t5_wait_flag(&T5_A_PARKED, "T_A parked in a1s's callback");
    t5_release_gate(&T5_GATE_A);
    // T_A: per-signal pass done, in the global pass (global lock
    // held), running ga_cb's nested emit of b1s — it wants b1s's
    // per-signal lock, which T_B holds in its parked callback.
    t5_wait_flag(
        &T5_GA_STARTED,
        "ga_cb started the nested b1s emit (holding the global lock)",
    );
    // C parity: releasing GATE_B lets T_B finish its pass and free
    // b1s's lock **before** it wants the global lock — T_A proceeds.
    // An over-hold keeps the lock to T_B's function end: T_B needs the
    // global lock (held by T_A) to finish → cycle → the waits below
    // time out and the test fails.
    t5_release_gate(&T5_GATE_B);
    t5_wait_msg(&mut a_done_rx, "T_A's emit returned");
    t5_wait_msg(&mut b_done_rx, "T_B's emit returned");
    t_a.join().unwrap();
    t_b.join().unwrap();

    assert_eq!(T5_A1_RAN.load(SeqCst), 1, "a1s's callback ran once");
    assert_eq!(
        T5_B1_RAN.load(SeqCst),
        2,
        "b1s ran in T_B's emit and again in T_A's nested emit"
    );
    assert!(!signal_handler_destroy(h), "refs 1 → 0: destroyed");
}
