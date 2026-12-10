//! `video-matrices.c` (P2-02.1/.2): the YUV→RGB conversion matrices and
//! the parameters API.
//!
//! Ported from the pinned OBS 33.0.1 checkout
//! `libobs/media-io/video-matrices.c` (spec S-013 R50–R55, D-4, Q-5b).
//!
//! The reference holds 54 tables — colour space {601, 709, 2100_PQ} × bit
//! depth 8..=16 × {partial, full} range — which it builds lazily on the
//! first call through **unsynchronised** statics (D-4). The port computes
//! them once with [`OnceLock`] (thread-safe, identical bits — the spec's
//! sanctioned deviation, S-013 §7) and keeps the C `f32` operation order
//! exactly (R53: evaluating in `f64` and rounding changes bits).
//!
//! The parameters functions take **raw integers**, not the crate enums:
//! the C ABI must accept values outside the enumerators — an unknown
//! colour space returns `false` and writes nothing (R50), an unknown
//! format falls back to 8 bit (R52). The crate's [`VideoColorspace`],
//! [`VideoRangeType`] and [`VideoFormat`] drive the colour-space remap
//! (R50) and the bit-depth classification (R52) internally.

use std::sync::OnceLock;

use crate::enums::{VideoColorspace, VideoFormat, VideoRangeType};

/// C `format_info[]` (video-matrices.c): the three matrix sets with their
/// `Kb`/`Kr` constants, in the C's array order (601, 709, 2100_PQ).
const FORMAT_KB_KR: [(f32, f32); 3] = [
    (0.114, 0.299),   // VIDEO_CS_601
    (0.0722, 0.2126), // VIDEO_CS_709
    (0.0593, 0.2627), // VIDEO_CS_2100_PQ
];

/// One 4×4 conversion matrix, row-major (16 floats).
pub type Matrix16 = [f32; 16];

/// One format set's tables: `[bpc index (bpc - 8)][full_range][16]`
/// (C `format_info[].matrix[9][2][16]`).
type SetTables = [[[f32; 16]; 2]; 9];

/// C `bpp_info[9]` (video-matrices.c): the per-bit-depth range table,
/// ported verbatim. The parameters API reads only the float ranges; the
/// raw `range_min`/`range_max`/`black_levels` are kept because the port is
/// the C table (S-013: verbatim), currently unread.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct BppInfo {
    range_min: [f32; 3],
    range_max: [f32; 3],
    black_levels: [[f32; 3]; 2],
    float_range_min: [f32; 3],
    float_range_max: [f32; 3],
}

/// The 54 tables plus the `bpp_info` table.
#[derive(Debug)]
struct Tables {
    /// `[format set][bpc index][full_range][16]`.
    matrices: [SetTables; 3],
    bpp_info: [BppInfo; 9],
}

/// C `initialize_matrix` (video-matrices.c): one 4×4 table, all arithmetic
/// `f32` in the C's exact operation order (R53) — including the
/// `vec3_dot` lane summation `(p0 + p2) + (p1 + p3)` (the SSE/simde order
/// of the reference build; the `p3` term is `w * w = 0` because
/// `vec3_set` zeroes `w`).
fn initialize_matrix(
    kb: f32,
    kr: f32,
    bit_range_max: f32,
    range_min: [f32; 3],
    range_max: [f32; 3],
    black_levels: [f32; 3],
) -> Matrix16 {
    let yvals = range_max[0] - range_min[0];
    let uvals = (range_max[1] - range_min[1]) / 2.0;
    let vvals = (range_max[2] - range_min[2]) / 2.0;

    let yscale = bit_range_max / yvals;
    let uscale = bit_range_max / uvals;
    let vscale = bit_range_max / vvals;

    let kg = 1.0 - kb - kr;

    // The colour matrix rows (C `vec3_set`: w = 0). Products/divisions
    // keep the C's left-to-right association.
    let row_r = [yscale, 0.0, vscale * (1.0 - kr), 0.0];
    let row_g = [
        yscale,
        uscale * (kb - 1.0) * kb / kg,
        vscale * (kr - 1.0) * kr / kg,
        0.0,
    ];
    let row_b = [yscale, uscale * (1.0 - kb), 0.0, 0.0];
    // vec3_set(&offsets, -black_levels[i] / bit_range_max, ...) (w = 0).
    let offsets = [
        -black_levels[0] / bit_range_max,
        -black_levels[1] / bit_range_max,
        -black_levels[2] / bit_range_max,
        0.0,
    ];

    // vec3_rotate: the three dot products, in the reference's lane order.
    let rotate = |row: [f32; 4]| {
        let p = [
            offsets[0] * row[0],
            offsets[1] * row[1],
            offsets[2] * row[2],
            offsets[3] * row[3],
        ];
        (p[0] + p[2]) + (p[1] + p[3])
    };

    [
        row_r[0],
        row_r[1],
        row_r[2],
        rotate(row_r),
        row_g[0],
        row_g[1],
        row_g[2],
        rotate(row_g),
        row_b[0],
        row_b[1],
        row_b[2],
        rotate(row_b),
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

fn zero_tables() -> SetTables {
    [[[0.0f32; 16]; 2]; 9]
}

/// C `initialize_matrices` (video-matrices.c): the `bpp_info` table and
/// all 54 matrices, in the C's loop order and `f32` arithmetic.
fn build_tables() -> Tables {
    let mut bpp_info = [BppInfo {
        range_min: [0.0; 3],
        range_max: [0.0; 3],
        black_levels: [[0.0; 3]; 2],
        float_range_min: [0.0; 3],
        float_range_max: [0.0; 3],
    }; 9];
    let mut matrices = [zero_tables(), zero_tables(), zero_tables()];

    let mut min_value = 16.0f32;
    let mut max_luma = 235.0f32;
    let mut max_chroma = 240.0f32;
    let mut range = 256.0f32;
    for bpp_index in 0..9usize {
        let mid_chroma = 0.5 * (min_value + max_chroma);
        let range_max = range - 1.0;
        bpp_info[bpp_index] = BppInfo {
            range_min: [min_value; 3],
            range_max: [max_luma, max_chroma, max_chroma],
            black_levels: [
                [min_value, mid_chroma, mid_chroma],
                [0.0, mid_chroma, mid_chroma],
            ],
            float_range_min: [min_value / range_max; 3],
            float_range_max: [
                max_luma / range_max,
                max_chroma / range_max,
                max_chroma / range_max,
            ],
        };

        for (set, (kb, kr)) in matrices.iter_mut().zip(FORMAT_KB_KR) {
            // C: matrix[bpp_index][1] — full range.
            set[bpp_index][1] = initialize_matrix(
                kb,
                kr,
                range_max,
                [0.0; 3],
                [range_max; 3],
                [0.0, mid_chroma, mid_chroma],
            );
            // C: matrix[bpp_index][0] — partial range.
            set[bpp_index][0] = initialize_matrix(
                kb,
                kr,
                range_max,
                [min_value; 3],
                [max_luma, max_chroma, max_chroma],
                [min_value, mid_chroma, mid_chroma],
            );
        }

        min_value *= 2.0;
        max_luma *= 2.0;
        max_chroma *= 2.0;
        range *= 2.0;
    }

    Tables { matrices, bpp_info }
}

static TABLES: OnceLock<Tables> = OnceLock::new();

fn tables() -> &'static Tables {
    // D-4 deviation (documented): the C reference initialises the tables
    // lazily and unsynchronised on the first call; `OnceLock` computes
    // them once, thread-safe, with identical bits.
    TABLES.get_or_init(build_tables)
}

/// C's colour-space remap (R50): DEFAULT/SRGB → 709, 2100_HLG → 2100_PQ;
/// the three set colours map to their `format_info` index; anything else
/// (e.g. 6, 99, -1) → `None`.
fn remap_color_space(color_space: i32) -> Option<usize> {
    match VideoColorspace::try_from(color_space) {
        Ok(VideoColorspace::Cs601) => Some(0),
        Ok(VideoColorspace::Cs709) | Ok(VideoColorspace::Default) | Ok(VideoColorspace::Srgb) => {
            Some(1)
        }
        Ok(VideoColorspace::Cs2100Pq) | Ok(VideoColorspace::Cs2100Hlg) => Some(2),
        Err(_) => None,
    }
}

const FULL_RANGE_MIN: [f32; 3] = [0.0; 3];
const FULL_RANGE_MAX: [f32; 3] = [1.0; 3];

/// C `video_format_get_parameters_for_bpc` (static there): the shared
/// core. `bpc` is clamped to 8..=16 like the C; an unknown colour space
/// returns `false` **before writing anything** (R50).
fn get_parameters_for_bpc(
    color_space: i32,
    range: i32,
    matrix: &mut Matrix16,
    range_min: Option<&mut [f32; 3]>,
    range_max: Option<&mut [f32; 3]>,
    bpc: u32,
) -> bool {
    let t = tables(); // C initialises the tables before the colour-space check
    let Some(set) = remap_color_space(color_space) else {
        return false;
    };
    let bpc = bpc.clamp(8, 16);
    let bpc_index = (bpc - 8) as usize;
    // R51/Q-5b: only RANGE_FULL selects full; DEFAULT/PARTIAL/anything
    // else selects the partial set (not resolved per format).
    let full = range == VideoRangeType::Full as i32;

    *matrix = t.matrices[set][bpc_index][usize::from(full)];
    // R54: the float ranges; R55: `None` pointers are simply not written.
    if let Some(out) = range_min {
        *out = if full {
            FULL_RANGE_MIN
        } else {
            t.bpp_info[bpc_index].float_range_min
        };
    }
    if let Some(out) = range_max {
        *out = if full {
            FULL_RANGE_MAX
        } else {
            t.bpp_info[bpc_index].float_range_max
        };
    }
    true
}

/// C `video_format_get_parameters` (video-matrices.c): the parameters for
/// the colour space's natural bit depth — 10 for the two Rec. 2100 spaces
/// (the **original** colour space, before the remap), else 8 (R52).
///
/// `color_space`/`range` are raw integers like the C ABI: an unknown
/// colour space returns `false` and writes nothing (R50); any range other
/// than [`VideoRangeType::Full`] selects the partial set (R51/Q-5b).
/// `range_min`/`range_max` may be `None` (R55); `matrix` is required.
pub fn video_format_get_parameters(
    color_space: i32,
    range: i32,
    matrix: &mut Matrix16,
    range_min: Option<&mut [f32; 3]>,
    range_max: Option<&mut [f32; 3]>,
) -> bool {
    let bpc = match VideoColorspace::try_from(color_space) {
        Ok(VideoColorspace::Cs2100Pq) | Ok(VideoColorspace::Cs2100Hlg) => 10,
        _ => 8,
    };
    get_parameters_for_bpc(color_space, range, matrix, range_min, range_max, bpc)
}

/// C `video_format_get_parameters_for_format` (video-matrices.c): the bit
/// depth comes from the format (R52): I010/P010/I210/V210/R10L → 10,
/// I412/YA2L → 12, P216/P416 → 16, everything else (including unknown
/// values) → 8, whatever the colour space.
pub fn video_format_get_parameters_for_format(
    color_space: i32,
    range: i32,
    format: i32,
    matrix: &mut Matrix16,
    range_min: Option<&mut [f32; 3]>,
    range_max: Option<&mut [f32; 3]>,
) -> bool {
    let bpc = match VideoFormat::try_from(format) {
        Ok(VideoFormat::I010)
        | Ok(VideoFormat::P010)
        | Ok(VideoFormat::I210)
        | Ok(VideoFormat::V210)
        | Ok(VideoFormat::R10l) => 10,
        Ok(VideoFormat::I412) | Ok(VideoFormat::Ya2l) => 12,
        Ok(VideoFormat::P216) | Ok(VideoFormat::P416) => 16,
        _ => 8,
    };
    get_parameters_for_bpc(color_space, range, matrix, range_min, range_max, bpc)
}

/// One of the 54 conversion tables: `color_space` must be one of the three
/// set colours (601/709/2100_PQ — no DEFAULT/SRGB/HLG remap here), `bpc`
/// is clamped to 8..=16 like the C.
#[must_use]
pub fn conversion_matrix(
    color_space: VideoColorspace,
    bpc: u32,
    full_range: bool,
) -> Option<Matrix16> {
    let set = match color_space {
        VideoColorspace::Cs601 => 0,
        VideoColorspace::Cs709 => 1,
        VideoColorspace::Cs2100Pq => 2,
        _ => return None,
    };
    let bpc = bpc.clamp(8, 16);
    Some(tables().matrices[set][(bpc - 8) as usize][usize::from(full_range)])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The vectors print `%.9g`; parsing the decimal text back gives the
    /// exact f32 the C computed (9 significant digits round-trip f32).
    fn f32_of(text: &str) -> f32 {
        text.parse().expect("valid f32 decimal")
    }

    /// Vector 30 (mediaconv/30-matrices-8bit), cs=1 range=1: 601 partial
    /// 8-bit — R53 table construction + R54 ranges.
    #[test]
    fn vector_30_601_partial_8bit() {
        let m = conversion_matrix(VideoColorspace::Cs601, 8, false).unwrap();
        let expected = [
            "1.16438353",
            "0",
            "1.59602666",
            "-0.874202192",
            "1.16438353",
            "-0.391762227",
            "-0.812967539",
            "0.531667709",
            "1.16438353",
            "2.01723194",
            "0",
            "-1.08563066",
            "0",
            "0",
            "0",
            "1",
        ];
        for (got, want) in m.iter().zip(expected) {
            assert_eq!(
                got.to_bits(),
                f32_of(want).to_bits(),
                "element {got} != {want}"
            );
        }
        let mut matrix = [0.0f32; 16];
        let mut mn = [0.0f32; 3];
        let mut mx = [0.0f32; 3];
        assert!(video_format_get_parameters(
            1,
            1,
            &mut matrix,
            Some(&mut mn),
            Some(&mut mx)
        ));
        assert_eq!(
            mn,
            [
                "0.0627451017".parse().unwrap(),
                "0.0627451017".parse().unwrap(),
                "0.0627451017".parse().unwrap()
            ]
        );
        assert_eq!(
            mx,
            [
                "0.921568632".parse().unwrap(),
                "0.941176474".parse().unwrap(),
                "0.941176474".parse().unwrap()
            ]
        );
    }

    /// The spec's 8-bit 709 partial example (S-013 R53, vector 30 cs=2):
    /// row R `1.16438353 0 1.79274106 -0.972945154`.
    #[test]
    fn vector_30_709_partial_8bit_row_r() {
        let m = conversion_matrix(VideoColorspace::Cs709, 8, false).unwrap();
        assert_eq!(m[0].to_bits(), f32_of("1.16438353").to_bits());
        assert_eq!(m[1], 0.0);
        assert_eq!(m[2].to_bits(), f32_of("1.79274106").to_bits());
        assert_eq!(m[3].to_bits(), f32_of("-0.972945154").to_bits());
    }

    /// R50: a colour space outside the six enumerators returns `false` and
    /// writes **nothing** (6, 99, -1 — the vectors' probes).
    #[test]
    fn unknown_color_space_returns_false_writes_nothing() {
        for cs in [6, 99, -1] {
            let mut matrix = [7.0f32; 16];
            let mut mn = [7.0f32; 3];
            let mut mx = [7.0f32; 3];
            assert!(
                !video_format_get_parameters(cs, 1, &mut matrix, Some(&mut mn), Some(&mut mx)),
                "cs={cs} must fail"
            );
            assert!(matrix.iter().all(|&v| v.to_bits() == 7.0f32.to_bits()));
            assert!(
                mn.iter()
                    .chain(mx.iter())
                    .all(|&v| v.to_bits() == 7.0f32.to_bits())
            );

            let mut matrix = [7.0f32; 16];
            assert!(
                !video_format_get_parameters_for_format(cs, 2, 17, &mut matrix, None, None),
                "cs={cs} format variant must fail"
            );
            assert!(matrix.iter().all(|&v| v.to_bits() == 7.0f32.to_bits()));
        }
    }

    /// R55: NULL `min_range`/`max_range` pointers are legal — the
    /// function returns `true` and simply does not write them.
    #[test]
    fn null_range_pointers_are_not_written() {
        let mut matrix = [0.0f32; 16];
        assert!(video_format_get_parameters(2, 1, &mut matrix, None, None));
        let mut mn = [7.0f32; 3];
        let mut mx = [7.0f32; 3];
        assert!(video_format_get_parameters(
            2,
            1,
            &mut matrix,
            Some(&mut mn),
            None
        ));
        assert!(mx.iter().all(|&v| v.to_bits() == 7.0f32.to_bits()));
        assert!(!mn.iter().all(|&v| v.to_bits() == 7.0f32.to_bits())); // written by the call above
        mn = [7.0f32; 3];
        assert!(video_format_get_parameters(
            2,
            1,
            &mut matrix,
            None,
            Some(&mut mx)
        ));
        assert!(mn.iter().all(|&v| v.to_bits() == 7.0f32.to_bits()));
    }

    /// R51/Q-5b: RANGE_DEFAULT selects the partial set for every format,
    /// also RGB — and so does any other non-FULL value (7).
    #[test]
    fn range_default_selects_partial() {
        let mut full_default = [0.0f32; 16];
        let mut full_partial = [0.0f32; 16];
        let mut full_seven = [0.0f32; 16];
        assert!(video_format_get_parameters_for_format(
            2,
            0,
            6,
            &mut full_default,
            None,
            None
        )); // RGBA
        assert!(video_format_get_parameters_for_format(
            2,
            1,
            6,
            &mut full_partial,
            None,
            None
        ));
        assert!(video_format_get_parameters_for_format(
            2,
            7,
            6,
            &mut full_seven,
            None,
            None
        ));
        assert_eq!(full_default, full_partial);
        assert_eq!(full_default, full_seven);
        assert_ne!(
            full_partial,
            conversion_matrix(VideoColorspace::Cs709, 8, true).unwrap()
        );
    }

    /// R52: the bit depth comes from the format class; PQ with an 8-bit
    /// format uses the 8-bit table (vector 33), HLG with no format uses
    /// 10 bit; unknown formats fall back to 8.
    #[test]
    fn format_bit_depths() {
        let mut m_i420_pq = [0.0f32; 16];
        assert!(video_format_get_parameters_for_format(
            4,
            1,
            1,
            &mut m_i420_pq,
            None,
            None
        ));
        assert_eq!(
            m_i420_pq,
            conversion_matrix(VideoColorspace::Cs2100Pq, 8, false).unwrap()
        );

        let mut m_hlg = [0.0f32; 16];
        assert!(video_format_get_parameters(5, 1, &mut m_hlg, None, None));
        assert_eq!(
            m_hlg,
            conversion_matrix(VideoColorspace::Cs2100Pq, 10, false).unwrap()
        );

        for (format, bpc) in [
            (17, 10),
            (18, 10),
            (19, 10),
            (24, 10),
            (25, 10),
            (20, 12),
            (21, 12),
            (22, 16),
            (23, 16),
            (1, 8),
            (6, 8),
            (0, 8),
            (999, 8),
        ] {
            let mut m = [0.0f32; 16];
            assert!(video_format_get_parameters_for_format(
                2, 2, format, &mut m, None, None
            ));
            assert_eq!(
                m,
                conversion_matrix(VideoColorspace::Cs709, bpc, true).unwrap(),
                "format {format}"
            );
        }
    }

    /// The table accessor clamps `bpc` like the C and refuses the
    /// non-set colour spaces (no remap at this level).
    #[test]
    fn conversion_matrix_clamps_and_refuses() {
        assert_eq!(
            conversion_matrix(VideoColorspace::Cs601, 1, false),
            conversion_matrix(VideoColorspace::Cs601, 8, false)
        );
        assert_eq!(
            conversion_matrix(VideoColorspace::Cs601, 99, false),
            conversion_matrix(VideoColorspace::Cs601, 16, false)
        );
        assert!(conversion_matrix(VideoColorspace::Default, 8, false).is_none());
        assert!(conversion_matrix(VideoColorspace::Srgb, 8, false).is_none());
        assert!(conversion_matrix(VideoColorspace::Cs2100Hlg, 8, false).is_none());
    }

    /// D-4: the tables are computed once, thread-safe (`OnceLock`) — two
    /// threads racing the first access get identical bits.
    #[test]
    fn tables_are_thread_safe_and_identical() {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| conversion_matrix(VideoColorspace::Cs709, 12, false).unwrap())
            })
            .collect();
        let first = conversion_matrix(VideoColorspace::Cs709, 12, false).unwrap();
        for h in handles {
            assert_eq!(h.join().unwrap(), first);
        }
    }
}
