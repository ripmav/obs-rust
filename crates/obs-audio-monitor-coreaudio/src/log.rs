//! The `blog` sink + the normative log-line builders of the CoreAudio
//! backend (S-065 §5).
//!
//! C logs through `mac-helpers.h`'s `success(stat, call)` macro:
//! `blog(LOG_WARNING, "%s: %s failed: %d", __FUNCTION__, call, (int)stat)`
//! — on non-`noErr`, one warning naming the C function and the failed
//! call. A handful of explicit `blog(LOG_WARNING, "%s: %s", __FUNCTION__,
//! <text>)` lines sit alongside (the R27 "Failed to enqueue buffer", the
//! R24 "Failed to init mutex" / "Failed to create resampler", R18's
//! conversion failures). Unlike the WASAPI backend, **no source-name
//! prefix** is involved — the lines carry the C `__FUNCTION__` name.
//!
//! The port keeps a process-global handler, set once by the caller (the
//! engine port / the tests); with no handler installed nothing is emitted
//! (C's default sink is libobs's log system — not part of this crate's
//! universe). Warnings only.

/// The log handler — receives the full line text.
pub type LogFn = fn(&str);

static LOGGER: std::sync::Mutex<Option<LogFn>> = std::sync::Mutex::new(None);

/// Install (or remove, with `None`) the log handler. Idempotent.
pub fn set_log_handler(handler: Option<LogFn>) {
    *LOGGER.lock().expect("log handler mutex poisoned") = handler;
}

/// Emit one warning line (no-op with no handler installed). The handler
/// runs OUTSIDE the lock (the same re-entrancy reasoning as the wasapi
/// backend's `log::warn` — do not hoist the guard into a `let`).
#[cfg(target_os = "macos")]
pub(crate) fn warn(line: &str) {
    if let Some(handler) = *LOGGER.lock().expect("log handler mutex poisoned") {
        handler(line);
    }
}

/// C `mac-helpers.h` `success(stat, call)`'s warning:
/// `'<func>: <call> failed: <stat>'` — `%s: %s failed: %d` with
/// `__FUNCTION__`, the call argument and the `OSStatus` as a signed int.
pub fn failure_line(func: &str, call: &str, stat: i32) -> String {
    format!("{func}: {call} failed: {stat}")
}

/// The explicit `blog("%s: %s", __FUNCTION__, <text>)` lines —
/// `'<func>: <text>'`.
pub fn plain_line(func: &str, text: &str) -> String {
    format!("{func}: {text}")
}
