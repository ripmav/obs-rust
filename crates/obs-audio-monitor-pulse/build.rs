// Links the system libpulse for the Linux (PulseAudio) half of the crate.
//
// ADR 0005 rule 5: native dependencies come from system packages — `pkg-config`
// resolves libpulse, nothing is downloaded (no network in build.rs). The pulse
// backend is Linux-only (`#[cfg(target_os = "linux")]`, the obs-util `os_sys`
// precedent); other targets build the stub backend and link nothing.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    let out = std::process::Command::new("pkg-config")
        .args(["--cflags", "--libs", "libpulse"])
        .output()
        .unwrap_or_else(|e| panic!("cannot run pkg-config for libpulse: {e}"));
    assert!(
        out.status.success(),
        "pkg-config libpulse failed — install libpulse-dev (docs/rust-rewrite/BUILDING.md)"
    );
    for word in String::from_utf8_lossy(&out.stdout).split_whitespace() {
        if let Some(lib) = word.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={lib}");
        } else if let Some(dir) = word.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={dir}");
        }
        // `-I` flags: the pulse headers live in the default include path.
    }
    println!("cargo:rerun-if-changed=build.rs");
}
