//! Shared test infrastructure (skipped by the conformance-vector checker —
//! `test/conformance/check.sh` only reads `scripts/` + `vectors/`): the fake
//! PulseAudio server ([`pafake`]) + the fake resampler.

pub mod pafake;
