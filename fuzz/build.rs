// Compiles the pinned C reference sources plus their shims into the fuzz
// harness, so the targets can run the same random op sequence on the Rust
// and the C implementation and compare them:
//
// - `dstr_ops` (P1-02.4): `libobs/util/dstr.c` + `utf8.c` (the case ops
//   drive the real UTF-8 ↔ wide path) + `c/dstr-shim.c` (the bmem
//   allocator stubs and the `static inline` wrappers).
// - `calldata_ops` (P1-20.3): `libobs/callback/calldata.c` +
//   `c/calldata-shim.c` (the `blog` record and the `static inline`
//   wrappers; the bmem stubs are shared from `c/dstr-shim.c`).
// - `nal_startcode` (P2-17.3): `libobs/obs-nal.c` (the Annex-B start-code
//   scanner; no shim needed — `obs-nal.h` only pulls the `util/c99defs.h`
//   macros).

fn main() {
    let libobs = "../libobs";
    cc::Build::new()
        .file("c/dstr-shim.c")
        .file(format!("{libobs}/util/dstr.c"))
        .file(format!("{libobs}/util/utf8.c"))
        .file("c/calldata-shim.c")
        .file(format!("{libobs}/callback/calldata.c"))
        .file(format!("{libobs}/obs-nal.c"))
        .include("c")
        .include(libobs)
        .flag_if_supported("-std=gnu11")
        .warnings(false) // C reference code; linted by its own build
        .compile("obs_fuzz_c");

    println!("cargo:rerun-if-changed=c/dstr-shim.c");
    println!("cargo:rerun-if-changed=c/calldata-shim.c");
    println!("cargo:rerun-if-changed={libobs}/util/dstr.c");
    println!("cargo:rerun-if-changed={libobs}/util/dstr.h");
    println!("cargo:rerun-if-changed={libobs}/util/utf8.c");
    println!("cargo:rerun-if-changed={libobs}/callback/calldata.c");
    println!("cargo:rerun-if-changed={libobs}/callback/calldata.h");
    println!("cargo:rerun-if-changed={libobs}/obs-nal.c");
    println!("cargo:rerun-if-changed={libobs}/obs-nal.h");
}
