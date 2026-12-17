//! P2-16.2 — the audio-kernels bench vs the C baseline (the P0-17 harness).
//!
//! `audio_kernels` — one kernel-suite pass over the ported
//! [`obs_audio_mix::kernels`]: the stereo 6-mix scalar gain
//! (`apply_audio_volume` → `multiply_output_audio`, obs-source.c:5335/5252),
//! the stereo 1024-frame sine-law balance (`process_audio_balancing`,
//! 4000), the 5.1 1024-frame downmix (`downmix_to_mono_planar`, 3980) and
//! the stereo 6-mix mask replicate (`clear_or_replicate_mixes`, the
//! `process_audio_source_tick` block, 5442). The destructive kernels'
//! inputs are restored per pass by copying precomputed ramp planes (the
//! `deque_peek_front` production shape — a copy, not a recompute); the
//! restore is part of BOTH sides' measured pass and uses the same
//! primitive on both. The initial ramp values are the golden generator's
//! (`test/golden/gen/p216_kernels.c` — keep the formulas in sync).
//!
//! The C baseline is the same workload in `test/ref-bench/ref-bench.c`
//! (`audio_kernels` — the verbatim kernel copies, the `mix_audio`
//! precedent); both emit the canonical bench JSON (schema 1). The workload
//! is NOT in `test/ref-bench/baseline.json` (the P0-17.4 baseline follows
//! its own re-baseline protocol; `compare.py` ignores current-side benches
//! without baseline entries) — the numbers live in
//! `docs/rust-rewrite/benchmarks.md` (§ P2-16 audio kernels).
//!
//! Run:
//!   cargo bench -p obs-audio-mix --bench p216_kernels   criterion report
//!   cargo bench -p obs-audio-mix --bench p216_kernels -- --gate   canonical JSON
//!
//! The `cpu_model`/`fmt_g9`/`gate_median` helpers mirror
//! `crates/obs-math/benches/p017.rs` (benches cannot import each other).

use obs_audio_mix::kernels::{self, BalanceType};
use std::hint::black_box;
use std::time::Instant;

/// Gate mode: fixed runs, same default as the C runner.
const GATE_RUNS: usize = 30;
/// Gate mode: untimed runs before the timed ones.
const GATE_WARMUP: usize = 2;

const FRAMES: usize = 1024;
/// `MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES` — one mix block.
const MIX_BLOCK: usize = 8 * FRAMES;
/// The gain/balance workload constants — identical to the C runner
/// (`AK_VOL`/`AK_BALANCE`/`AK_MIXERS` in test/ref-bench/ref-bench.c).
const VOL: f32 = 0.5;
const BALANCE: f32 = 0.25;

/// The golden generator's plane ramp (keep in sync).
fn ramp(ch: usize, f: usize) -> f32 {
    ((ch * 131 + f) % 256) as f32 / 255.0 - 0.5
}

/// The golden generator's full-buffer fill (keep in sync).
fn full_ramp(mix: usize, ch: usize, f: usize) -> f32 {
    ((mix * 17 + ch * 53 + f) % 256) as f32 / 255.0 - 0.5
}

/// One kernel-suite pass (mirrors the C `work_audio_kernels`): restore the
/// destructive kernels' inputs by copying the precomputed ramp planes (the
/// kernel footprint only — stereo planes 0-1, the six mono planes), then run
/// the four kernels. Returns a sink value (defeats elimination).
fn kernels_pass(
    vol: &mut [f32],
    bal: &mut [f32],
    mono: &mut [f32],
    mask: &mut [f32],
    vol_src: &[f32],
    bal_src: &[f32],
    mono_src: &[f32],
) -> f32 {
    for mix in 0..6 {
        let start = mix * MIX_BLOCK;
        vol[start..start + 2 * FRAMES]
            .copy_from_slice(&vol_src[mix * 2 * FRAMES..(mix + 1) * 2 * FRAMES]);
    }
    bal.copy_from_slice(bal_src);
    mono.copy_from_slice(mono_src);

    kernels::apply_audio_volume(vol, 0xFF, 0xFF, 2, VOL);
    {
        // Stack plane arrays (split_at_mut — no per-pass allocation; the
        // bench measures the kernels, not wrapper allocations. Source's
        // per-packet plane-ref Vec is per-ingest-packet overhead).
        let (p0, rest) = bal.split_at_mut(FRAMES);
        let (p1, _) = rest.split_at_mut(FRAMES);
        let mut refs: [&mut [f32]; 2] = [p0, p1];
        kernels::process_audio_balancing(&mut refs, FRAMES, BALANCE, BalanceType::SineLaw);
    }
    {
        let (p0, r1) = mono.split_at_mut(FRAMES);
        let (p1, r2) = r1.split_at_mut(FRAMES);
        let (p2, r3) = r2.split_at_mut(FRAMES);
        let (p3, r4) = r3.split_at_mut(FRAMES);
        let (p4, r5) = r4.split_at_mut(FRAMES);
        let (p5, _) = r5.split_at_mut(FRAMES);
        let mut refs: [&mut [f32]; 6] = [p0, p1, p2, p3, p4, p5];
        kernels::downmix_to_mono_planar(&mut refs, 6, FRAMES);
    }
    kernels::clear_or_replicate_mixes(mask, FRAMES, 2, 0xFF, 0xFF, false);

    vol[5 * MIX_BLOCK + 2 * FRAMES - 1]
        + bal[0]
        + mono[6 * FRAMES - 1]
        + mask[5 * MIX_BLOCK + 2 * FRAMES - 1]
}

/// The stable mask-buffer initial fill (mirrors the C `init_data`: mix 0 =
/// the ramp — the read-only copy source; everything else -0.25).
fn init_mask(mask: &mut [f32]) {
    for mix in 0..6 {
        for ch in 0..8 {
            for f in 0..FRAMES {
                mask[(mix * 8 + ch) * FRAMES + f] = if mix == 0 { ramp(ch, f) } else { -0.25 };
            }
        }
    }
}

fn bench_audio_kernels(c: &mut criterion::Criterion) {
    let mut vol = vec![0.0f32; 6 * MIX_BLOCK];
    let mut bal = vec![0.0f32; 2 * FRAMES];
    let mut mono = vec![0.0f32; 6 * FRAMES];
    let mut mask = vec![0.0f32; 6 * MIX_BLOCK];
    init_mask(&mut mask);
    let (vol_src, bal_src, mono_src) = init_sources();
    c.bench_function("audio_kernels", |bench| {
        bench.iter(|| {
            black_box(kernels_pass(
                &mut vol, &mut bal, &mut mono, &mut mask, &vol_src, &bal_src, &mono_src,
            ))
        })
    });
}

/// The precomputed reset sources (the ramp values, computed once — the
/// per-pass restore then copies them, mirroring the C `init_data`).
fn init_sources() -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let vol_src: Vec<f32> = (0..6)
        .flat_map(|mix| (0..2).flat_map(move |ch| (0..FRAMES).map(move |f| full_ramp(mix, ch, f))))
        .collect();
    let bal_src: Vec<f32> = (0..2)
        .flat_map(|ch| (0..FRAMES).map(move |f| ramp(ch, f)))
        .collect();
    let mono_src: Vec<f32> = (0..6)
        .flat_map(|ch| (0..FRAMES).map(move |f| ramp(ch, f)))
        .collect();
    (vol_src, bal_src, mono_src)
}

/// Median of `GATE_RUNS` timed runs, in ns per work unit (same contract as
/// the C runner).
fn gate_median(ns_per_run: &[f64]) -> f64 {
    let mut s = ns_per_run.to_vec();
    s.sort_by(f64::total_cmp);
    s[GATE_RUNS / 2]
}

fn fmt_g9(v: f64) -> String {
    format!("{:.9e}", v)
}

fn cpu_model() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(data) = std::fs::read_to_string("/proc/cpuinfo") {
            for line in data.lines() {
                let key = if line.starts_with("model name") {
                    Some("model name")
                } else if line.starts_with("Model") {
                    Some("Model")
                } else if line.starts_with("Hardware") {
                    Some("Hardware")
                } else {
                    None
                };
                let Some(key) = key else { continue };
                let Some(rest) = line.get(key.len()..) else {
                    continue;
                };
                let Some(val) = rest.split_once(':').map(|(_, v)| v.trim()) else {
                    continue;
                };
                return val.to_owned();
            }
        }
    }
    "unknown".to_owned()
}

fn gate() {
    let mut vol = vec![0.0f32; 6 * MIX_BLOCK];
    let mut bal = vec![0.0f32; 2 * FRAMES];
    let mut mono = vec![0.0f32; 6 * FRAMES];
    let mut mask = vec![0.0f32; 6 * MIX_BLOCK];
    init_mask(&mut mask);
    let (vol_src, bal_src, mono_src) = init_sources();

    for _ in 0..GATE_WARMUP {
        black_box(kernels_pass(
            &mut vol, &mut bal, &mut mono, &mut mask, &vol_src, &bal_src, &mono_src,
        ));
    }
    let mut times = Vec::with_capacity(GATE_RUNS);
    for _ in 0..GATE_RUNS {
        let t = Instant::now();
        black_box(kernels_pass(
            &mut vol, &mut bal, &mut mono, &mut mask, &vol_src, &bal_src, &mono_src,
        ));
        times.push(t.elapsed().as_nanos() as f64);
    }

    println!("{{");
    println!("  \"schema\": 1,");
    println!("  \"side\": \"rust\",");
    println!("  \"os\": \"{}\",", std::env::consts::OS);
    println!("  \"arch\": \"{}\",", std::env::consts::ARCH);
    println!("  \"cpu\": \"{}\",", cpu_model());
    println!("  \"benches\": {{");
    println!(
        "    \"audio_kernels\": {{\"iters\": 1, \"runs\": {}, \"ns_per_op\": {}}}",
        GATE_RUNS,
        fmt_g9(gate_median(&times))
    );
    println!("  }}");
    println!("}}");
}

fn main() {
    if std::env::args().skip(1).any(|a| a == "--gate") {
        gate();
        return;
    }
    let mut c = criterion::Criterion::default();
    bench_audio_kernels(&mut c);
}
