//! Generated cross-check (P2-01.1, A1): every enumerator value of the Rust
//! port asserted equal to the value parsed out of the **pinned C headers**.
//!
//! Sources (read-only pin, OBS 33.0.1):
//! `libobs/media-io/video-io.h`, `audio-io.h`, `media-io-defs.h`.
//!
//! The checkout is located via `$OBS_STUDIO_PATH` (default
//! `/home/ripmav/projects/obs-studio`). When the checkout is absent the test
//! prints a skip notice and passes — the numeric values are additionally
//! pinned by the committed golden vectors
//! `test/conformance/vectors/mediaconv/01-enums-layouts.expected`.
//!
//! Parser scope: `enum X { … }` bodies (implicit 0-based numbering, explicit
//! `= <int>` values, `/* */` and `//` comments stripped) and `#define NAME
//! <int>` constants. `TOTAL_AUDIO_SIZE` is a `sizeof` expression and is not
//! parsed (asserted in the crate unit tests instead).

use std::collections::HashMap;
use std::path::PathBuf;

use obs_media_io::enums::*;

fn checkout_root() -> Option<PathBuf> {
    let root = PathBuf::from(
        std::env::var("OBS_STUDIO_PATH")
            .unwrap_or_else(|_| "/home/ripmav/projects/obs-studio".into()),
    );
    root.join("libobs/media-io/video-io.h")
        .is_file()
        .then_some(root)
}

/// Strip `/* … */` and `// …` comments (the headers' comments contain no
/// string literals that matter here).
fn strip_comments(src: &str) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '/' && i + 1 < chars.len() {
            match chars[i + 1] {
                '*' => {
                    i += 2;
                    while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                        i += 1;
                    }
                    i += 2; // past the closing */
                    continue;
                }
                '/' => {
                    i += 2;
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                    continue;
                }
                _ => {}
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Parse `enum <c_name> { … }`: returns (C enumerator name, value) pairs in
/// header order. Implicit numbering starts at 0 and continues across an
/// explicit `= <int>`.
fn parse_enum(src: &str, c_name: &str) -> Vec<(String, i32)> {
    let marker = format!("enum {c_name} {{");
    let start = src
        .find(&marker)
        .unwrap_or_else(|| panic!("'{marker}' not found"))
        + marker.len();
    let body = &src[start..];
    let end = body.find('}').expect("unterminated enum body");
    let mut entries = Vec::new();
    let mut next = 0i32;
    for entry in body[..end].split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (name, value) = match entry.split_once('=') {
            Some((name, value)) => (
                name.trim(),
                value.trim().parse::<i32>().expect("int initializer"),
            ),
            None => (entry, next),
        };
        entries.push((name.to_string(), value));
        next = value + 1;
    }
    entries
}

/// Parse `#define NAME <int>` (decimal literals only).
fn parse_defines(src: &str, names: &[&str]) -> Vec<(String, i32)> {
    let mut found = HashMap::new();
    for line in src.lines() {
        let Some(rest) = line.strip_prefix("#define ") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let (Some(name), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        if names.contains(&name) {
            found.insert(name.to_string(), value.parse::<i32>().expect("int define"));
        }
    }
    names
        .iter()
        .map(|n| {
            (
                n.to_string(),
                found
                    .get(*n)
                    .copied()
                    .unwrap_or_else(|| panic!("'#define {n}' not found")),
            )
        })
        .collect()
}

#[test]
fn enumerator_values_match_pinned_headers() {
    let Some(root) = checkout_root() else {
        eprintln!("skipping: pinned OBS checkout not found (set OBS_STUDIO_PATH)");
        return;
    };
    let video_io =
        strip_comments(&std::fs::read_to_string(root.join("libobs/media-io/video-io.h")).unwrap());
    let audio_io =
        strip_comments(&std::fs::read_to_string(root.join("libobs/media-io/audio-io.h")).unwrap());
    let media_defs = strip_comments(
        &std::fs::read_to_string(root.join("libobs/media-io/media-io-defs.h")).unwrap(),
    );

    // (header source, C enum name, Rust table of (C name, variant)).
    type EnumCheck<'a> = (&'a str, &'a str, &'a [(&'a str, i32)]);
    let checks: &[EnumCheck<'_>] = &[
        (
            "video",
            "video_format",
            &VIDEO_FORMAT_ENUMS
                .iter()
                .map(|(n, v)| (*n, *v as i32))
                .collect::<Vec<_>>(),
        ),
        (
            "video",
            "video_trc",
            &VIDEO_TRC_ENUMS
                .iter()
                .map(|(n, v)| (*n, *v as i32))
                .collect::<Vec<_>>(),
        ),
        (
            "video",
            "video_colorspace",
            &VIDEO_COLORSPACE_ENUMS
                .iter()
                .map(|(n, v)| (*n, *v as i32))
                .collect::<Vec<_>>(),
        ),
        (
            "video",
            "video_range_type",
            &VIDEO_RANGE_TYPE_ENUMS
                .iter()
                .map(|(n, v)| (*n, *v as i32))
                .collect::<Vec<_>>(),
        ),
        (
            "video",
            "video_scale_type",
            &VIDEO_SCALE_TYPE_ENUMS
                .iter()
                .map(|(n, v)| (*n, *v as i32))
                .collect::<Vec<_>>(),
        ),
        (
            "audio",
            "audio_format",
            &AUDIO_FORMAT_ENUMS
                .iter()
                .map(|(n, v)| (*n, *v as i32))
                .collect::<Vec<_>>(),
        ),
        (
            "audio",
            "speaker_layout",
            &SPEAKER_LAYOUT_ENUMS
                .iter()
                .map(|(n, v)| (*n, *v as i32))
                .collect::<Vec<_>>(),
        ),
    ];

    for (source, c_name, rust_table) in checks {
        let src = match *source {
            "video" => &video_io,
            _ => &audio_io,
        };
        let parsed = parse_enum(src, c_name);
        assert_eq!(
            parsed.len(),
            rust_table.len(),
            "enum {c_name}: {parsed:?} vs {} Rust entries",
            rust_table.len()
        );
        for ((c_name_parsed, c_value), (rust_name, rust_value)) in
            parsed.iter().zip(rust_table.iter())
        {
            assert_eq!(c_name_parsed, rust_name, "enum {c_name}: name mismatch");
            assert_eq!(c_value, rust_value, "enum {c_name}: {c_name_parsed}");
        }
    }

    // Header constants.
    let constants = [
        ("media-io-defs.h", &media_defs, &["MAX_AV_PLANES"][..]),
        (
            "audio-io.h",
            &audio_io,
            &[
                "MAX_AUDIO_MIXES",
                "MAX_AUDIO_CHANNELS",
                "MAX_DEVICE_INPUT_CHANNELS",
                "AUDIO_OUTPUT_FRAMES",
                "AUDIO_OUTPUT_SUCCESS",
                "AUDIO_OUTPUT_INVALIDPARAM",
                "AUDIO_OUTPUT_FAIL",
            ][..],
        ),
        (
            "video-io.h",
            &video_io,
            &[
                "VIDEO_OUTPUT_SUCCESS",
                "VIDEO_OUTPUT_INVALIDPARAM",
                "VIDEO_OUTPUT_FAIL",
            ][..],
        ),
    ];
    let rust_constants: &[(&str, i32)] = &[
        ("MAX_AV_PLANES", MAX_AV_PLANES as i32),
        ("MAX_AUDIO_MIXES", MAX_AUDIO_MIXES as i32),
        ("MAX_AUDIO_CHANNELS", MAX_AUDIO_CHANNELS as i32),
        (
            "MAX_DEVICE_INPUT_CHANNELS",
            MAX_DEVICE_INPUT_CHANNELS as i32,
        ),
        ("AUDIO_OUTPUT_FRAMES", AUDIO_OUTPUT_FRAMES as i32),
        ("VIDEO_OUTPUT_SUCCESS", VIDEO_OUTPUT_SUCCESS),
        ("VIDEO_OUTPUT_INVALIDPARAM", VIDEO_OUTPUT_INVALIDPARAM),
        ("VIDEO_OUTPUT_FAIL", VIDEO_OUTPUT_FAIL),
        ("AUDIO_OUTPUT_SUCCESS", AUDIO_OUTPUT_SUCCESS),
        ("AUDIO_OUTPUT_INVALIDPARAM", AUDIO_OUTPUT_INVALIDPARAM),
        ("AUDIO_OUTPUT_FAIL", AUDIO_OUTPUT_FAIL),
    ];
    for (_file, src, names) in constants {
        for (name, c_value) in parse_defines(src, names) {
            let (_, rust_value) = rust_constants
                .iter()
                .find(|(n, _)| *n == name)
                .unwrap_or_else(|| panic!("no Rust constant for {name}"));
            assert_eq!(&c_value, rust_value, "{name}");
        }
    }
}
