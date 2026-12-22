//! The `blog` sink for the ported sources (S-055 §7).
//!
//! The C reference logs through `blog(level, "pulse-am: " msg, ...)` — the
//! wrapper's `blog` macro prepends the `pulse-am: ` prefix, and the
//! conformance harness compares the full line text (Q-6: the log typos are
//! part of the vectors). The port keeps a process-global handler, set once
//! by the caller (the engine port / the tests); with no handler installed
//! nothing is emitted (C's default sink is libobs's log system — not part of
//! this crate's universe).

/// The C `blog` levels the pulse backend uses (S-001 §3: lower numbers are
/// more severe).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// C `LOG_INFO`.
    Info,
    /// C `LOG_WARNING`.
    Warning,
    /// C `LOG_ERROR`.
    Error,
}

type LogFn = fn(Level, &str);

static LOGGER: std::sync::Mutex<Option<LogFn>> = std::sync::Mutex::new(None);

/// Install (or remove, with `None`) the log handler. Idempotent.
pub fn set_log_handler(handler: Option<LogFn>) {
    *LOGGER.lock().expect("log handler mutex poisoned") = handler;
}

/// One `blog` line of the C reference. The `pulse-am: ` prefix is added here
/// (the C wrapper's macro does the same), so handlers see exactly the text
/// the vectors compare.
pub(crate) fn log(level: Level, args: std::fmt::Arguments<'_>) {
    if let Some(handler) = *LOGGER.lock().expect("log handler mutex poisoned") {
        handler(level, &format!("pulse-am: {args}"));
    }
}
