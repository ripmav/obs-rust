// P2-06.2: the `swresample` feature gate for the swresample-backed
// `Resampler` (src/resampler_swresample.rs).
//
// `obs-media-io` is a CORE crate: the default build (feature off) stays
// pure Rust and portable — this script early-returns and links nothing.
// With `--features swresample`, pkg-config resolves `libswresample` +
// `libavutil` and their link flags are emitted here (not `#[link]` —
// pkg-config supplies the search paths; both would double-link; the
// P2-03.2 justification). The block is deliberately self-contained so it
// reconciles trivially with the in-flight P2-03.2 `swscale` build.rs
// (PR #177) at merge time.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var_os("CARGO_FEATURE_SWRESAMPLE").is_none() {
        // Feature off: the default portable build — nothing to do.
        return;
    }

    // Hard-fail with an install hint when the feature is on but the
    // libraries are absent.
    let output = std::process::Command::new("pkg-config")
        .args(["--libs", "libswresample", "libavutil"])
        .output()
        .expect("pkg-config not found on PATH (required with --features swresample)");
    if !output.status.success() {
        panic!(
            "libswresample/libavutil not found by pkg-config (feature `swresample` is on).\n\
             Install the development packages, e.g. on Debian/Ubuntu:\n\
             \x20   sudo apt install libswresample-dev libavutil-dev\n\
             or on macOS (Homebrew):\n\
             \x20   brew install ffmpeg\n\
             Or build without the feature (the default): cargo build -p obs-media-io"
        );
    }

    // Emit the pkg-config `--libs` tokens as cargo link directives:
    // `-L<dir>` → link-search, `-l<name>` → link-lib. (No `-I` handling:
    // the FFI is raw `extern "C"` decls — no C is compiled here.)
    let libs =
        String::from_utf8(output.stdout).expect("pkg-config --libs output is not valid UTF-8");
    for token in libs.split_whitespace() {
        if let Some(dir) = token.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={dir}");
        } else if let Some(name) = token.strip_prefix("-l") {
            // pkg-config may emit the bare form (`-lswresample`) or the
            // exact-filename form (`-l:libswresample.so` — NixOS-style
            // .pc files). rustc's `-l` cannot express `-l:` (the `dylib=`
            // form would make the linker search `liblibswresample.so` →
            // link failure), so normalize `libX.so` / `libX.dylib` /
            // `libX.a` to the bare name `X`: both forms then emit
            // `dylib=X`, linking the same library.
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
