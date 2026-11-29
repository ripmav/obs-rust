// Embeds the `longPathAware` Win32 manifest into Rust-built final
// artifacts (the test binaries and `obs-cli`) — NOT into the staticlib
// (link args of this kind are no-ops for staticlibs, and the production
// libobs gets obs-studio's own manifest from its CMake build).
//
// Why: the P1-07.1 Done-when needs >260-char path tests on Windows. The
// wide Win32 APIs only reach beyond MAX_PATH in a long-path-aware
// process (this manifest or the system-wide LongPathsEnabled value — the
// CI runners have neither; the pinned obs-studio manifest has no
// longPathAware either, so the C reference is MAX_PATH-limited in an
// unaware host too). With awareness, the port's wide API calls are
// exercised at full length — a port that truncated at MAX_PATH or used
// the ANSI APIs would fail the tests. The ported code itself is the C
// call sequence either way (the awareness is a property of the host
// process, not the code).
fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        let manifest_dir =
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo");
        let manifest = std::path::Path::new(&manifest_dir).join("longpath.manifest");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=longpath.manifest");
}
