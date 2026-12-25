// Feature-gated FFI linking for the FFmpeg-backed scaler (P2-03.2,
// `swscale` → src/scaler_ffmpeg.rs) + resampler (P2-06.2, `swresample` →
// src/resampler_swresample.rs).
//
// ADR 0005 rule 5: native dependencies come from system packages —
// `pkg-config` resolves libswscale/libswresample/libavutil, nothing is
// downloaded (no network in build.rs). The house pattern is the pulse
// crate's build.rs (obs-audio-monitor-pulse), with one addition: the
// feature gates. obs-media-io is a CORE crate — every workspace member
// (and CI's lint, test and conformance jobs) builds on machines without
// these libs — so this script is a no-op unless a feature is enabled. With
// a feature, a missing libsw*-dev/libavutil-dev fails the build with the
// install hint (same contract as the pulse backend's hard assert).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let swscale = std::env::var_os("CARGO_FEATURE_SWSCALE").is_some();
    let swresample = std::env::var_os("CARGO_FEATURE_SWRESAMPLE").is_some();
    if !swscale && !swresample {
        // Both features off: the default portable build — no pkg-config
        // probe, no link flags (the FFI modules are cfg-gated on the same
        // flags).
        return;
    }

    let mut packages: Vec<&str> = Vec::new();
    if swscale {
        packages.push("libswscale");
    }
    if swresample {
        packages.push("libswresample");
    }
    packages.push("libavutil");

    // Hard-fail with an install hint when a feature is on but the libraries
    // are absent.
    let output = std::process::Command::new("pkg-config")
        .arg("--libs")
        .args(&packages)
        .output()
        .unwrap_or_else(|e| panic!("cannot run pkg-config for {}: {e}", packages.join(" ")));
    if !output.status.success() {
        panic!(
            "pkg-config {} failed — install the FFmpeg development packages\n\
             (e.g. on Debian/Ubuntu: sudo apt install libswscale-dev libswresample-dev \
             libavutil-dev; or macOS Homebrew: brew install ffmpeg). See \
             docs/rust-rewrite/BUILDING.md.",
            packages.join(" ")
        );
    }

    // Emit the pkg-config `--libs` tokens as cargo link directives:
    // `-L<dir>` → link-search, `-l<name>` → link-lib. pkg-config may emit the
    // bare form (`-lswscale`) or the exact-filename form (`-l:libswscale.so` —
    // NixOS-style .pc files). rustc's `-l` cannot express `-l:` (the `dylib=`
    // form would make the linker search `liblibswscale.so` → link failure), so
    // normalize `libX.so` / `libX.dylib` / `libX.a` to the bare name `X`: both
    // forms then emit `dylib=X`, linking the same library. (No `-I` handling:
    // the FFI is raw `extern "C"` decls — no C is compiled here, and the
    // headers live in the default include path.)
    let libs = String::from_utf8_lossy(&output.stdout);
    for token in libs.split_whitespace() {
        if let Some(dir) = token.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={dir}");
        } else if let Some(name) = token.strip_prefix("-l") {
            let name = name.trim_start_matches(':');
            let bare = name
                .strip_prefix("lib")
                .and_then(|n| {
                    [".so", ".dylib", ".a"]
                        .iter()
                        .find_map(|ext| n.strip_suffix(*ext))
                })
                .filter(|n| !n.is_empty());
            println!("cargo:rustc-link-lib=dylib={}", bare.unwrap_or(name));
        }
    }
}
