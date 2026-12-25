// P2-03.2: link the system libswscale + libavutil for the feature-gated
// scaler FFI (`obs_media_io::scaler_ffmpeg`, Cargo feature `swscale`).
//
// ADR 0005 rule 5: native dependencies come from system packages —
// `pkg-config` resolves libswscale/libavutil, nothing is downloaded (no
// network in build.rs). The house pattern is the pulse crate's build.rs
// (obs-audio-monitor-pulse), with one addition: the feature gate.
// obs-media-io is a CORE crate — every workspace member (and CI's lint,
// test and conformance jobs) builds on machines without libswscale — so
// this script is a no-op unless the `swscale` feature is enabled. With the
// feature, a missing libswscale-dev/libavutil-dev fails the build with the
// install hint (same contract as the pulse backend's hard assert).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_SWSCALE").is_none() {
        // Feature off: no pkg-config probe, no link flags — the crate stays
        // portable (the scaler_ffmpeg module is cfg-gated on the same flag).
        return;
    }
    let out = std::process::Command::new("pkg-config")
        .args(["--cflags", "--libs", "libswscale", "libavutil"])
        .output()
        .unwrap_or_else(|e| panic!("cannot run pkg-config for libswscale/libavutil: {e}"));
    assert!(
        out.status.success(),
        "pkg-config libswscale libavutil failed — install the FFmpeg dev \
         packages (libswscale-dev, libavutil-dev; docs/rust-rewrite/BUILDING.md)"
    );
    for word in String::from_utf8_lossy(&out.stdout).split_whitespace() {
        if let Some(lib) = word.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={lib}");
        } else if let Some(dir) = word.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={dir}");
        }
        // `-I` flags: the FFmpeg headers live in the default include path.
    }
}
