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
// - `avc` (P2-18.4): `libobs/obs-avc.c` + `libobs/util/array-serializer.c`
//   + `libobs/util/bitstream.c` (the AVC helpers and the serializer /
//   bit-reader they build on). The bmem stubs the C needs
//   (`bmalloc`/`brealloc`/`bfree`/`bmemdup`) live in `c/dstr-shim.c`
//   (`bzalloc` is the `static inline` of `util/bmem.h` over `bmalloc` —
//   no stub needed). `obs-avc.c` includes `obs.h`, which pulls the
//   CMake-generated `obsconfig.h` — the conformance suite's stand-in in
//   `test/conformance/gen/` provides it (the same include run.sh uses).
// - `hevc` (P2-19.3): `libobs/obs-hevc.c` + `libobs/util/array-serializer.c`
//   (the HEVC helpers and the serializer they build on — no bitstream.c:
//   obs-hevc.c has no bit-reader path). Same bmem stubs + obsconfig.h
//   stand-in as `avc`.
// - `av1` (P2-20.3): `libobs/obs-av1.c` (the AV1 OBU helpers — no
//   serializer: the OBU framing is length-based, not Annex-B). Same bmem
//   stubs (`bzalloc`/`DARRAY` come over `obs.h` → `util/bmem.h` /
//   `util/darray.h`) + obsconfig.h stand-in as `avc`/`hevc`.

fn main() {
    let libobs = "../libobs";
    cc::Build::new()
        .file("c/dstr-shim.c")
        .file(format!("{libobs}/util/dstr.c"))
        .file(format!("{libobs}/util/utf8.c"))
        .file("c/calldata-shim.c")
        .file(format!("{libobs}/callback/calldata.c"))
        .file(format!("{libobs}/obs-nal.c"))
        .file(format!("{libobs}/obs-avc.c"))
        .file(format!("{libobs}/obs-hevc.c"))
        .file(format!("{libobs}/obs-av1.c"))
        .file(format!("{libobs}/util/array-serializer.c"))
        .file(format!("{libobs}/util/bitstream.c"))
        .include("c")
        .include(libobs)
        .include("../test/conformance/gen")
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
    println!("cargo:rerun-if-changed={libobs}/obs-avc.c");
    println!("cargo:rerun-if-changed={libobs}/obs-avc.h");
    println!("cargo:rerun-if-changed={libobs}/obs-hevc.c");
    println!("cargo:rerun-if-changed={libobs}/obs-hevc.h");
    println!("cargo:rerun-if-changed={libobs}/obs-av1.c");
    println!("cargo:rerun-if-changed={libobs}/obs-av1.h");
    println!("cargo:rerun-if-changed={libobs}/util/array-serializer.c");
    println!("cargo:rerun-if-changed={libobs}/util/array-serializer.h");
    println!("cargo:rerun-if-changed={libobs}/util/bitstream.c");
    println!("cargo:rerun-if-changed={libobs}/util/bitstream.h");
    println!("cargo:rerun-if-changed=../test/conformance/gen/obsconfig.h");
}
