# Crates

One concept per workspace crate. Phases per the [overview](../getting-started.md).

* [obs-bpm](obs-bpm.md) - BPM SEI/OBU framing and per-codec packet injection (S-024 M8, Phase 1).
* [obs-cli](obs-cli.md) - Headless binary used for tests and CI.
* [obs-core](obs-core.md) - Sources, scenes, outputs, encoders, services, hotkeys, mixers (Phase 4, stub).
* [obs-data](obs-data.md) - obs_data / JSON model, API and IO (S-014, Phase 1).
* [obs-ffi](obs-ffi.md) - C ABI surface: C shims, cbindgen headers, vtable adapters, the c-swap feature.
* [obs-file-updater](obs-file-updater.md) - File-updater path and ETag helpers (S-024 M10, Phase 1).
* [obs-golden](obs-golden.md) - Golden-file assertions for the Phase 0 safety net (P0-13).
* [obs-graphics](obs-graphics.md) - gs_* trait, wgpu backend, effect language (Phase 3, stub).
* [obs-hotkey-names](obs-hotkey-names.md) - obs_key id to name table and lookups (S-024 M4, Phase 1).
* [obs-inject](obs-inject.md) - obs-inject-library symbol resolution and injection control flow (P1-33.4, Phase 1).
* [obs-math](obs-math.md) - vec2/3/4, matrix3/4, quat, axisang, plane, bounds, half, srgb (Phase 1).
* [obs-media-io](obs-media-io.md) - video-io, audio-io, format conversion, resampler (Phase 2, stub).
* [obs-netutil](obs-netutil.md) - Happy-eyeballs address ordering (S-024 M9, Phase 1).
* [obs-properties](obs-properties.md) - obs_properties_t / obs_property_t (S-015, Phase 1).
* [obs-signal](obs-signal.md) - signal / proc / calldata (S-002 to S-004, Phase 1).
* [obs-util](obs-util.md) - Port of the C libobs/util helpers (Phase 1).
* [obs-util-small](obs-util-small.md) - Small S-024 helper modules (Phase 1).
