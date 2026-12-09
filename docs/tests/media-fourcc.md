# Test matrix: obs-media-io fourcc (P2-01.3)

- Test file / issue: `crates/obs-media-io/src/fourcc.rs` (inline `#[cfg(test)] mod tests`)
- Task: P2-01.3
- Golden files: none (the mapped/unmapped probes are the conformance vector
  `test/conformance/vectors/mediaconv/03-fourcc.expected`, cross-checked by
  `examples/mediaconv_dump.rs`)

Spec: S-013 R06, Q-7. Crate: `crates/obs-media-io`, module `fourcc`.

| Case                                     | Input                                                                                                                                                            | Expected                                                       | Platforms             | Status |
| ---------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------- | --------------------- | ------ |
| `fourcc_aliases_and_unknowns` (mapped)   | all 16 `MAKE_FOURCC` aliases of the C switch: UYVY/HDYC/UYNV/UYNY/uyv1/2vuy/2Vuy → UYVY; YUY2/Y422/V422/**VYUY**/YUNV/yuv2/yuvs → YUY2; YVYU → YVYU; Y800 → Y800 | the mapped `VideoFormat` (VYUY = YUY2, Q-7)                    | Linux, Windows, macOS | pass   |
| `fourcc_aliases_and_unknowns` (unmapped) | I420, NV12, YV12, BGRA, RGBA, "Y8 ", uyvy, yuy2, "Y16 ", yvyu, HDYc, UYVz                                                                                        | `VideoFormat::None` (case sensitive; planar/RGB codes unknown) | Linux, Windows, macOS | pass   |
| `fourcc_aliases_and_unknowns` (raw)      | 0x0, 0xffffffff, 0x59565955, 0x32595559, 0x55595659                                                                                                              | None, None, Uyvy, Yuy2, Yvyu                                   | Linux, Windows, macOS | pass   |
| `make_fourcc` packing                    | `make_fourcc(b'U', b'Y', b'V', b'Y')`                                                                                                                            | 0x59565955 (first char = lowest byte)                          | Linux, Windows, macOS | pass   |

Notes: C has no format→fourcc direction; none is added. Vector 03's ` (Name)`
suffixes come from `get_video_format_name` (out of P2-01 scope) — the dump
example emits numeric-only lines and the diff strips the suffixes.
