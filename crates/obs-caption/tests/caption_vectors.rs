//! The P2-21.1 caption conformance replay (D-18): the eleven scripts of
//! `test/conformance/scripts/caption/` replayed through the real
//! [`obs_caption`] decode/encode surface and compared **byte-for-byte**
//! against the committed C-generated vectors
//! (`test/conformance/vectors/caption/*.expected`) — the done-when's
//! "Rust decode equals C on a conformance vector set".
//!
//! The script interpreter is the shared harness of `tests/common/mod.rs`
//! (a port of the C runner's loop, `gen/caption_runner.c` + `gen/script.h`);
//! this file's handler implements the caption commands (`parity_table`,
//! `parity`, `eia608`, `utf8`, `from_utf8`, `cc`, `sei_parse`,
//! `sei_to_frame`, `cea708_h264`, `cea708_h262`, `cea708_h264_frame`,
//! `cea708_add`, `cea708_cap`, `caption_clear`, `frame_to_sei`).
//!
//! The vectors pin FULL STATEFUL SESSIONS (the task's requirement): pop-on
//! / paint-on / roll-up sessions with service changes, the correction
//! commands, XDS packets, the duplicate-control / padding / parity-error
//! paths, the SEI parse/decode pipeline (ATSC/GA94, the H.264/H.262 forms,
//! the parse-error tolerance, the GA94 gate) and the encode side (the
//! rendered packets the P2-21.2/.3 injection path builds on). The C
//! quirks the port pins (backspace/delete no-ops, the preamble parity
//! quirk, the roll-up anchor overwrite, the strict `3 < size` entry loop,
//! the once-before-the-loop Cea708 init) are all exercised here.
//!
//! The harness-level differences from the C runner (guard pages, `trail`,
//! numeric-syntax strictness) are documented in `tests/common/mod.rs`.

mod common;

use common::{Runner, expected, hex_or_dash, parse_dbl, parse_hex, replay_with, status_name};
use obs_caption::{
    SCREEN_COLS, SCREEN_ROWS,
    cea708::{CEA608_MAX_SIZE, CcType, Cea708},
    eia608::{self, Control},
    frame::{Frame, WriteTarget},
    from_utf8,
    mpeg::{Sei, sei_parse},
    utf8,
};

/// The C runner's `write_name`.
fn write_name(f: &Frame) -> &'static str {
    match f.write {
        WriteTarget::None => "none",
        WriteTarget::Front => "front",
        WriteTarget::Back => "back",
    }
}

/// The C runner's `dump_state`.
fn dump_state(out: &mut String, f: &Frame) {
    out.push_str(&format!(
        "state row={} col={} sty={} uln={} rup={} write={} status={} ts={:.6} cc={:04x}\n",
        f.state.row,
        f.state.col,
        f.state.sty,
        u8::from(f.state.uln),
        f.state.rup,
        write_name(f),
        status_name(f.status),
        f.timestamp,
        f.state.cc_data,
    ));
}

/// The C runner's `dump_xds`.
fn dump_xds(out: &mut String, f: &Frame) {
    out.push_str(&format!(
        "xds state={} class={} type={} size={} checksum={} content={}\n",
        f.xds.state,
        f.xds.class_code,
        f.xds.type_code,
        f.xds.size,
        f.xds.checksum,
        hex_or_dash(&f.xds.content[..f.xds.size as usize]),
    ));
}

/// The C runner's `dump_text`.
fn dump_text(out: &mut String, f: &Frame) {
    out.push_str(&format!("text {}\n", hex_or_dash(&f.to_text())));
}

/// The C runner's `dump_cells` (front then back; the C indexes the public
/// struct — `caption_frame_read_char` only reads front).
fn dump_cells(out: &mut String, f: &Frame) {
    for (target, tag) in [(WriteTarget::Front, "front"), (WriteTarget::Back, "back")] {
        for r in 0..SCREEN_ROWS {
            for c in 0..SCREEN_COLS {
                let cell = f.cell(target, r as i32, c as i32).expect("in-range cell");
                let ch = cell.char();
                if !ch.is_empty() {
                    out.push_str(&format!(
                        "cell {} {} {} {} {} {}\n",
                        tag,
                        r,
                        c,
                        cell.sty,
                        u8::from(cell.uln),
                        hex_or_dash(ch),
                    ));
                }
            }
        }
    }
}

/// The C runner's `control_name`.
fn control_name(cmd: Control) -> Option<&'static str> {
    match cmd {
        Control::TabOffset0 => Some("tab0"),
        Control::TabOffset1 => Some("tab1"),
        Control::TabOffset2 => Some("tab2"),
        Control::TabOffset3 => Some("tab3"),
        Control::ResumeCaptionLoading => Some("resume_caption_loading"),
        Control::Backspace => Some("backspace"),
        Control::AlarmOff => Some("alarm_off"),
        Control::AlarmOn => Some("alarm_on"),
        Control::DeleteToEndOfRow => Some("delete_to_end_of_row"),
        Control::RollUp2 => Some("roll_up_2"),
        Control::RollUp3 => Some("roll_up_3"),
        Control::RollUp4 => Some("roll_up_4"),
        Control::ResumeDirectCaptioning => Some("resume_direct_captioning"),
        Control::TextRestart => Some("text_restart"),
        Control::TextResumeTextDisplay => Some("text_resume_text_display"),
        Control::EraseDisplayMemory => Some("erase_display_memory"),
        Control::CarriageReturn => Some("carriage_return"),
        Control::EraseNonDisplayedMemory => Some("erase_non_displayed_memory"),
        Control::EndOfCaption => Some("end_of_caption"),
        Control::Other(_) => None,
    }
}

/// The C runner's `cmd_eia608` classification order + fields.
fn eia608_word_line(w: u16) -> String {
    let mut extra = String::new();
    let mut h1 = String::from("-");
    let mut h2 = String::from("-");
    let cls = if !eia608::parity_varify(w) {
        "parity"
    } else if eia608::is_padding(w) {
        "pad"
    } else if eia608::is_basicna(w) {
        let t = eia608::to_utf8(w);
        h1 = hex_or_dash(t.char1);
        h2 = hex_or_dash(t.char2);
        "basicna"
    } else if eia608::is_specialna(w) {
        let t = eia608::to_utf8(w);
        h1 = hex_or_dash(t.char1);
        h2 = hex_or_dash(t.char2);
        "specialna"
    } else if eia608::is_westeu(w) {
        let t = eia608::to_utf8(w);
        h1 = hex_or_dash(t.char1);
        h2 = hex_or_dash(t.char2);
        "westeu"
    } else if eia608::is_xds(w) {
        "xds"
    } else if eia608::is_midrowchange(w) {
        // The C's parse_midrowchange sets all fields unconditionally; for
        // a midrowchange word bit 4 is always clear (the 0x7770 mask), so
        // the style is always the (0x000E >> 1) branch.
        let chan = u8::from(0x0800 & w != 0);
        let style = ((0x000E & w) >> 1) as u8;
        let uln = u8::from(0x0001 & w != 0);
        extra = format!(" chan={chan} style={style} uln={uln}");
        "midrowchange"
    } else if eia608::is_norpak(w) {
        "norpak"
    } else if eia608::is_preamble(w) {
        let (row, col, sty, chan, uln) = eia608::parse_preamble(w);
        extra = format!(
            " row={row} col={col} style={} chan={} uln={}",
            sty as u8,
            u8::from(chan),
            u8::from(uln),
        );
        "preamble"
    } else if eia608::is_control(w) {
        let (cmd, chan) = eia608::parse_control(w);
        match control_name(cmd) {
            Some(name) => extra = format!(" cmd={name} cc={chan}"),
            None => extra = format!(" cmd={:04x} cc={chan}", cmd.word()),
        }
        "control"
    } else {
        "unhandled"
    };
    format!(
        "cc {w:04x} {:04x} {cls} {h1} {h2}{extra}\n",
        eia608::parity_strip(w)
    )
}

/// The C runner's `dump_cea708`.
fn dump_cea708(out: &mut String, c: &Cea708) {
    let flags = (u8::from(c.user_data.process_em_data) << 7)
        | (u8::from(c.user_data.process_cc_data) << 6)
        | (u8::from(c.user_data.additional_data) << 5)
        | (c.user_data.cc_count & 0x1F);
    out.push_str(&format!(
        "country={} provider={} ident={:08x} type={} dtvlen={} flags={flags:02x} em={:02x} cc={}\n",
        c.country,
        c.provider,
        c.user_identifier,
        c.user_data_type_code,
        c.directv_user_data_length,
        c.user_data.em_data,
        c.user_data.cc_count,
    ));
    for i in 0..c.user_data.cc_count as usize {
        let (valid, t, w) = c.cc_data_at(i).expect("cc_count bounds the iteration");
        out.push_str(&format!("cc {i} {} {} {w:04x}\n", u8::from(valid), t as u8));
    }
}

/// A two-byte word token → u16 (the C's `script_parse_hex` + shift).
fn word_token(tok: &str) -> u16 {
    let d = parse_hex(tok);
    assert!(d.len() >= 2, "need 2 bytes at {tok:?}");
    u16::from(d[0]) << 8 | u16::from(d[1])
}

/// The caption command handler (the C runner's dispatch).
fn cmd(r: &mut Runner, a: &[String]) {
    match a[0].as_str() {
        "parity_table" => {
            for i in 0..128 {
                r.out
                    .push_str(&format!("pt {i:03} {:02x}\n", eia608::parity_byte(i as u8)));
            }
        }
        "parity" => {
            assert!(a.len() >= 2);
            let w = word_token(&a[1]);
            r.out.push_str(&format!(
                "par {w:04x} {:04x} {} {:04x}\n",
                eia608::parity_word(w),
                u8::from(eia608::parity_varify(w)),
                eia608::parity_strip(w),
            ));
        }
        "eia608" => {
            assert!(a.len() >= 2);
            for tok in &a[1..] {
                r.out.push_str(&eia608_word_line(word_token(tok)));
            }
        }
        "utf8" => {
            assert!(a.len() >= 2);
            let data = a[1].as_bytes();
            let mut pos = 0;
            while pos < data.len() {
                // Clamp to the bytes available: a TRUNCATED lead byte at
                // the end (e.g. "ab\xc3") would otherwise slice past the
                // end and panic. The C runner reads a NUL-terminated argv
                // (it prints the NUL as part of the character); no
                // committed script has a truncated lead byte, so the
                // clamped output is not pinned — the goal is no panic.
                let l = utf8::char_length(&data[pos..]).min(data.len() - pos);
                if l == 0 {
                    break;
                }
                r.out.push_str(&format!(
                    "ch {} {} {}\n",
                    hex_or_dash(&data[pos..pos + l]),
                    l,
                    u8::from(utf8::char_whitespace(&data[pos..])),
                ));
                pos += l;
            }
            r.out.push_str(&format!(
                "wrap32 {}\n",
                utf8::wrap_length(data, SCREEN_COLS)
            ));
            r.out
                .push_str(&format!("line {}\n", utf8::line_length(data)));
            r.out.push_str(&format!(
                "trimmed {}\n",
                utf8::trimmed_length(data, data.len())
            ));
            r.out
                .push_str(&format!("count {}\n", utf8::char_count(data, 0)));
            r.out
                .push_str(&format!("strlen {}\n", utf8::string_length(data, 0)));
            r.out
                .push_str(&format!("linecount {}\n", utf8::line_count(data)));
        }
        "from_utf8" => {
            assert!(a.len() >= 2);
            let t1 = a[1].as_bytes();
            let w = from_utf8::from_utf8(t1);
            let w1 = eia608::from_utf8_1(t1, false);
            let w1c = eia608::from_utf8_1(t1, true);
            r.out
                .push_str(&format!("fu {w:04x}\nfu1 {w1:04x}\nfu1c {w1c:04x}\n"));
            if a.len() > 2 {
                let w2 = eia608::from_utf8_2(t1, a[2].as_bytes());
                r.out.push_str(&format!("fu2 {w2:04x}\n"));
            } else {
                r.out.push_str("fu2 -\n");
            }
        }
        "cc" => {
            assert!(a.len() >= 3);
            let ts = parse_dbl(&a[1]);
            let mut f = Frame::new();
            for (i, tok) in a[2..].iter().enumerate() {
                let (hex, wts) = match tok.split_once('@') {
                    Some((h, t)) => (h, parse_dbl(t)),
                    None => (tok.as_str(), ts),
                };
                let w = word_token(hex);
                let s = f.decode(w, wts);
                r.out
                    .push_str(&format!("w {i} {w:04x} {}\n", status_name(s)));
            }
            dump_state(&mut r.out, &f);
            dump_xds(&mut r.out, &f);
            dump_text(&mut r.out, &f);
            dump_cells(&mut r.out, &f);
        }
        "sei_parse" => {
            assert!(a.len() >= 2);
            let d = parse_hex(&a[1]);
            let mut sei = Sei::new(0.0);
            let s = sei_parse(&mut sei, &d, 0.0);
            r.out
                .push_str(&format!("sp {} {}\n", status_name(s), sei.messages.len()));
            for m in &sei.messages {
                r.out.push_str(&format!(
                    "msg {} {} {}\n",
                    m.msg_type,
                    m.data.len(),
                    hex_or_dash(&m.data),
                ));
            }
        }
        "sei_to_frame" => {
            assert!(a.len() >= 3);
            let d = parse_hex(&a[1]);
            let ts = parse_dbl(&a[2]);
            let mut sei = Sei::new(0.0);
            sei_parse(&mut sei, &d, ts);
            let mut f = Frame::new();
            let s = sei.to_caption_frame(&mut f);
            r.out.push_str(&format!("sf {}\n", status_name(s)));
            dump_text(&mut r.out, &f);
            dump_state(&mut r.out, &f);
            dump_cells(&mut r.out, &f);
        }
        "cea708_h264" => {
            assert!(a.len() >= 2);
            let d = parse_hex(&a[1]);
            let mut c = Cea708::init(0.0);
            let s = c.parse_h264(&d);
            r.out.push_str(&format!("h264 {}\n", status_name(s)));
            dump_cea708(&mut r.out, &c);
        }
        "cea708_h262" => {
            assert!(a.len() >= 2);
            let d = parse_hex(&a[1]);
            let mut c = Cea708::init(0.0);
            let s = c.parse_h262(&d);
            r.out.push_str(&format!("h262 {}\n", status_name(s)));
            dump_cea708(&mut r.out, &c);
        }
        "cea708_h264_frame" => {
            assert!(a.len() >= 3);
            let d = parse_hex(&a[1]);
            let ts = parse_dbl(&a[2]);
            let mut c = Cea708::init(ts);
            // The C ignores the parse status.
            c.parse_h264(&d);
            let mut f = Frame::new();
            let s = c.to_caption_frame(&mut f);
            r.out.push_str(&format!("h264f {}\n", status_name(s)));
            dump_text(&mut r.out, &f);
            dump_state(&mut r.out, &f);
            dump_cells(&mut r.out, &f);
        }
        "cea708_add" => {
            assert!(a.len() >= 2);
            let ts = parse_dbl(&a[1]);
            let mut c = Cea708::init(ts);
            for tok in &a[2..] {
                c.add_cc_data(true, CcType::Field1, word_token(tok));
            }
            let mut buf = vec![0u8; CEA608_MAX_SIZE];
            let n = c.render(&mut buf).expect("capacity");
            r.out.push_str(&format!(
                "c7add cc={} {}\n",
                c.user_data.cc_count,
                hex_or_dash(&buf[..n]),
            ));
        }
        "cea708_cap" => {
            let mut c = Cea708::init(0.0);
            r.out.push_str("cap");
            for i in 0..33 {
                let added = c.add_cc_data(true, CcType::Field1, eia608::parity(0x4100 + i));
                r.out.push_str(&format!(" {}", u8::from(added)));
            }
            r.out.push('\n');
            let mut buf = vec![0u8; CEA608_MAX_SIZE];
            let n = c.render(&mut buf).expect("capacity");
            r.out.push_str(&format!(
                "c7add cc={} {}\n",
                c.user_data.cc_count,
                hex_or_dash(&buf[..n]),
            ));
        }
        "caption_clear" => {
            let mut sei = Sei::new(0.0);
            sei.from_caption_clear();
            r.out.push_str(&format!("clr n={}\n", sei.messages.len()));
            for m in &sei.messages {
                r.out.push_str(&format!(
                    "clr msg {} {}\n",
                    m.msg_type,
                    hex_or_dash(&m.data),
                ));
            }
        }
        "frame_to_sei" => {
            assert!(a.len() >= 2);
            let text = std::str::from_utf8(a[1].as_bytes())
                .unwrap_or_else(|e| panic!("script text not UTF-8: {e}"));
            let mut f = Frame::new();
            f.from_text(text);
            let mut sei = Sei::new(0.0);
            sei.from_caption_frame(&f);
            r.out.push_str(&format!("f2s ts={:.6}\n", sei.timestamp));
            r.out.push_str(&format!("f2s n={}\n", sei.messages.len()));
            for m in &sei.messages {
                r.out.push_str(&format!(
                    "f2s msg {} {}\n",
                    m.msg_type,
                    hex_or_dash(&m.data),
                ));
            }
        }
        other => panic!("unsupported command {other:?}"),
    }
}

// One test per committed vector (the done-when: Rust decode == C).

#[test]
fn vector_01_eia608_words() {
    assert_eq!(
        replay_with("01-eia608-words", &mut cmd),
        expected("01-eia608-words")
    );
}

#[test]
fn vector_02_utf8() {
    assert_eq!(replay_with("02-utf8", &mut cmd), expected("02-utf8"));
}

#[test]
fn vector_03_cc_popon() {
    assert_eq!(
        replay_with("03-cc-popon", &mut cmd),
        expected("03-cc-popon")
    );
}

#[test]
fn vector_04_cc_rollup() {
    assert_eq!(
        replay_with("04-cc-rollup", &mut cmd),
        expected("04-cc-rollup")
    );
}

#[test]
fn vector_05_cc_styles() {
    assert_eq!(
        replay_with("05-cc-styles", &mut cmd),
        expected("05-cc-styles")
    );
}

#[test]
fn vector_06_cc_xds() {
    assert_eq!(replay_with("06-cc-xds", &mut cmd), expected("06-cc-xds"));
}

#[test]
fn vector_07_cc_quirks() {
    assert_eq!(
        replay_with("07-cc-quirks", &mut cmd),
        expected("07-cc-quirks")
    );
}

#[test]
fn vector_08_sei_parse() {
    assert_eq!(
        replay_with("08-sei-parse", &mut cmd),
        expected("08-sei-parse")
    );
}

#[test]
fn vector_09_sei_to_frame() {
    assert_eq!(
        replay_with("09-sei-to-frame", &mut cmd),
        expected("09-sei-to-frame")
    );
}

#[test]
fn vector_10_frame_text() {
    assert_eq!(
        replay_with("10-frame-text", &mut cmd),
        expected("10-frame-text")
    );
}

#[test]
fn vector_11_encode() {
    assert_eq!(replay_with("11-encode", &mut cmd), expected("11-encode"));
}
