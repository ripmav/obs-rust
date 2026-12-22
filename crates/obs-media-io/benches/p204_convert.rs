//! P2-04.4 — the six format converters vs the C baseline (the P0-17 harness).
//!
//! All six pure converters of `libobs/media-io/format-conversion.c` (the
//! P2-04.1/.2 ports in [`obs_media_io::convert`]) against the C baseline —
//! one 1920×1080 frame per run each, the `nv12_to_rgb` pattern:
//!
//! | bench (JSON key)        | Rust port                | C workload (ref-bench.c)        |
//! | ----------------------- | ------------------------ | ------------------------------- |
//! | `compress_uyvx_to_i420` | `compress_uyvx_to_i420`  | same name                       |
//! | `compress_uyvx_to_nv12` | `compress_uyvx_to_nv12`  | same name                       |
//! | `convert_uyvx_to_i444`  | `convert_uyvx_to_i444`   | same name                       |
//! | `decompress_420`        | `decompress_420`         | same name                       |
//! | `nv12_to_rgb`           | `decompress_nv12`        | `nv12_to_rgb` (the P0-17 name — |
//! |                         |                          | the C baseline entry it gates)  |
//! | `decompress_422`        | `decompress_422`         | same name                       |
//!
//! The five non-P0-17 workloads were added to `test/ref-bench/ref-bench.c`
//! with P2-04.4; the buffers, fills and arguments here mirror that harness
//! EXACTLY (keep them in sync): the shared UYVX gradient input (the same
//! deterministic formula family as the `nv12_to_rgb` input), the I420 input
//! for `decompress_420`, and the Q-4 linesize-as-pixel-count call shape for
//! `decompress_422` (conformance vector 25, `leading_lum = true` — YUY2;
//! the trail branch is the same loop with a different mask) with the same
//! one-row input slack the last row's over-read lands in.
//!
//! The workloads are NOT in `test/ref-bench/baseline.json` yet (no x86_64
//! baseline numbers exist for them — the P2-16 precedent: `compare.py`
//! ignores current-side benches without baseline entries; a CI re-baseline
//! adopts them later). The P2-04.4 done-when ("≥ C speed on x86_64") is
//! read off the same-run `--ratio` report of the CI `benchmarks` job
//! (`docs/rust-rewrite/benchmarks.md` § P2-04.4). Note the Rust side is the
//! SCALAR port — the P2-04.3 `std::simd` port is still deferred, so the
//! ratio may exceed 1.0 on x86_64 until then.
//!
//! Run:
//!   cargo bench -p obs-media-io --bench p204_convert            criterion report
//!   cargo bench -p obs-media-io --bench p204_convert -- --gate  canonical JSON
//!
//! The `cpu_model`/`fmt_g9`/`gate_median` helpers mirror
//! `crates/obs-math/benches/p017.rs` (benches cannot import each other).

use obs_media_io::convert::{
    compress_uyvx_to_i420, compress_uyvx_to_nv12, convert_uyvx_to_i444, decompress_420,
    decompress_422, decompress_nv12,
};
use std::hint::black_box;
use std::time::Instant;

/// Gate mode: fixed runs, same default as the C runner.
const GATE_RUNS: usize = 30;
/// Gate mode: untimed runs before the timed ones.
const GATE_WARMUP: usize = 2;

/// The frame geometry — identical to the C runner (`CONV_W`/`CONV_H`).
const W: usize = 1920;
const H: usize = 1080;
/// The UYVX input linesize (bytes): 4 bytes/pixel.
const ILS: u32 = (W * 4) as u32;
/// The packed 32-bit output linesize (bytes).
const OLS: u32 = (W * 4) as u32;

/// All workload buffers — mirrors the C harness's statics (one buffer set
/// per workload, as there; the fills mirror `init_data` exactly).
struct Workloads {
    /// UYVX input (shared by the three compress/convert workloads).
    uyvx_in: Vec<u8>,
    /// decompress_420 input (I420) + output (packed 420).
    i420_y: Vec<u8>,
    i420_u: Vec<u8>,
    i420_v: Vec<u8>,
    packed420: Vec<u8>,
    /// compress_uyvx_to_i420 outputs.
    c_i420_y: Vec<u8>,
    c_i420_u: Vec<u8>,
    c_i420_v: Vec<u8>,
    /// compress_uyvx_to_nv12 outputs (chroma: interleaved U V).
    c_nv12_y: Vec<u8>,
    c_nv12_chroma: Vec<u8>,
    /// convert_uyvx_to_i444 outputs (Q-3: U/V use the luma stride).
    c_i444_y: Vec<u8>,
    c_i444_u: Vec<u8>,
    c_i444_v: Vec<u8>,
    /// nv12_to_rgb (decompress_nv12): the NV12 input (the P0-17 buffers,
    /// same fills as the C `nv12_y`/`nv12_uv`) + the packed 444 output.
    nv12_y: Vec<u8>,
    nv12_uv: Vec<u8>,
    packed444: Vec<u8>,
    /// decompress_422 input (YUY2, Q-4 shape: the row byte stride is the
    /// pixel count, so row y starts at y*W and reads W*2 bytes — the last
    /// row's window ends one row past the payload, in the slack; the fill
    /// covers it deterministically) + output.
    packed422_in: Vec<u8>,
    packed422: Vec<u8>,
}

impl Workloads {
    fn new() -> Self {
        let mut wl = Self {
            uyvx_in: vec![0u8; W * H * 4],
            i420_y: vec![0u8; W * H],
            i420_u: vec![0u8; (W / 2) * (H / 2)],
            i420_v: vec![0u8; (W / 2) * (H / 2)],
            packed420: vec![0u8; W * H * 4],
            c_i420_y: vec![0u8; W * H],
            c_i420_u: vec![0u8; (W / 2) * (H / 2)],
            c_i420_v: vec![0u8; (W / 2) * (H / 2)],
            c_nv12_y: vec![0u8; W * H],
            c_nv12_chroma: vec![0u8; W * (H / 2)],
            c_i444_y: vec![0u8; W * H],
            c_i444_u: vec![0u8; W * H],
            c_i444_v: vec![0u8; W * H],
            nv12_y: vec![0u8; W * H],
            nv12_uv: vec![0u8; W * (H / 2)],
            packed444: vec![0u8; W * H * 4],
            // The Q-4 slack row (covered by the fill's last row window).
            packed422_in: vec![0u8; H * W + W],
            packed422: vec![0u8; W * H * 4],
        };
        wl.fill();
        wl
    }

    /// The deterministic gradient fills — the C `init_data` formulas
    /// (keep in sync with test/ref-bench/ref-bench.c).
    fn fill(&mut self) {
        for y in 0..H {
            for x in 0..W {
                let p = &mut self.uyvx_in[(y * W + x) * 4..][..4];
                p[0] = ((x * 5 + y * 11 + 128) & 0xff) as u8; // U
                p[1] = ((x * 7 + y * 13) & 0xff) as u8; // Y
                p[2] = ((x * 9 + y * 3 + 128) & 0xff) as u8; // V
                p[3] = ((x * 3 + y * 5) & 0xff) as u8; // X — never read
            }
        }
        for y in 0..H {
            for x in 0..W {
                self.i420_y[y * W + x] = ((x * 7 + y * 13) & 0xff) as u8;
                self.nv12_y[y * W + x] = ((x * 7 + y * 13) & 0xff) as u8;
            }
        }
        for cy in 0..H / 2 {
            for cx in 0..W / 2 {
                self.i420_u[cy * (W / 2) + cx] = ((cx * 5 + cy * 11 + 128) & 0xff) as u8;
                self.i420_v[cy * (W / 2) + cx] = ((cx * 9 + cy * 3 + 128) & 0xff) as u8;
                // The C nv12_uv fill (chroma row y, chroma column x):
                // interleaved U at byte 2x, V at byte 2x+1 of the row.
                self.nv12_uv[cy * W + cx * 2] = ((cx * 5 + cy * 11 + 128) & 0xff) as u8;
                self.nv12_uv[cy * W + cx * 2 + 1] = ((cx * 9 + cy * 3 + 128) & 0xff) as u8;
            }
        }
        for y in 0..H {
            // Q-4: the row reads W/2 input words (they cover W pixels =
            // W*2 bytes) at the byte stride W — the row windows tile the
            // whole buffer, the one-row slack included (every byte gets a
            // deterministic formula value; as in the C `init_data`).
            for w in 0..W / 2 {
                for j in 0..4 {
                    self.packed422_in[y * W + w * 4 + j] = ((w * 7 + y * 13 + j * 31) & 0xff) as u8;
                }
            }
        }
    }
}

// One pass of each workload (mirrors the C `work_*` functions — the
// arguments are the production shapes; the return value is the sink the C
// `conv_sink` accumulates).

fn pass_compress_i420(wl: &mut Workloads) -> u32 {
    compress_uyvx_to_i420(
        &wl.uyvx_in,
        ILS,
        0,
        H as u32,
        &mut wl.c_i420_y,
        &mut wl.c_i420_u,
        &mut wl.c_i420_v,
        [W as u32, (W / 2) as u32, (W / 2) as u32],
    );
    wl.c_i420_y[0] as u32 + wl.c_i420_u[0] as u32 + wl.c_i420_v[0] as u32
}

fn pass_compress_nv12(wl: &mut Workloads) -> u32 {
    compress_uyvx_to_nv12(
        &wl.uyvx_in,
        ILS,
        0,
        H as u32,
        &mut wl.c_nv12_y,
        &mut wl.c_nv12_chroma,
        [W as u32, W as u32],
    );
    wl.c_nv12_y[0] as u32 + wl.c_nv12_chroma[0] as u32 + wl.c_nv12_chroma[1] as u32
}

fn pass_convert_i444(wl: &mut Workloads) -> u32 {
    convert_uyvx_to_i444(
        &wl.uyvx_in,
        ILS,
        0,
        H as u32,
        &mut wl.c_i444_y,
        &mut wl.c_i444_u,
        &mut wl.c_i444_v,
        [W as u32, W as u32, W as u32], // Q-3: U/V use the luma stride
    );
    wl.c_i444_y[0] as u32 + wl.c_i444_u[0] as u32 + wl.c_i444_v[0] as u32
}

fn pass_decompress_420(wl: &mut Workloads) -> u32 {
    decompress_420(
        [&wl.i420_y, &wl.i420_u, &wl.i420_v],
        [W as u32, (W / 2) as u32, (W / 2) as u32],
        0,
        H as u32,
        &mut wl.packed420,
        OLS,
    );
    wl.packed420[0] as u32 + wl.packed420[W * 4 - 1] as u32
}

/// The `nv12_to_rgb` workload: the P0-17 buffers/fills through the Rust
/// `decompress_nv12` (the C baseline entry `nv12_to_rgb` is what it gates).
fn pass_decompress_nv12(wl: &mut Workloads) -> u32 {
    decompress_nv12(
        [&wl.nv12_y, &wl.nv12_uv],
        [W as u32, W as u32],
        0,
        H as u32,
        &mut wl.packed444,
        OLS,
    );
    wl.packed444[0] as u32 + wl.packed444[W * 4 - 1] as u32
}

fn pass_decompress_422(wl: &mut Workloads) -> u32 {
    // Q-4 shape: in_linesize is the pixel count (W) although it is also the
    // row byte stride (vector 25); leading_lum = true (YUY2).
    decompress_422(
        &wl.packed422_in,
        W as u32,
        0,
        H as u32,
        &mut wl.packed422,
        OLS,
        true,
    );
    wl.packed422[0] as u32 + wl.packed422[W * 4 - 1] as u32
}

// ------------------------------------------------------------- criterion

fn bench_compress_i420(c: &mut criterion::Criterion) {
    let mut wl = Workloads::new();
    c.bench_function("compress_uyvx_to_i420", |b| {
        b.iter(|| black_box(pass_compress_i420(&mut wl)))
    });
}

fn bench_compress_nv12(c: &mut criterion::Criterion) {
    let mut wl = Workloads::new();
    c.bench_function("compress_uyvx_to_nv12", |b| {
        b.iter(|| black_box(pass_compress_nv12(&mut wl)))
    });
}

fn bench_convert_i444(c: &mut criterion::Criterion) {
    let mut wl = Workloads::new();
    c.bench_function("convert_uyvx_to_i444", |b| {
        b.iter(|| black_box(pass_convert_i444(&mut wl)))
    });
}

fn bench_decompress_420(c: &mut criterion::Criterion) {
    let mut wl = Workloads::new();
    c.bench_function("decompress_420", |b| {
        b.iter(|| black_box(pass_decompress_420(&mut wl)))
    });
}

fn bench_nv12_to_rgb(c: &mut criterion::Criterion) {
    let mut wl = Workloads::new();
    c.bench_function("nv12_to_rgb", |b| {
        b.iter(|| black_box(pass_decompress_nv12(&mut wl)))
    });
}

fn bench_decompress_422(c: &mut criterion::Criterion) {
    let mut wl = Workloads::new();
    c.bench_function("decompress_422", |b| {
        b.iter(|| black_box(pass_decompress_422(&mut wl)))
    });
}

// ------------------------------------------------------------------ gate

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

/// One workload's gate runs: `GATE_WARMUP` untimed warmups + `GATE_RUNS`
/// timed runs, the median in ns per run (one 1080p frame).
fn gate_run(wl: &mut Workloads, mut f: impl FnMut(&mut Workloads) -> u32) -> f64 {
    for _ in 0..GATE_WARMUP {
        black_box(f(wl));
    }
    let mut times = Vec::with_capacity(GATE_RUNS);
    for _ in 0..GATE_RUNS {
        let t = Instant::now();
        black_box(f(wl));
        times.push(t.elapsed().as_nanos() as f64);
    }
    gate_median(&times)
}

fn gate() {
    let mut wl = Workloads::new();
    let i420 = gate_run(&mut wl, pass_compress_i420);
    let nv12 = gate_run(&mut wl, pass_compress_nv12);
    let i444 = gate_run(&mut wl, pass_convert_i444);
    let d420 = gate_run(&mut wl, pass_decompress_420);
    let to_rgb = gate_run(&mut wl, pass_decompress_nv12);
    let d422 = gate_run(&mut wl, pass_decompress_422);

    println!("{{");
    println!("  \"schema\": 1,");
    println!("  \"side\": \"rust\",");
    println!("  \"os\": \"{}\",", std::env::consts::OS);
    println!("  \"arch\": \"{}\",", std::env::consts::ARCH);
    println!("  \"cpu\": \"{}\",", cpu_model());
    println!("  \"benches\": {{");
    println!(
        "    \"compress_uyvx_to_i420\": {{\"iters\": 1, \"runs\": {}, \"ns_per_op\": {}}},",
        GATE_RUNS,
        fmt_g9(i420)
    );
    println!(
        "    \"compress_uyvx_to_nv12\": {{\"iters\": 1, \"runs\": {}, \"ns_per_op\": {}}},",
        GATE_RUNS,
        fmt_g9(nv12)
    );
    println!(
        "    \"convert_uyvx_to_i444\": {{\"iters\": 1, \"runs\": {}, \"ns_per_op\": {}}},",
        GATE_RUNS,
        fmt_g9(i444)
    );
    println!(
        "    \"decompress_420\": {{\"iters\": 1, \"runs\": {}, \"ns_per_op\": {}}},",
        GATE_RUNS,
        fmt_g9(d420)
    );
    // The P0-17 workload name — the C baseline entry this gates.
    println!(
        "    \"nv12_to_rgb\": {{\"iters\": 1, \"runs\": {}, \"ns_per_op\": {}}},",
        GATE_RUNS,
        fmt_g9(to_rgb)
    );
    println!(
        "    \"decompress_422\": {{\"iters\": 1, \"runs\": {}, \"ns_per_op\": {}}}",
        GATE_RUNS,
        fmt_g9(d422)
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
    bench_compress_i420(&mut c);
    bench_compress_nv12(&mut c);
    bench_convert_i444(&mut c);
    bench_decompress_420(&mut c);
    bench_nv12_to_rgb(&mut c);
    bench_decompress_422(&mut c);
}
