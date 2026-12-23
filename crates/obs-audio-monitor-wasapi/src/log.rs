//! The `blog` sink + the normative log lines of the WASAPI backend
//! (S-065 §4.6).
//!
//! C logs through the `do_log` macro:
//! `blog(level, "[audio monitoring: '%s'] " format,
//! obs_source_get_name(monitor->source), ...)` — every line of this backend
//! carries the source-name prefix (R08). The port keeps a process-global
//! handler, set once by the caller (the engine port / the tests); with no
//! handler installed nothing is emitted (C's default sink is libobs's log
//! system — not part of this crate's universe).
//!
//! The backend logs **warnings only** (§4.6: "warn only") — the C's `info`
//! / `debug` macros exist but their only uses sit under the disabled
//! `DEBUG_AUDIO` ifdef (wasapi-output.c), so the port carries no `Level`
//! enum (the pulse backend's `Level` is not needed here).

/// The log handler — receives the full line text, prefix included (the
/// vector shape; the C `do_log` prefix is added here, as the C macro does).
pub type LogFn = fn(&str);

static LOGGER: std::sync::Mutex<Option<LogFn>> = std::sync::Mutex::new(None);

/// Install (or remove, with `None`) the log handler. Idempotent.
pub fn set_log_handler(handler: Option<LogFn>) {
    *LOGGER.lock().expect("log handler mutex poisoned") = handler;
}

/// The C `do_log` prefix (R08): `[audio monitoring: '<source name>'] ` —
/// the full line is `prefix(source) + <message>`.
pub fn prefix(source: &str) -> String {
    format!("[audio monitoring: '{source}'] ")
}

/// One `blog` warning of the C reference (the prefix is added here — the
/// C `do_log` macro does the same). Windows-only: the backend's log call
/// sites are all in the `#[cfg(windows)]` modules.
#[cfg(windows)]
pub(crate) fn warn(source: &str, line: &str) {
    // The handler runs OUTSIDE the lock: in edition 2024 an `if let` scrutinee
    // temporary drops at the end of the scrutinee — the `MutexGuard` is gone
    // before the block runs, so a logging handler that re-enters the logger
    // cannot deadlock. The line READS as if the lock were held; do not
    // "fix" it by hoisting the guard into a `let` (that WOULD deadlock on a
    // re-entrant handler).
    if let Some(handler) = *LOGGER.lock().expect("log handler mutex poisoned") {
        handler(&format!("{}{line}", prefix(source)));
    }
}

/// S-065 §4.6 — the normative warn lines of the init paths (the text
/// without the source prefix; [`prefix`] + [`warn`] add it). The `%08lX`
/// renders the HRESULT as 8 uppercase hex digits — Rust's `{:08X}` on
/// `i32` prints the two's-complement bit pattern, matching C's `%08lX` on
/// a negative `long` (`-1` → `FFFFFFFF`).
pub enum InitError {
    /// `audio_monitor_init: No device ID set` (R07 step 2 — WASAPI logs
    /// here; PulseAudio does not, S-055 R37/D-2).
    NoDeviceId,
    /// `audio_monitor_init_wasapi: Failed to create IMMDeviceEnumerator:
    /// %08lX` (R08 step 1).
    CreateEnumerator(i32),
    /// `…: Failed to get device: %08lX` (R08 step 2).
    GetDevice(i32),
    /// `…: Failed to activate device: %08lX` (R08 step 3).
    ActivateDevice(i32),
    /// `…: Failed to get mix format: %08lX` (R08 step 4).
    GetMixFormat(i32),
    /// `…: Failed to initialize: %08lX` (R08 step 5).
    Initialize(i32),
    /// `…: Failed to get buffer size: %08lX` (R08 step 7).
    GetBufferSize(i32),
    /// `…: Failed to get IAudioRenderClient: %08lX` (R08 step 8).
    GetRenderClient(i32),
    /// `…: Failed to start audio: %08lX` (R08 step 9).
    Start(i32),
}

impl InitError {
    /// The line text (without the source prefix).
    pub fn text(&self) -> String {
        match self {
            Self::NoDeviceId => "audio_monitor_init: No device ID set".to_owned(),
            Self::CreateEnumerator(hr) => {
                format!("audio_monitor_init_wasapi: Failed to create IMMDeviceEnumerator: {hr:08X}")
            }
            Self::GetDevice(hr) => {
                format!("audio_monitor_init_wasapi: Failed to get device: {hr:08X}")
            }
            Self::ActivateDevice(hr) => {
                format!("audio_monitor_init_wasapi: Failed to activate device: {hr:08X}")
            }
            Self::GetMixFormat(hr) => {
                format!("audio_monitor_init_wasapi: Failed to get mix format: {hr:08X}")
            }
            Self::Initialize(hr) => {
                format!("audio_monitor_init_wasapi: Failed to initialize: {hr:08X}")
            }
            Self::GetBufferSize(hr) => {
                format!("audio_monitor_init_wasapi: Failed to get buffer size: {hr:08X}")
            }
            Self::GetRenderClient(hr) => {
                format!("audio_monitor_init_wasapi: Failed to get IAudioRenderClient: {hr:08X}")
            }
            Self::Start(hr) => {
                format!("audio_monitor_init_wasapi: Failed to start audio: {hr:08X}")
            }
        }
    }
}
