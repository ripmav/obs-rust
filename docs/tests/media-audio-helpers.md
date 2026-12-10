# Test matrix: obs-media-io audio helpers (P2-01.2)

- Test file / issue: `crates/obs-media-io/src/audio.rs` (inline `#[cfg(test)] mod tests`)
- Task: P2-01.2
- Golden files: none (expected values copied from the conformance vectors
  `test/conformance/vectors/mediaconv/40-audio-enums.expected` and
  `41-audio-time.expected` — C reference output, golden)

Spec: S-013 R07–R09. Crate: `crates/obs-media-io`, module `audio`.

| Case                      | Input                                                                                                   | Expected                                                                                                                                                   | Platforms             | Status |
| ------------------------- | ------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `ainfo_vector_40`         | all 37 `ainfo` cases of vector 40 (fmt 0..9/99 × spk 0..9/99, frames 0/1/480/1024/0xffffffff)           | channels, bytes_per_channel, planar, planes, size, total exactly as the vector                                                                             | Linux, Windows, macOS | pass   |
| `all_layouts_x_formats`   | every defined layout (Unknown..7.1) × every defined format (Unknown..FloatPlanar) × frames {0, 1, 1024} | helpers equal the closed-form C semantics (channel map, byte map, planar set, size formulas)                                                               | Linux, Windows, macOS | pass   |
| `audio_time_vector_41`    | all 29 non-crash cases of vector 41 (rates 3/44100/48000/96000/1e9/0, inputs 0..u64::MAX)               | wrapping-`u64` results exactly as the vector (e.g. rate 1, u64::MAX → 18446744072709551616)                                                                | Linux, Windows, macOS | pass   |
| `zero_sample_rate_errors` | `audio_frames_to_ns(0, 0)`, `audio_frames_to_ns(0, 48000)`, `ns_to_audio_frames(0, 5)`                  | `Err(ZeroSampleRate)` (D-3: C divides by zero / SIGFPE; vector 41 records `result crash`), the port is typed; `ns_to_audio_frames(0, 5)` = 0 (C: no crash) | Linux, Windows, macOS | pass   |
| `mul_div64_wrapping`      | (0,5,3), (10,3,4), (u64::MAX,1e9,1), (1e15,1e15,1e9)                                                    | 0, 7, 18446744072709551616, 3875820019684212736 (= 10^21 mod 2^64 — wrapping, not the exact value)                                                         | Linux, Windows, macOS | pass   |
| `mul_div64_div0_panics`   | `util_mul_div64(1, 2, 0)`                                                                               | panics (D-1: the reference raises SIGFPE)                                                                                                                  | Linux, Windows, macOS | pass   |

Notes: R09 is **wrapping** `u64` arithmetic (the C formula operation for
operation), not the exact 128-bit value — `obs-util-small::util_mul_div64`
saturates and deliberately does not match vector 41; the crate keeps its own
port. Local `run.sh check mediaconv`: 41 is the known host-dependent UB case
(aarch64 unsigned div-by-zero returns 0 instead of trapping, so the C runner
prints a value where the committed vector says `result crash`); 40 passes.
