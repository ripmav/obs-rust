#![no_main]
//! P1-20.3 (fuzz half): random op sequences for `calldata`, Rust vs C.
//!
//! Each fuzz input is parsed as an op stream; the same sequence is applied
//! to the Rust `obs_signal::calldata` port and to the pinned C
//! `libobs/callback/calldata.c` (compiled into this harness by `build.rs`,
//! with `c/calldata-shim.c` wrapping the header's `static inline` surface
//! and stubbing the `blog` the fixed-stack overflow path calls). After
//! every op the two states must agree: `size`, `capacity`, `fixed`, stack
//! nullity, and the bytes of `[0, size)` — plus a bounded get-probe set
//! (typed getters, `get_string`, `get_data` at several sizes) whose
//! return values, out values, and string pointers must match, and the
//! fixed-stack overflow log line (C `blog` vs the port's log-sink emit).
//!
//! Two instances are driven in parallel, mirroring `dstr_ops`' primary +
//! secondary pair:
//!
//! - **A (growable)** — heap-allocated stack via the S-001 allocator on
//!   both sides (the C side through the shim's malloc-based `bmalloc`;
//!   the port through `bmalloc_raw`). Exercises R11 first-write, R12
//!   in-place resize (the grow/shrink tail shift), R13 append, Q-4 growth
//!   (capacity doubling), and R14 on a growable stack.
//! - **B (fixed)** — caller-owned 256-byte buffers (one per side,
//!   identical zeroed contents; neither side ever reallocates or frees
//!   them). Exercises R16 (a fixed calldata's first write goes through
//!   the append path), the R14 fixed overflow (log + abandon, the S-002
//!   Q-4 strict boundary: `new_size == capacity` is rejected), and R21
//!   (clear keeps the fixed capacity).
//!
//! Q-5: bytes beyond `size` are unspecified on both sides (C leaves
//! freshly grown memory unwritten; the port does not zero either), so
//! only `[0, size)` is compared — the same convention as the
//! conformance dumps.
//!
//! Caller-contract restrictions (the C reference corrupts, leaks, or is
//! UB outside these; the restrictions are on the harness, not the port):
//!
//! - `init` (op 15, third arm) is driven on instance A **only while
//!   unallocated**: the C `calldata_init` memsets without freeing, so
//!   re-initing an allocated A leaks the C stack (LSan) while the port's
//!   `calldata_init` drops (frees) the old state first — a deliberate
//!   safe deviation (Q-2/R22, the port's `Drop`/reset contract). Driven
//!   in the allocated state the two observably diverge by a leak that is
//!   a caller bug, not a port defect (the same treatment as `dstr_ops`'
//!   re-init restriction).
//! - `free` (op 15, first arm) is followed by a **full re-init of both
//!   sides**: the C `calldata_free` does not reset the fields (Q-2) and
//!   leaves a dangling stack pointer that no further op may touch
//!   (use-after-free in C). The conformance runner does exactly this
//!   (`free` → `memset(&cd, 0)`), so the harness mirrors it: free each
//!   side's own stack once, then zero the struct fields (the Rust side
//!   field-by-field, not through `Drop`, which would double-free).
//! - Names are driven as **C-string views** (truncated at the first
//!   NUL): the C `calldata_set_data`/`calldata_get_*` take `const char
//!   *` and see `strlen` bytes, so a NUL-containing name would write a
//!   shorter name in C than in the port (off-domain — the byte layout's
//!   stored names always end in exactly one NUL). Payloads are NOT
//!   C-strings: `calldata_set_data` takes an explicit size and
//!   NUL-containing raw payloads are in-domain (vector `09-raw-data`).
//! - `set_string` is likewise a C-string op: the Rust side receives the
//!   NUL-truncated view (the port appends the NUL itself, like the C
//!   `strlen(str) + 1`); the `None` arm drives the NULL-payload write
//!   (R15, a zero-size record).
//!
//! Q-1 (type by size) and Q-3 (`get_string` succeeds on any record,
//! NULL for a zero-size payload) are driven by the get probes after
//! every op: each record is read back through every typed getter
//! (`get_int`/`get_float`/`get_ptr` all want 8 bytes and succeed on
//! each other's payloads, `get_bool` wants 1), through `get_string`,
//! and through `get_data` at sizes `0`, `1`, `8`, the actual payload
//! size, and ±1 around it. The C `get_string` success-with-NULL
//! (zero-size payload) maps to the port's `None` — both present a NULL
//! to the caller's `calldata_string` — and is compared as such.
//!
//! The fixed-stack overflow log (S-002-R14, the exact text "Tried to go
//! above fixed calldata stack size!" at `LOG_ERROR`) is compared
//! call-for-call: the shim's `blog` stub records the last (level,
//! message) plus a count, and the harness installs the obs-signal log
//! sink (the same `CLogFn` the FFI bridge uses) with a recording mirror.
//! After every op the counts and last lines must match.

use std::ffi::{CStr, c_char};
use std::mem::ManuallyDrop;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use obs_signal::calldata::{self, Calldata, W};

/// The C reference (shim + `libobs/callback/calldata.c`, see `build.rs`).
#[allow(non_snake_case, dead_code)]
mod c {
    use obs_signal::calldata::Calldata;

    unsafe extern "C" {
        // The three exported functions (calldata.c)
        pub fn calldata_get_data(
            data: *const Calldata,
            name: *const u8,
            out: *mut u8,
            size: usize,
        ) -> bool;
        pub fn calldata_set_data(data: *mut Calldata, name: *const u8, in_: *const u8, size: usize);
        pub fn calldata_get_string(
            data: *const Calldata,
            name: *const u8,
            str: *mut *const u8,
        ) -> bool;
        // calldata.h `static inline` functions, through the shim wrappers
        pub fn fz_calldata_init(d: *mut Calldata);
        pub fn fz_calldata_init_fixed(d: *mut Calldata, stack: *mut u8, size: usize);
        pub fn fz_calldata_clear(d: *mut Calldata);
        pub fn fz_calldata_free(d: *mut Calldata);
        pub fn fz_calldata_set_int(d: *mut Calldata, name: *const u8, val: i64);
        pub fn fz_calldata_set_float(d: *mut Calldata, name: *const u8, val: f64);
        pub fn fz_calldata_set_bool(d: *mut Calldata, name: *const u8, val: bool);
        pub fn fz_calldata_set_ptr(d: *mut Calldata, name: *const u8, val: *mut u8);
        pub fn fz_calldata_set_string(d: *mut Calldata, name: *const u8, val: *const u8);
        pub fn fz_calldata_get_int(d: *const Calldata, name: *const u8, val: *mut i64) -> bool;
        pub fn fz_calldata_get_float(d: *const Calldata, name: *const u8, val: *mut f64) -> bool;
        // raw byte out (see the shim: the `_Bool` non-canonical pattern
        // is C-UB; the consumer value is `byte != 0` = `calldata_bool`)
        pub fn fz_calldata_get_bool(d: *const Calldata, name: *const u8, val: *mut u8) -> bool;
        pub fn fz_calldata_get_ptr(d: *const Calldata, name: *const u8, val: *mut *mut u8) -> bool;
        // The `blog` record (the fixed-stack overflow log, see the module
        // docs)
        pub fn fz_blog_reset();
        pub fn fz_blog_count() -> u32;
        pub fn fz_blog_level() -> i32;
        pub fn fz_blog_msg() -> *const u8;
    }
}

/// `c1`/`c2` are `ManuallyDrop<Calldata>`; the C fns take raw pointers.
fn cptr(d: &mut ManuallyDrop<Calldata>) -> *mut Calldata {
    &mut **d
}

/// Instance B's caller-owned fixed buffers (one per side — the two sides
/// must not share one buffer: every set writes records into it).
const FIXED_CAP: usize = 256;

/// The Rust mirror of the shim's `blog` record, fed by the installed
/// obs-signal log sink.
static RUST_BLOG_COUNT: AtomicU32 = AtomicU32::new(0);
static RUST_BLOG_LEVEL: AtomicI32 = AtomicI32::new(0);
static RUST_BLOG_MSG: Mutex<[u8; 160]> = Mutex::new([0u8; 160]);

/// The sink the port's `log::emit` calls (`CLogFn` shape).
unsafe extern "C" fn rust_blog_sink(level: i32, msg: *const c_char) {
    RUST_BLOG_COUNT.fetch_add(1, Ordering::SeqCst);
    RUST_BLOG_LEVEL.store(level, Ordering::SeqCst);
    // SAFETY: `msg` is a live NUL-terminated C string for the call.
    let bytes = unsafe { CStr::from_ptr(msg) }.to_bytes();
    let n = bytes.len().min(160);
    RUST_BLOG_MSG.lock().unwrap()[..n].copy_from_slice(&bytes[..n]);
}

/// A fuzz-slice view: the slice plus its NUL-terminated copy (the
/// C-side argument for the C-string ops), as in `dstr_ops`.
struct CStrView<'a> {
    /// The bytes — the Rust-side argument.
    bytes: &'a [u8],
    /// NUL-terminated copy — the C-side argument.
    null_terminated: Vec<u8>,
}

impl<'a> CStrView<'a> {
    fn new(data: &'a [u8], off: usize, max_len: usize) -> Self {
        let off = off % (data.len().saturating_add(1));
        let end = data.len().min(off + max_len);
        let bytes = &data[off..end];
        let mut null_terminated = bytes.to_vec();
        null_terminated.push(0);
        Self {
            bytes,
            null_terminated,
        }
    }
}

/// The used stack bytes `[0, size)` — the observable region (Q-5).
fn stack_bytes(d: &Calldata) -> &[u8] {
    if d.stack.is_null() || d.size == 0 {
        &[]
    } else {
        // SAFETY: Calldata invariant — `stack` holds at least `size` bytes.
        unsafe { std::slice::from_raw_parts(d.stack, d.size) }
    }
}

/// A C-string view: the slice up to the first NUL (the C `strlen` view).
fn cstr_len(bytes: &[u8]) -> usize {
    bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len())
}

fn read_size(stack: &[u8], pos: usize) -> usize {
    let mut buf = [0u8; W];
    buf.copy_from_slice(&stack[pos..pos + W]);
    usize::from_ne_bytes(buf)
}

/// After every op the two states must be field- and byte-identical over
/// the observable region (Q-5: beyond `size` is unspecified in both).
fn check(c: &Calldata, r: &Calldata) {
    assert_eq!(c.size, r.size, "size mismatch");
    assert_eq!(c.capacity, r.capacity, "capacity mismatch");
    assert_eq!(c.fixed, r.fixed, "fixed mismatch");
    assert_eq!(
        c.stack.is_null(),
        r.stack.is_null(),
        "stack nullity mismatch"
    );
    assert_eq!(stack_bytes(c), stack_bytes(r), "stack bytes mismatch");
}

/// The `blog` record must match call-for-call (the R14 overflow text).
fn check_blog() {
    // SAFETY: the shim's record accessors read its own statics.
    unsafe {
        let cc = c::fz_blog_count();
        assert_eq!(
            RUST_BLOG_COUNT.load(Ordering::SeqCst),
            cc,
            "blog count mismatch"
        );
        if cc > 0 {
            assert_eq!(
                RUST_BLOG_LEVEL.load(Ordering::SeqCst),
                c::fz_blog_level(),
                "blog level mismatch"
            );
            let cm = CStr::from_ptr(c::fz_blog_msg()).to_bytes();
            let rm = RUST_BLOG_MSG.lock().unwrap();
            assert_eq!(&rm[..cm.len()], cm, "blog message mismatch");
        }
    }
}

/// Walk up to `max` records out of the (just verified equal) C stack:
/// `(name without NUL, data_size, payload offset)`.
fn walk_records(d: &Calldata, max: usize) -> Vec<(&[u8], usize, usize)> {
    let stack = stack_bytes(d);
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < stack.len() && out.len() < max {
        let name_size = read_size(stack, pos);
        if name_size == 0 {
            break; // terminator
        }
        let name_at = pos + W;
        let name = &stack[name_at..name_at + name_size - 1];
        let ds_at = name_at + name_size;
        let ds = read_size(stack, ds_at);
        out.push((name, ds, ds_at + W));
        pos = ds_at + W + ds;
    }
    out
}

/// The `get_data` probe sizes: the fixed-size type reads plus the record's
/// actual payload size and its neighbours (Q-1: the size is the type).
fn probe_sizes(actual: Option<usize>) -> Vec<usize> {
    let mut sizes = vec![0usize, 1, 8];
    if let Some(a) = actual {
        sizes.push(a);
        sizes.push(a + 1);
        if a > 0 {
            sizes.push(a - 1);
        }
    }
    sizes.sort_unstable();
    sizes.dedup();
    sizes
}

/// The get-probe battery (see the module docs): every getter on the
/// probed names must return the same observable result on both sides.
fn probe(c: &Calldata, r: &Calldata) {
    let recs = walk_records(c, 3);
    let mut names: Vec<Vec<u8>> = recs.iter().map(|(n, _, _)| n.to_vec()).collect();
    // A name longer than any the harness can store (≤48 bytes) —
    // guaranteed absent; drives the not-found walk (incl. the `*pos -= W`
    // tail) and the `!*name`/missing guards.
    names.push(vec![b'q'; 200]);
    // The empty name (the `!*name` guards).
    names.push(Vec::new());

    for (i, name) in names.iter().enumerate() {
        let name_c = name_cstr(name);
        let actual = recs.get(i).map(|(_, ds, _)| *ds);

        // Typed getters (Q-1: 8-byte reads succeed on each other's
        // payloads; the bool wants 1).
        let mut cv: i64 = 0x5a5a5a5a5a5a5a5a;
        let cok = unsafe { c::fz_calldata_get_int(c as *const Calldata, name_c.as_ptr(), &mut cv) };
        match (cok, calldata::calldata_get_int(r, name)) {
            (true, Some(v)) => assert_eq!(cv, v, "get_int value"),
            (false, None) => {}
            _ => panic!("get_int disagree: C {cok} vs Rust"),
        }
        let mut cv: f64 = f64::NAN;
        let cok =
            unsafe { c::fz_calldata_get_float(c as *const Calldata, name_c.as_ptr(), &mut cv) };
        match (cok, calldata::calldata_get_float(r, name)) {
            (true, Some(v)) => assert_eq!(cv.to_bits(), v.to_bits(), "get_float bits"),
            (false, None) => {}
            _ => panic!("get_float disagree: C {cok} vs Rust"),
        }
        // Raw byte out (see the extern docs); the consumer value is
        // `byte != 0` (the C `calldata_bool` accessor's semantics).
        let mut cv: u8 = 0x5a;
        let cok =
            unsafe { c::fz_calldata_get_bool(c as *const Calldata, name_c.as_ptr(), &mut cv) };
        match (cok, calldata::calldata_get_bool(r, name)) {
            (true, Some(v)) => assert_eq!(cv != 0, v, "get_bool value"),
            (false, None) => {}
            _ => panic!("get_bool disagree: C {cok} vs Rust"),
        }
        let mut cv: *mut u8 = std::ptr::null_mut();
        let cok = unsafe { c::fz_calldata_get_ptr(c as *const Calldata, name_c.as_ptr(), &mut cv) };
        match (cok, calldata::calldata_get_ptr(r, name)) {
            (true, Some(v)) => assert_eq!(cv, v, "get_ptr value"),
            (false, None) => {}
            _ => panic!("get_ptr disagree: C {cok} vs Rust"),
        }

        // `get_string` (Q-3: succeeds on any record; the C
        // success-with-NULL on a zero-size payload maps to `None`).
        let mut cs: *const u8 = std::ptr::null();
        let cok = unsafe { c::calldata_get_string(c as *const Calldata, name_c.as_ptr(), &mut cs) };
        let rs = calldata::calldata_get_string(r, name);
        if cok && !cs.is_null() {
            let Some(rs) = rs else {
                panic!("get_string: C ok+ptr, Rust None");
            };
            let off = (cs as usize).wrapping_sub(c.stack as usize);
            if let Some((_, ds, payload_at)) = recs.get(i) {
                assert_eq!(off, *payload_at, "get_string offset");
                assert_eq!(rs.len(), *ds, "get_string length");
                let cbytes = stack_bytes(c);
                assert_eq!(
                    rs,
                    &cbytes[*payload_at..*payload_at + *ds],
                    "get_string bytes"
                );
            } else {
                panic!("get_string: value on a non-probed name");
            }
        } else {
            assert!(rs.is_none(), "get_string: Rust Some, C fail/NULL");
        }

        // `get_data` at the probe sizes (the raw byte read).
        for n in probe_sizes(actual) {
            let mut cbuf = vec![0u8; n.max(1)];
            let cok = unsafe {
                c::calldata_get_data(c as *const Calldata, name_c.as_ptr(), cbuf.as_mut_ptr(), n)
            };
            let mut rbuf = vec![0u8; n];
            let rok = calldata::calldata_get_data(r, name, &mut rbuf);
            assert_eq!(cok, rok, "get_data({n}) bool");
            if cok {
                assert_eq!(&cbuf[..n], &rbuf, "get_data({n}) bytes");
            }
        }
    }
}

/// NUL-terminated copy of a probe name (the C-side argument).
fn name_cstr(name: &[u8]) -> Vec<u8> {
    let mut v = name.to_vec();
    v.push(0);
    v
}

/// The 16 ops (see the module docs for the instance split and the
/// caller-contract restrictions).
fn run(data: &[u8]) {
    // One process-global sink per process (idempotent); reset both blog
    // records per run so the counts are per-run.
    // SAFETY: the sink is a valid `CLogFn` for the process lifetime.
    unsafe {
        obs_signal::log::set_log_sink(Some(rust_blog_sink));
        c::fz_blog_reset();
    }
    RUST_BLOG_COUNT.store(0, Ordering::SeqCst);
    RUST_BLOG_LEVEL.store(0, Ordering::SeqCst);
    *RUST_BLOG_MSG.lock().unwrap() = [0u8; 160];

    // Instance A (growable), instance B (fixed, 256-byte caller buffers).
    let mut c1 = ManuallyDrop::new(Calldata::init());
    let mut r1 = Calldata::init();
    let mut fbuf_c = vec![0u8; FIXED_CAP];
    let mut fbuf_r = vec![0u8; FIXED_CAP];
    let mut c2 = ManuallyDrop::new(Calldata::init());
    let mut r2 = Calldata::init();
    // SAFETY: `c2`/`r2` are zeroed (the calldata_init state) and live for
    // the call; the fixed buffers are zeroed and live for the run.
    unsafe { c::fz_calldata_init_fixed(cptr(&mut c2), fbuf_c.as_mut_ptr(), FIXED_CAP) };
    calldata::calldata_init_fixed(&mut r2, fbuf_r.as_mut_ptr(), FIXED_CAP);

    let mut i = 0;
    while i + 2 < data.len() {
        let op = data[i];
        let p1 = data[i + 1] as usize;
        let p2 = data[i + 2] as usize;
        i += 3;

        // Names from a small offset space (frequent exact repeats drive
        // the R12 in-place resize); payloads raw, NUL-inclusive.
        let name_view = CStrView::new(data, p1 % 8, p2 % 49);
        let name = &name_view.bytes[..cstr_len(name_view.bytes)];
        let payload_view = CStrView::new(data, p2, p1 % 129);
        let payload = payload_view.bytes;
        // The C-string view of the payload (`set_string` is a C-string
        // op; `set_data` gets the full slice + explicit size).
        let payload_cstr = &payload_view.bytes[..cstr_len(payload_view.bytes)];

        let val_i64: i64 = i64::from_ne_bytes([p1 as u8, p2 as u8, 0x7f, 0xff, 0, 0, 0, 0]);
        let val_f64: f64 = f64::from_bits(((p1 as u64) << 56) | ((p2 as u64) << 48));
        let val_bool = p1 % 2 == 0;
        let val_ptr = (p1 as usize)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(p2) as *mut u8;

        match op % 16 {
            // ── Instance A (growable) ──
            0 => {
                calldata::calldata_set_int(&mut r1, name, val_i64);
                unsafe {
                    c::fz_calldata_set_int(
                        cptr(&mut c1),
                        name_view.null_terminated.as_ptr(),
                        val_i64,
                    )
                };
            }
            1 => {
                calldata::calldata_set_float(&mut r1, name, val_f64);
                unsafe {
                    c::fz_calldata_set_float(
                        cptr(&mut c1),
                        name_view.null_terminated.as_ptr(),
                        val_f64,
                    )
                };
            }
            2 => {
                calldata::calldata_set_bool(&mut r1, name, val_bool);
                unsafe {
                    c::fz_calldata_set_bool(
                        cptr(&mut c1),
                        name_view.null_terminated.as_ptr(),
                        val_bool,
                    )
                };
            }
            3 => {
                calldata::calldata_set_ptr(&mut r1, name, val_ptr);
                unsafe {
                    c::fz_calldata_set_ptr(
                        cptr(&mut c1),
                        name_view.null_terminated.as_ptr(),
                        val_ptr,
                    )
                };
            }
            4 => {
                calldata::calldata_set_string(&mut r1, name, Some(payload_cstr));
                unsafe {
                    c::fz_calldata_set_string(
                        cptr(&mut c1),
                        name_view.null_terminated.as_ptr(),
                        payload_view.null_terminated.as_ptr(),
                    )
                };
            }
            5 => {
                calldata::calldata_set_string(&mut r1, name, None);
                unsafe {
                    c::fz_calldata_set_string(
                        cptr(&mut c1),
                        name_view.null_terminated.as_ptr(),
                        std::ptr::null(),
                    )
                };
            }
            6 => {
                calldata::calldata_set_data(&mut r1, name, payload);
                unsafe {
                    c::calldata_set_data(
                        cptr(&mut c1),
                        name_view.null_terminated.as_ptr(),
                        payload_view.null_terminated.as_ptr(),
                        payload.len(),
                    )
                };
            }
            // ── Instance B (fixed) ──
            7 => {
                calldata::calldata_set_int(&mut r2, name, val_i64);
                unsafe {
                    c::fz_calldata_set_int(
                        cptr(&mut c2),
                        name_view.null_terminated.as_ptr(),
                        val_i64,
                    )
                };
            }
            8 => {
                calldata::calldata_set_float(&mut r2, name, val_f64);
                unsafe {
                    c::fz_calldata_set_float(
                        cptr(&mut c2),
                        name_view.null_terminated.as_ptr(),
                        val_f64,
                    )
                };
            }
            9 => {
                calldata::calldata_set_bool(&mut r2, name, val_bool);
                unsafe {
                    c::fz_calldata_set_bool(
                        cptr(&mut c2),
                        name_view.null_terminated.as_ptr(),
                        val_bool,
                    )
                };
            }
            10 => {
                calldata::calldata_set_ptr(&mut r2, name, val_ptr);
                unsafe {
                    c::fz_calldata_set_ptr(
                        cptr(&mut c2),
                        name_view.null_terminated.as_ptr(),
                        val_ptr,
                    )
                };
            }
            11 => {
                calldata::calldata_set_string(&mut r2, name, Some(payload_cstr));
                unsafe {
                    c::fz_calldata_set_string(
                        cptr(&mut c2),
                        name_view.null_terminated.as_ptr(),
                        payload_view.null_terminated.as_ptr(),
                    )
                };
            }
            12 => {
                calldata::calldata_set_string(&mut r2, name, None);
                unsafe {
                    c::fz_calldata_set_string(
                        cptr(&mut c2),
                        name_view.null_terminated.as_ptr(),
                        std::ptr::null(),
                    )
                };
            }
            13 => {
                calldata::calldata_set_data(&mut r2, name, payload);
                unsafe {
                    c::calldata_set_data(
                        cptr(&mut c2),
                        name_view.null_terminated.as_ptr(),
                        payload_view.null_terminated.as_ptr(),
                        payload.len(),
                    )
                };
            }
            // ── clear (R21) ──
            14 => {
                if p1 % 2 == 0 {
                    calldata::calldata_clear(&mut r1);
                    unsafe { c::fz_calldata_clear(cptr(&mut c1)) };
                } else {
                    calldata::calldata_clear(&mut r2);
                    unsafe { c::fz_calldata_clear(cptr(&mut c2)) };
                }
            }
            // ── lifecycle ──
            15 => match p1 % 3 {
                // free A + full re-init (the caller contract, see the
                // module docs: Q-2 stale fields, the runner's memset).
                0 => {
                    calldata::calldata_free(&mut r1);
                    unsafe { c::fz_calldata_free(cptr(&mut c1)) };
                    // The fields are stale on both sides (Q-2); zero them
                    // field-by-field (not through `Drop`, which would free
                    // the just-freed Rust stack twice).
                    r1.stack = std::ptr::null_mut();
                    r1.size = 0;
                    r1.capacity = 0;
                    r1.fixed = false;
                    c1.stack = std::ptr::null_mut();
                    c1.size = 0;
                    c1.capacity = 0;
                    c1.fixed = false;
                }
                // Re-establish B on the (still zeroed) fixed buffers.
                1 => {
                    unsafe {
                        c::fz_calldata_init_fixed(cptr(&mut c2), fbuf_c.as_mut_ptr(), FIXED_CAP)
                    };
                    calldata::calldata_init_fixed(&mut r2, fbuf_r.as_mut_ptr(), FIXED_CAP);
                }
                // Re-init A — unallocated only (see the module docs).
                2 => {
                    if c1.stack.is_null() {
                        calldata::calldata_init(&mut r1);
                        unsafe { c::fz_calldata_init(cptr(&mut c1)) };
                    }
                }
                _ => unreachable!("p1 % 3"),
            },
            _ => unreachable!("op % 16"),
        }

        check(&*c1, &r1);
        probe(&*c1, &r1);
        check(&*c2, &r2);
        probe(&*c2, &r2);
        check_blog();
    }

    // Teardown: A's C stack was allocated by the shim's system allocator
    // and must be freed by the C free (never by the Rust `Drop`). The
    // fixed buffers are caller-owned (the `Vec`s drop them); B's C
    // struct is never freed.
    // SAFETY: `c1`'s stack is either NULL (free is a no-op in C) or a
    // live shim allocation owned by `c1`.
    unsafe {
        if !c1.stack.is_null() {
            c::fz_calldata_free(cptr(&mut c1));
        }
    }
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    run(data);
});
