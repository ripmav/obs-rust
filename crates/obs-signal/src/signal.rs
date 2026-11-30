//! Signal handlers: named events with typed parameters (S-004;
//! `libobs/callback/signal.c`).
//!
//! All APIs take `&self` (interior mutability) so that a callback can call
//! any of this API on the same handler mid-emit (S-004-R44) by stashing
//! `handler.as_ptr()` in its `data` and recovering a shared reference —
//! the C reference does the same with raw pointers.
//!
//! Lock shape (as in C): each list is a plain field guarded by its own
//! `ReentrantMutex<()>` (signal / global) or `Mutex<()>` (handler).
//! The per-signal lock is **held for the whole callback pass** (C
//! signal.c:298-321 — the callbacks run at :305 under it) and released
//! before the global lock is taken (C :321 → :323). No *Rust borrow*
//! of a list is held across a callback invocation (each list access
//! derives a fresh borrow and releases it, the emit copies the callable
//! fields out before the call, and the per-signal lock lives in its own
//! `Box` allocation so its guard's reference is disjoint from the
//! `Signal` state — S-004 §9), so nested re-entrancy (R50) is
//! well-defined and Miri-clean.
//!
//! # Threads (P1-22.3): the lock order, verified
//!
//! The structure above is kept as in C (per-signal recursive lock,
//! handler lock, global-callbacks recursive lock) with **one verified
//! lock-order rule** (WP-36): a global callback's nested emit takes
//! the handler lock (signal lookup) and the per-signal lock while the
//! outer global pass holds the global lock — `global → handler/signal`.
//! The deferred free (refs → 0: `destroy` and the emit epilogue's
//! `maybe_free_dead`) therefore clears the two lists in **two
//! non-nested critical sections** — handler list under the handler
//! lock, then global list under the global lock, never holding both:
//! a nested `handler → global` hold would invert the order above and
//! deadlock (the loom model found it; the `emitting` counter alone
//! does not exclude it — the emit check is a stale load, not atomic
//! with the lock acquisitions). The handler lock is always taken alone
//! (released before any other lock, as in C `getsignal_locked`); the
//! per-signal lock is held for the whole callback pass (C
//! signal.c:298-321) and released before the global lock is acquired
//! (C :321 → :323), so per-signal and global are never held together on
//! the emit path (an over-hold of the per-signal lock to function end
//! deadlocks against a global callback's nested emit of another signal
//! while a third emit of it is in progress — the WP-33 bug-fix round 2
//! fix; the two-signal loom model and the
//! `global_cb_nested_emit_two_signals` regression test pin it). A
//! signal callback's nested emit of a *different* signal nests
//! per-signal locks in call order — the same exposure as C (a callback
//! running at signal.c:305 under its signal's mutex may take another
//! signal's mutex); the loom model's signal callbacks do not nest, so
//! that case stays unmodeled, and C carries the same one.
//!
//! Verification: `tests/signal_loom.rs` model-checks this exact lock
//! structure with loom (connect / disconnect from another thread
//! during an emit, destroy while an emit with a re-emitting global
//! callback is in progress, and the two-signal global-callback nested
//! emit against a concurrent emit of the nested signal — no deadlock
//! over every interleaving).
//! **Documented deviation:** `parking_lot::ReentrantMutex` is
//! invisible to loom (it models `std::sync`/`loom` primitives), so the
//! model is a test double that mirrors the production lock points 1:1
//! (same locks, same order, recursive re-take = the holder keeps it)
//! — not the production handler itself. `tests/signal_threads.rs`
//! runs the production handler under real std threads for the same
//! scenarios (incl. the Done-when connect-during-emit case and the
//! S-004 Q-2 remove_current-during-nested-emit case).
//!
//! Safe deviations from the C reference (documented, all "safer than C"):
//! - A handler whose refs reach 0 is marked dead and its lists are
//!   cleared when no emit is in progress (or, if one is, when the
//!   outermost emit finishes — the emit side is then safe where C would
//!   dereference freed memory). Destroying a handler **while an emit of
//!   it is running** is nevertheless forbidden by the caller contract
//!   (ADR 0002 Amendment 1): the guard side is not covered by the
//!   deferred free — a typed guard dropped after such a destroy bails in
//!   `find_signal` on `dead` without marking its entry, and the drop
//!   then frees the closure box while the in-flight emit may still
//!   invoke it (the same UAF class as WP-33-B1, via the destroy path).
//! - `signal_handler_remove_current` resolves the stored
//!   `(handler, signal index, cb index, generation)` instead of a raw
//!   pointer into darray memory (C is UB after a realloc/free; the
//!   generation check makes this well-defined while reproducing Q-2).
//! - `connect_ref` on a nonexistent signal logs (S-004-R20) and leaves
//!   `refs` unchanged (balanced; the C reference may leak a ref there).
//! - `SignalHandler` is `Sync` (explicit `unsafe impl`, see the SAFETY
//!   comment after the struct), so shared references and the typed
//!   handles (P1-23, ADR 0002 Amendment 1) cross threads. It is not
//!   `Send` (its `data` payloads are opaque C memory): keep the
//!   `Box<SignalHandler>` on its creating thread and share `Signal` /
//!   `Connection` handles instead.

use std::cell::Cell;
use std::cell::UnsafeCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::NonNull;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};

use parking_lot::ReentrantMutex;

use crate::calldata::Calldata;
use crate::decl::{Decl, parse_decl};

/// `signal_callback_t`: `void (*cb)(void *data, calldata_t *params)`.
pub type SignalCallback = unsafe extern "C" fn(data: *mut c_void, params: *mut Calldata);
/// `global_signal_callback_t`.
pub type GlobalSignalCallback =
    unsafe extern "C" fn(data: *mut c_void, signal: *const u8, params: *mut Calldata);

// ── Thread-local "current callback" (S-004 §4) ──────────────────────────

#[derive(Clone, Copy)]
struct Current {
    handler: NonNull<SignalHandler>,
    sig_idx: usize,
    entry: usize,
    generation: u64,
}

#[derive(Clone, Copy)]
struct CurrentGlobal {
    handler: NonNull<SignalHandler>,
    entry: usize,
    generation: u64,
}

thread_local! {
    /// The Cb currently running on this thread (or none). Q-2: cleared
    /// after *any* callback returns, including nested ones.
    static CURRENT_CB: Cell<Option<Current>> = const { Cell::new(None) };
    static CURRENT_GLOBAL: Cell<Option<CurrentGlobal>> = const { Cell::new(None) };
}

// ── Records ─────────────────────────────────────────────────────────────

// The `Vec<Box<…>>` below is deliberate (clippy::vec_box): each entry's
// allocation must survive Vec reallocations so that (a) entries appended
// during an emit stay reachable by index (Q-1), (b) `*mut Signal` stays
// valid while the handler lock is released (S-004 §7), and (c) the
// thread-local current-cb (handler, index, generation) stays resolvable.
#[allow(clippy::vec_box)]
struct Cb {
    cb: SignalCallback,
    data: *mut c_void,
    remove: bool,
    keep_ref: bool,
    generation: u64,
}

struct GlobalCb {
    cb: GlobalSignalCallback,
    data: *mut c_void,
    signaling: u32,
    remove: bool,
    generation: u64,
}

#[allow(clippy::vec_box)]
struct Signal {
    /// NUL-terminated: the C boundary (`global_signal_callback_t`'s
    /// `const char *signal`) hands this pointer to C readers.
    name: CString,
    /// `Vec<Box<Cb>>`: each entry's allocation is stable across pushes
    /// (Q-1 append-during-emit). Guarded by `lock`.
    cbs: Vec<Box<Cb>>,
    /// RECURSIVE lock (S-004-R50); guards `cbs` and `signalling`.
    ///
    /// In a **separate `Box` allocation** (not an inline field): the
    /// emit holds its guard across the whole callback pass (C
    /// signal.c:298-321), and a `ReentrantMutexGuard` keeps a `&` to
    /// the lock itself. If the lock were inline, a cross-thread
    /// disconnect's `&mut *sp` — the whole-`Signal` unique retag it
    /// takes *before* it blocks on the lock — would invalidate that
    /// reference's stacked-borrows tag, and the guard's drop would use
    /// the dead tag (WP-33-B1, the Miri-proven drop UAF). With the
    /// lock in its own allocation, whole-`Signal` retags never touch
    /// it, so the guard can be held across the pass.
    lock: Box<ReentrantMutex<()>>,
    /// Boolean, **not** a counter (Q-3).
    signalling: bool,
}

#[allow(clippy::vec_box)]
struct HandlerState {
    /// Insertion order; looked up by name. The `UnsafeCell` is the
    /// documented escape hatch for mutating through `&self` while the
    /// handler lock is held (stacked-borrows-clean).
    #[allow(clippy::vec_box)]
    signals: UnsafeCell<Vec<Box<Signal>>>,
}

#[allow(clippy::vec_box)]
struct GlobalState {
    /// Guarded by `SignalHandler::global_lock`.
    #[allow(clippy::vec_box)]
    globals: UnsafeCell<Vec<Box<GlobalCb>>>,
}

struct Inner {
    /// Non-recursive handler lock (S-004 §7: never held while callbacks
    /// run); guards `state`.
    handler_lock: Mutex<()>,
    state: HandlerState,
    /// RECURSIVE global lock (held during the global pass of an emit);
    /// guards `globals`.
    global_lock: ReentrantMutex<()>,
    globals: GlobalState,
    /// S-004 refs; starts at 1 (SeqCst per S-004 §11).
    refs: AtomicUsize,
    /// Generation counter for Cb/GlobalCb records.
    generation: AtomicU64,
    /// Emits in progress on this handler. Used to defer freeing of a
    /// dead handler (module docs).
    emitting: AtomicUsize,
    /// Refs reached 0 (destroyed).
    dead: AtomicBool,
}

/// `signal_handler_t` (opaque in C).
pub struct SignalHandler {
    inner: Inner,
}

// SAFETY: every piece of shared mutable state is mutex-guarded and all
// `UnsafeCell` accesses happen under their lock: the handler lock
// guards the signal list (never held across a callback), each signal's
// re-entrant lock guards its callbacks and `signalling`, the global
// lock guards the globals (S-004 §7); the ref/generation/emitting
// counters are `SeqCst` atomics. The thread-local current-cb record is
// dereferenced only by the emitting thread while its handler borrow is
// alive. Inherited caller contract (as in the C reference): do not
// destroy the handler (`refs` → 0) while a `connect` of it is in
// flight on another thread — the typed `Signal`/`Connection` guards
// (P1-23) make the common orderings safe (ADR 0002 Amendment 1).
unsafe impl Sync for SignalHandler {}

// ── List helpers (fresh borrow per call; never held across a callback) ──

unsafe fn cb_count(sp: *const Signal) -> usize {
    // SAFETY: `sp` is live (caller contract); the re-entrant lock is taken here.
    let _g = unsafe { (*sp).lock.lock() };
    // SAFETY: `sp` is live; only `cbs` is read — never the immutable `name`
    // that other threads' `find_signal` reads under the handler lock.
    unsafe { (*sp).cbs.len() }
}

unsafe fn cb_mark(sp: *mut Signal, i: usize, generation: u64) -> bool {
    // SAFETY: `sp` is live; the re-entrant lock is taken here (re-taken by
    // the emit thread that calls this from a callback).
    let _g = unsafe { (*sp).lock.lock() };
    // SAFETY: `sp` is live; field-level mutable access to `cbs` only — not a
    // whole-`Signal` `&mut *sp`, which would retag the immutable `name` and
    // race another thread's `find_signal` name read (handler lock).
    let cbs = unsafe { &mut (*sp).cbs };
    if i < cbs.len() && cbs[i].generation == generation {
        cbs[i].remove = true;
        true
    } else {
        false
    }
}

// ── S-004-R01/R02: lifecycle ────────────────────────────────────────────

/// S-004-R01: `signal_handler_create` — `refs == 1`, no signals/globals.
#[must_use]
pub fn signal_handler_create() -> Box<SignalHandler> {
    Box::new(SignalHandler {
        inner: Inner {
            handler_lock: Mutex::new(()),
            state: HandlerState {
                signals: UnsafeCell::new(vec![]),
            },
            global_lock: ReentrantMutex::new(()),
            globals: GlobalState {
                globals: UnsafeCell::new(vec![]),
            },
            refs: AtomicUsize::new(1),
            generation: AtomicU64::new(1),
            emitting: AtomicUsize::new(0),
            dead: AtomicBool::new(false),
        },
    })
}

/// S-004-R02: decrements `refs`; frees everything only when it reaches 0.
/// Returns `true` if the handler is still alive (and fully usable).
#[must_use]
pub fn signal_handler_destroy(h: &SignalHandler) -> bool {
    if h.inner.refs.fetch_sub(1, SeqCst) == 1 {
        h.inner.destroy();
        false
    } else {
        true
    }
}

impl Inner {
    /// Free the state, but only when no emit is in progress; otherwise
    /// mark dead (the outermost emit's epilogue clears the lists).
    fn destroy(&self) {
        if self.emitting.load(SeqCst) == 0 {
            // The two free halves are **not** nested (the handler lock
            // is released before the global lock is taken): a global
            // callback's nested emit holds the global lock for its pass
            // while re-taking the handler lock for its signal lookup —
            // holding the handler lock across the global-lock
            // acquisition here would be the inverse order and can
            // deadlock (found by the loom model, tests/signal_loom.rs,
            // WP-36).
            let _hl = self.handler_lock.lock().unwrap();
            // SAFETY: drop path — the handler lock is held (checked above); the `UnsafeCell` access is exclusive.
            unsafe { (*self.state.signals.get()).clear() };
            drop(_hl);
            let _gl = self.global_lock.lock();
            // SAFETY: drop path — the globals list is guarded by the global lock (the handler lock was released above); the `UnsafeCell` access is exclusive.
            unsafe { (*self.globals.globals.get()).clear() };
        }
        self.dead.store(true, SeqCst);
    }

    fn maybe_free_dead(&self) {
        if self.emitting.fetch_sub(1, SeqCst) == 1 && self.dead.load(SeqCst) {
            // Same non-nested free order as `destroy` (see there).
            let _hl = self.handler_lock.lock().unwrap();
            // SAFETY: drop path — the handler lock is held (checked above); the `UnsafeCell` access is exclusive.
            unsafe { (*self.state.signals.get()).clear() };
            drop(_hl);
            let _gl = self.global_lock.lock();
            // SAFETY: drop path — the globals list is guarded by the global lock (the handler lock was released above); the `UnsafeCell` access is exclusive.
            unsafe { (*self.globals.globals.get()).clear() };
        }
    }
}

// ── S-004-R10–R12: declaring signals ───────────────────────────────────

/// S-004-R10/R11: add a signal from its declaration (S-003).
#[must_use]
pub fn signal_handler_add(h: &SignalHandler, signal_decl: &str) -> bool {
    if h.inner.dead.load(SeqCst) {
        return false;
    }
    match parse_decl(signal_decl) {
        Ok(decl) => signal_handler_add_parsed(h, decl),
        Err(diags) => {
            // C: `signal_add` calls `parse_decl_string`, which logs the
            // collected diagnostics (LOG_WARNING) before the error.
            if !diags.is_empty() {
                crate::log::emit(
                    crate::log::LOG_WARNING,
                    &crate::decl::errors_message(signal_decl, &diags),
                );
            }
            crate::log::emit(
                crate::log::LOG_ERROR,
                &format!("Signal declaration invalid: {signal_decl}"),
            );
            false
        }
    }
}

fn signal_handler_add_parsed(h: &SignalHandler, decl: Decl) -> bool {
    // A parsed signal name is a C identifier (the lexer never accepts a
    // NUL byte), so the CString conversion cannot fail.
    let name = CString::new(decl.name).expect("signal names are C identifiers");
    {
        let _hl = h.inner.handler_lock.lock().unwrap();
        // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
        let signals = unsafe { &*h.inner.state.signals.get() };
        if signals.iter().any(|s| s.name.as_bytes() == name.as_bytes()) {
            crate::log::emit(
                crate::log::LOG_WARNING,
                &format!("Signal declaration '{}' exists", name.to_string_lossy()),
            );
            return false;
        }
        // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive; `name` is a valid C string.
        unsafe {
            (*h.inner.state.signals.get()).push(Box::new(Signal {
                name,
                cbs: vec![],
                lock: Box::new(ReentrantMutex::new(())),
                signalling: false,
            }))
        };
    }
    true
}

/// `signal_handler_add_array` (header inline): `NULL` array → `false`;
/// adds each declaration until the `NULL` terminator, returning `false`
/// if any `add` failed (continuing after a failure).
///
/// # Safety
///
/// `decls` must be a valid, NUL-terminated array of C strings (or null).
#[must_use]
pub unsafe fn signal_handler_add_array(h: &SignalHandler, decls: *const *const u8) -> bool {
    if decls.is_null() {
        return false;
    }
    let mut ok = true;
    let mut i = 0usize;
    loop {
        // SAFETY: the decls pointer array is valid until its null terminator (checked in the loop).
        let p = unsafe { *decls.add(i) };
        if p.is_null() {
            break;
        }
        // SAFETY: `p` is a live NUL-terminated C string (bmem-allocated decl name).
        let bytes = unsafe { CStr::from_ptr(p as *const c_char) }.to_bytes();
        if !signal_handler_add(h, std::str::from_utf8(bytes).unwrap_or("")) {
            ok = false;
        }
        i += 1;
    }
    ok
}

// ── S-004-R20–R23: connecting ───────────────────────────────────────────

fn find_signal(h: &SignalHandler, sig: &str) -> Option<*mut Signal> {
    if h.inner.dead.load(SeqCst) {
        return None;
    }
    let _hl = h.inner.handler_lock.lock().unwrap();
    // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
    let signals = unsafe { &*h.inner.state.signals.get() };
    signals
        .iter()
        .position(|s| s.name.as_bytes() == sig.as_bytes())
        .map(|i| Box::as_ptr(&signals[i]).cast_mut())
}

/// S-004-R20/R21: connect (dedupes by (cb, data); entries marked
/// `remove` still count — Q-4).
pub fn signal_handler_connect(h: &SignalHandler, sig: &str, cb: SignalCallback, data: *mut c_void) {
    let Some(sp) = find_signal(h, sig) else {
        crate::log::emit(
            crate::log::LOG_WARNING,
            &format!("signal_handler_connect: signal '{sig}' not found"),
        );
        return;
    };
    let generation = h.inner.generation.fetch_add(1, SeqCst);
    // SAFETY: `sp` points to a live `Signal` found above. The lock is
    // acquired **before** any `cbs` access (it lives in its own `Box`,
    // disjoint from `cbs`), so a cross-thread caller blocks on the lock
    // until an in-progress emit's pass ends (C signal.c:260); a
    // whole-`Signal` `&mut *sp` before the lock would retag `cbs` and
    // race the emitter's in-pass access (WP-33-B1).
    unsafe {
        let _sl = (*sp).lock.lock();
        if (*sp)
            .cbs
            .iter()
            .any(|c| std::ptr::fn_addr_eq(c.cb, cb) && c.data == data)
        {
            return;
        }
        (*sp).cbs.push(Box::new(Cb {
            cb,
            data,
            remove: false,
            keep_ref: false,
            generation,
        }));
    }
}

/// S-004-R22: connect_ref — increments `refs` and always appends
/// (`keep_ref = true`), even for an existing identity.
pub fn signal_handler_connect_ref(
    h: &SignalHandler,
    sig: &str,
    cb: SignalCallback,
    data: *mut c_void,
) {
    let Some(sp) = find_signal(h, sig) else {
        crate::log::emit(
            crate::log::LOG_WARNING,
            &format!("signal_handler_connect: signal '{sig}' not found"),
        );
        return;
    };
    h.inner.refs.fetch_add(1, SeqCst);
    let generation = h.inner.generation.fetch_add(1, SeqCst);
    // SAFETY: `sp` points to a live `Signal` found above; the lock is
    // acquired before any `cbs` access (see `signal_handler_connect`).
    unsafe {
        let _sl = (*sp).lock.lock();
        (*sp).cbs.push(Box::new(Cb {
            cb,
            data,
            remove: false,
            keep_ref: true,
            generation,
        }));
    }
}

/// S-004-R23/Q-6: connect_global — dedupes by (cb, data) among entries
/// that are not executing.
pub fn signal_handler_connect_global(
    h: &SignalHandler,
    cb: GlobalSignalCallback,
    data: *mut c_void,
) {
    if h.inner.dead.load(SeqCst) {
        return;
    }
    let generation = h.inner.generation.fetch_add(1, SeqCst);
    let _gl = h.inner.global_lock.lock();
    {
        // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
        let gs = unsafe { &mut *h.inner.globals.globals.get() };
        if gs
            .iter()
            .any(|g| std::ptr::fn_addr_eq(g.cb, cb) && g.data == data && g.signaling == 0)
        {
            return;
        }
        gs.push(Box::new(GlobalCb {
            cb,
            data,
            signaling: 0,
            remove: false,
            generation,
        }));
    }
}

// ── S-004-R30–R32: disconnecting ───────────────────────────────────────

/// S-004-R30: disconnect the first entry with identity (cb, data).
/// While the signal is emitting: only marks `remove`. Otherwise erases;
/// a `keep_ref` entry decrements refs and destroys the handler at 0.
pub fn signal_handler_disconnect(
    h: &SignalHandler,
    sig: &str,
    cb: SignalCallback,
    data: *mut c_void,
) {
    let Some(sp) = find_signal(h, sig) else {
        return; // no log (R30)
    };
    // SAFETY: `sp` points to a live `Signal` found above. The lock is
    // acquired **before** any `cbs` access (see `signal_handler_connect`);
    // the `cbs` borrow is scoped to end before `destroy()` can run.
    unsafe {
        let _sl = (*sp).lock.lock();
        let keep_ref = {
            let cbs = &mut (*sp).cbs;
            let Some(i) = cbs
                .iter()
                .position(|c| std::ptr::fn_addr_eq(c.cb, cb) && c.data == data)
            else {
                return;
            };
            if (*sp).signalling {
                cbs[i].remove = true;
                return;
            }
            let keep = cbs[i].keep_ref;
            cbs.remove(i);
            keep
        };
        drop(_sl);
        if keep_ref && h.inner.refs.fetch_sub(1, SeqCst) == 1 {
            h.inner.destroy();
        }
    }
}

/// P1-23 (typed layer): connect and return the new entry's generation —
/// the entry's *exact* identity, which the typed `Connection` guard
/// disconnects by. Returns `0` when the signal is not declared (the
/// R20 warning is logged) or when the C identity dedup of Q-4 applies
/// (the returned generation is then inert — the guard's drop is a
/// no-op, and the deduped entry is skipped per R45, so no UAF).
///
/// Unlike the C `(cb, data)` pointer identity, a generation is a plain
/// `u64`: it works identically under Miri (which gives each
/// function-item coercion a different address) and cannot match a
/// different entry reusing a freed address.
pub fn signal_handler_connect_gen(
    h: &SignalHandler,
    sig: &str,
    cb: SignalCallback,
    data: *mut c_void,
) -> u64 {
    let Some(sp) = find_signal(h, sig) else {
        crate::log::emit(
            crate::log::LOG_WARNING,
            &format!("signal_handler_connect: signal '{sig}' not found"),
        );
        return 0;
    };
    let generation = h.inner.generation.fetch_add(1, SeqCst);
    // SAFETY: `sp` points to a live `Signal` found above; the lock is
    // acquired before any `cbs` access (see `signal_handler_connect`).
    unsafe {
        let _sl = (*sp).lock.lock();
        if (*sp)
            .cbs
            .iter()
            .any(|c| std::ptr::fn_addr_eq(c.cb, cb) && c.data == data)
        {
            return generation; // Q-4 dedup: inert generation
        }
        (*sp).cbs.push(Box::new(Cb {
            cb,
            data,
            remove: false,
            keep_ref: false,
            generation,
        }));
    }
    generation
}

/// P1-23 (typed layer): disconnect the entry by generation (exact
/// identity — see `signal_handler_connect_gen`). Marking vs. erasing
/// is the same as R30; inert for unknown/inert generations (R26).
pub fn signal_handler_disconnect_gen(h: &SignalHandler, sig: &str, generation: u64) {
    let Some(sp) = find_signal(h, sig) else {
        return;
    };
    // SAFETY: `sp` points to a live `Signal` found above. The lock is
    // acquired **before** any `cbs` access (see `signal_handler_connect`);
    // the `cbs` borrow is scoped to end before `destroy()` can run.
    unsafe {
        let _sl = (*sp).lock.lock();
        let keep_ref = {
            let cbs = &mut (*sp).cbs;
            let Some(i) = cbs.iter().position(|c| c.generation == generation) else {
                return;
            };
            if (*sp).signalling {
                cbs[i].remove = true;
                return;
            }
            let keep = cbs[i].keep_ref;
            cbs.remove(i);
            keep
        };
        drop(_sl);
        if keep_ref && h.inner.refs.fetch_sub(1, SeqCst) == 1 {
            h.inner.destroy();
        }
    }
}

/// S-004-R31/Q-5: disconnect_global — the entry is found by (cb, data)
/// among entries that are **not executing**; an executing entry is never
/// matched, so a global callback cannot disconnect itself this way.
pub fn signal_handler_disconnect_global(
    h: &SignalHandler,
    cb: GlobalSignalCallback,
    data: *mut c_void,
) {
    if h.inner.dead.load(SeqCst) {
        return;
    }
    let _gl = h.inner.global_lock.lock();
    // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
    let gs = unsafe { &mut *h.inner.globals.globals.get() };
    let Some(i) = gs
        .iter()
        .position(|g| std::ptr::fn_addr_eq(g.cb, cb) && g.data == data && g.signaling == 0)
    else {
        return;
    };
    gs.remove(i);
}

/// S-004-R32: mark the currently running callback (or global callback)
/// of the calling thread for removal. Handler-agnostic, as in C.
pub fn signal_handler_remove_current() {
    if let Some(c) = CURRENT_CB.take() {
        // SAFETY: `c.handler` is the handler's Box (live in the table above); fresh borrow under the table lock.
        let h: &SignalHandler = unsafe { &*(c.handler.as_ptr() as *const SignalHandler) };
        let sp: *mut Signal = {
            let _hl = h.inner.handler_lock.lock().unwrap();
            // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
            let signals = unsafe { &*h.inner.state.signals.get() };
            match signals.get(c.sig_idx) {
                Some(sig) => Box::as_ptr(sig).cast_mut(),
                None => return,
            }
        };
        // SAFETY: the signal's re-entrant lock is held by the caller; fresh borrow, never held across a callback.
        unsafe { cb_mark(sp, c.entry, c.generation) };
        return;
    }
    if let Some(c) = CURRENT_GLOBAL.take() {
        // SAFETY: `c.handler` is the handler's Box (live in the table above); fresh borrow under the table lock.
        let h: &SignalHandler = unsafe { &*(c.handler.as_ptr() as *const SignalHandler) };
        let matches = {
            let _gl = h.inner.global_lock.lock();
            // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
            let gs = unsafe { &*h.inner.globals.globals.get() };
            c.entry < gs.len() && gs[c.entry].generation == c.generation
        };
        if matches {
            g_mark_remove(h, c.entry);
        }
    }
}

// ── Global-list helpers ─────────────────────────────────────────────────
// Same discipline as the `cb_*` helpers: each derives a short-lived
// reference from the `UnsafeCell` under the (reentrant) global lock and
// holds no reference across a callback, so re-entrant modification
// (connect/disconnect/remove_current inside a callback) is sound.

fn g_count(h: &SignalHandler) -> usize {
    let _gl = h.inner.global_lock.lock();
    // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
    let gs = unsafe { &*h.inner.globals.globals.get() };
    gs.len()
}

fn g_at(h: &SignalHandler, i: usize) -> Option<(GlobalSignalCallback, *mut c_void, u64)> {
    let _gl = h.inner.global_lock.lock();
    // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
    let gs = unsafe { &*h.inner.globals.globals.get() };
    let g = &gs[i];
    if g.remove {
        None
    } else {
        Some((g.cb, g.data, g.generation))
    }
}

fn g_set_signalling(h: &SignalHandler, i: usize, delta: i32) {
    let _gl = h.inner.global_lock.lock();
    // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
    let gs = unsafe { &mut *h.inner.globals.globals.get() };
    if i < gs.len() {
        gs[i].signaling = gs[i].signaling.wrapping_add(delta as u32);
    }
}

fn g_mark_remove(h: &SignalHandler, i: usize) {
    let _gl = h.inner.global_lock.lock();
    // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
    let gs = unsafe { &mut *h.inner.globals.globals.get() };
    if i < gs.len() {
        gs[i].remove = true;
    }
}

fn g_erase_marked(h: &SignalHandler, i: usize) -> bool {
    let _gl = h.inner.global_lock.lock();
    // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
    let gs = unsafe { &mut *h.inner.globals.globals.get() };
    if i < gs.len() && gs[i].remove && gs[i].signaling == 0 {
        let keep_ref = false; // globals have no reference counting (R62)
        gs.remove(i);
        keep_ref
    } else {
        false
    }
}

// ── S-004-R40–R45: emitting ─────────────────────────────────────────────

/// S-004-R40/R41: emit `sig` on `h` with shared `params`.
pub fn signal_handler_signal(h: &SignalHandler, sig: &str, params: &mut Calldata) {
    if h.inner.dead.load(SeqCst) {
        return;
    }
    let (sig_idx, sp) = {
        let _hl = h.inner.handler_lock.lock().unwrap();
        // SAFETY: the handler lock is held above; the `UnsafeCell` access is exclusive.
        let signals = unsafe { &*h.inner.state.signals.get() };
        let sig_idx = match signals
            .iter()
            .position(|s| s.name.as_bytes() == sig.as_bytes())
        {
            Some(i) => i,
            None => return, // R40: undeclared — no globals either
        };
        // The Box<Signal> allocation is stable; the handler lock is
        // released before any callback runs (S-004 §7).
        (sig_idx, Box::as_ptr(&signals[sig_idx]).cast_mut())
    };
    h.inner.emitting.fetch_add(1, SeqCst);
    let handler = NonNull::from(h);

    // The per-signal re-entrant lock is held across the **whole**
    // callback pass — C signal.c:298-321 (the lock is taken at :298,
    // the callbacks run at :305 under it, the marked entries are
    // erased at :310-318, and it is released at :321, *before* the
    // global lock is taken at :323). This closes the WP-33-B1 drop
    // UAF: a cross-thread `signal_handler_disconnect_gen` blocks on
    // this lock until the pass ends, so a `Connection` guard's drop
    // can never free the closure box while a trampoline call of that
    // entry is in flight. A same-signal re-emit from a callback stays
    // legal (re-entrant, S-004-R50).
    // SAFETY: `sp` is the live signal found above; the lock is taken here
    // and held across the whole per-signal pass (see module docs).
    let _sl = unsafe { (*sp).lock.lock() };

    // SAFETY: `sp` is the live signal found above; the pass holds the
    // per-signal lock (above), so the direct field accesses are
    // exclusive except for same-thread re-entrant re-takes, which the
    // lock serializes. No Rust borrow of the `cbs` list is held across
    // a callback: each access is a fresh raw-pointer deref, and the
    // callable fields are copied out before the invocation.
    unsafe { (*sp).signalling = true };
    let mut removed_keep_refs = 0usize;
    // R41.2 / Q-1: index loop, length re-read every iteration — entries
    // appended during the emit are reached by this emit.
    let mut i = 0usize;
    loop {
        // SAFETY: `sp` is live; the pass holds the per-signal lock (above),
        // so the read is exclusive (same-thread re-entrant re-takes are
        // serialized by the lock).
        let n = unsafe { (*sp).cbs.len() };
        if i >= n {
            break;
        }
        // Copy the callable fields out: no reference into the `cbs`
        // Vec is held across the callback invocation (module docs).
        let entry = {
            // SAFETY: `sp` is live; the pass holds the per-signal lock, so the
            // read is exclusive; the callable fields are `Copy` and copied out
            // before the borrow ends, so no reference into `cbs` outlives this
            // block (and never crosses a callback invocation).
            let cbs = unsafe { &(*sp).cbs };
            cbs.get(i)
                .filter(|c| !c.remove)
                .map(|c| (c.cb, c.data, c.generation))
        };
        if let Some((f, data, generation)) = entry {
            CURRENT_CB.set(Some(Current {
                handler,
                sig_idx,
                entry: i,
                generation,
            }));
            // Callbacks are `extern "C"`: a panic aborts (no unwinding
            // into the callback's stack frame), per the S-001
            // "no unwinding into C" guard.
            // SAFETY: `f` is a C callback stored in `cbs` (live for the duration of the emission); `params` is valid for the call.
            unsafe { (f)(data, params as *mut Calldata) };
            // Q-2: cleared after *any* callback returns.
            CURRENT_CB.set(None);
        }
        i += 1;
    }
    // R41.3: erase marked entries, back to front (still under the lock).
    // SAFETY: `sp` is live; the pass holds the per-signal lock, so the read
    // is exclusive.
    let mut j = unsafe { (*sp).cbs.len() };
    while j > 0 {
        j -= 1;
        // Copy the decision flags out before the remove.
        let (marked, keep) = {
            // SAFETY: `sp` is live; the pass holds the per-signal lock, so the
            // read is exclusive; the flags are `Copy` and copied out before the
            // borrow ends.
            let cbs = unsafe { &(*sp).cbs };
            cbs.get(j)
                .map(|c| (c.remove, c.keep_ref))
                .unwrap_or((false, false))
        };
        if marked {
            if keep {
                removed_keep_refs += 1;
            }
            // SAFETY: `sp` is live and `j` is in bounds (the loop bound is
            // the current `cbs.len()`); the pass holds the per-signal lock.
            unsafe { (*sp).cbs.remove(j) };
        }
    }
    // SAFETY: `sp` is live; the pass holds the per-signal lock, so the write
    // is exclusive; a same-thread re-entrant emit re-takes the lock before
    // reading it again.
    unsafe { (*sp).signalling = false }; // boolean, Q-3
    // C signal.c:321: the per-signal lock is released here, **before** the
    // global pass — the two locks are never held together on the emit
    // path. An over-hold (guard alive until function end) deadlocks:
    // a global callback's nested emit of another signal wants *that*
    // signal's lock while the other thread's parked emit wants the
    // global lock (WP-33 bug-fix round 2; regression test
    // `global_cb_nested_emit_two_signals` in tests/signal_threads.rs).
    drop(_sl);

    // R41.5: global pass under the recursive global lock. Copy every
    // callable field out of the record before the invocation — no
    // reference into the Vec is held across a callback (module docs).
    // R41.5: global pass. No reference into the global list is held
    // across a callback (module docs): re-entrant connect/disconnect/
    // remove_current inside a callback re-derive their own references.
    // The (recursive) global lock is held for the whole pass, as in C.
    {
        let _gl = h.inner.global_lock.lock();
        let mut i = 0usize;
        loop {
            let n = g_count(h);
            if i >= n {
                break;
            }
            if let Some((f, data, generation)) = g_at(h, i) {
                g_set_signalling(h, i, 1);
                CURRENT_GLOBAL.set(Some(CurrentGlobal {
                    handler,
                    entry: i,
                    generation,
                }));
                // NUL-terminated pointer into the signal's name (stable
                // Box allocation); `global_signal_callback_t` receives a
                // `const char *`. WP-27 bug round (B2): a bare `String`
                // buffer was handed out here — C readers (printf/strlen)
                // ran past its end until the name was stored as a `CString`.
                // `as_bytes_with_nul` (not `CString::as_ptr`, which is
                // `*const c_char` — `u8` on aarch64, `i8` on x86_64) keeps
                // the pointer `*const u8` across targets.
                // SAFETY: `sp` is a live signal found above; `name` is a CString, so the buffer is NUL-terminated.
                let sig_name = unsafe { (*sp).name.as_bytes_with_nul().as_ptr() };
                // SAFETY: `f` is the stored C callback (live for the duration of the emission); `sig_name` is a live C string.
                unsafe { (f)(data, sig_name, params as *mut Calldata) };
                CURRENT_GLOBAL.set(None);
                g_set_signalling(h, i, -1);
            }
            i += 1;
        }
        // Erase marked entries, back to front.
        let mut j = g_count(h);
        while j > 0 {
            j -= 1;
            g_erase_marked(h, j);
        }
    }

    // R41.6 / Q-7: subtract without a destroy check.
    if removed_keep_refs > 0 {
        h.inner.refs.fetch_sub(removed_keep_refs, SeqCst);
    }
    h.inner.maybe_free_dead();
}

// ── Introspection (mirrors the C darray access; used by tests and the
// future C shim) ──────────────────────────────────────────────────────

/// The number of callbacks connected to `sig`, or `None` if the signal
/// is unknown (or the handler is dead).
#[must_use]
pub fn signal_handler_cb_count(h: &SignalHandler, sig: &str) -> Option<usize> {
    let sp = find_signal(h, sig)?;
    // SAFETY: the signal's re-entrant lock is held by the caller; fresh borrow, never held across a callback.
    Some(unsafe { cb_count(sp) })
}

/// The current reference count (starts at 1; S-004-R02/R22/R30).
#[must_use]
pub fn signal_handler_refs(h: &SignalHandler) -> usize {
    h.inner.refs.load(SeqCst)
}

/// Whether the handler was destroyed (refs reached 0; module docs:
/// calls on a dead handler are no-ops).
#[must_use]
pub fn signal_handler_is_dead(h: &SignalHandler) -> bool {
    h.inner.dead.load(SeqCst)
}
