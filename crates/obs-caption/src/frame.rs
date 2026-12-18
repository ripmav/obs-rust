//! `caption_frame_t` — the CEA-608 caption screen and its decode state
//! machine: `caption.c/.h` (P2-21.1).
//!
//! The frame is the 15×32 pop-on / paint-on / roll-up caption screen: two
//! 15×32 cell buffers (`front` = displayed, `back` = the pop-on staging
//! buffer) and the `write` selector telling the decoder which buffer
//! incoming CEA-608 words paint into. [`Frame::decode`] is the whole CEA-608
//! protocol state machine — parity check, padding, timestamp, the
//! duplicate-control/specialna skip, the XDS interception, the control
//! commands (POP ON / PAINT ON / ROLL UP / carriage return / backspace /
//! delete-to-EOR / erase / end-of-caption / tabs) and the text path
//! (basicna pairs, specialna, westeu replace-previous).
//!
//! The text paths: [`Frame::from_text`] (`caption_frame_from_text` — the
//! `obs-output.c` caption-text entry) and [`Frame::to_text`]
//! (`caption_frame_to_text` — the front buffer rendered as CRLF-joined
//! lines).
//!
//! Ported faithfully, including the quirks the unit tests and the
//! conformance vectors pin (verified against the compiled C):
//!
//! - **Backspace / delete-to-end-of-row do not erase.** Both call
//!   `caption_frame_write_char` with `EIA608_CHAR_NULL` (`""`), and
//!   `write_char` rejects empty characters (`_eia608_from_utf8("") == 0`),
//!   so the cells keep their content — backspace only moves the column
//!   back, delete-to-EOR does nothing at all. (Upstream libcaption has a
//!   different `write_char`; the PINNED version behaves this way.)
//! - **Westeu replace-previous** relies on that: the westeu word backspaces
//!   (col − 1) and writes over the previous cell; the cell after it keeps
//!   the old character.
//! - `caption_frame_state_clear` sets `row` to **14** (`SCREEN_ROWS - 1`),
//!   not 0.
//! - `caption_frame_init` does NOT initialize `status`; [`Frame::new`]
//!   picks the zero value ([`Status::Error`], matching a zero-initialized
//!   C frame — unobservable: a fresh frame's timestamp is −1, so
//!   `decode`'s timestamp check short-circuits before reading `status`).
//! - `state.col` is `int8_t` in C (truncating arithmetic); the port stores
//!   `i8` and uses wrapping adds — reachable values stay in 0..=32.
//!
//! Not ported: nothing from `caption.c` — the whole file is covered.

use crate::{
    SCREEN_COLS, SCREEN_ROWS, charmap,
    eia608::{self, Control, Style},
    utf8,
    xds::Xds,
};

/// The library status (`caption.h: libcaption_stauts_t` — the C's typo
/// included in spirit; the Rust name is spelled correctly).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(i32)]
pub enum Status {
    /// `LIBCAPTION_ERROR` — 0.
    #[default]
    Error = 0,
    /// `LIBCAPTION_OK` — 1.
    Ok = 1,
    /// `LIBCAPTION_READY` — 2 (a full caption is displayed).
    Ready = 2,
}

/// `libcaption_status_update` (`caption.h`) — the sticky status merge:
/// ERROR wins over anything; once READY, stays READY; else the new status.
#[must_use]
pub fn status_update(old_stat: Status, new_stat: Status) -> Status {
    if old_stat == Status::Error || new_stat == Status::Error {
        Status::Error
    } else if old_stat == Status::Ready {
        Status::Ready
    } else {
        new_stat
    }
}

/// `caption_frame_cell_t` (`caption.h`) — one screen cell: the underline +
/// style bitfields and the NUL-terminated UTF-8 character (at most 4 bytes
/// and a NUL). The C struct is 12 bytes because of the 4-byte-aligned
/// bitfield group; the port stores the fields separately — the raw-byte
/// memcpy of whole cells the C does (`carriage_return`, `caption_frame_end`)
/// is unobservable because every consumer reads the character through its
/// NUL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cell {
    /// The underline attribute (the C's 1-bit `uln`).
    pub uln: bool,
    /// The style (the C's 3-bit `sty` — an [`Style`] discriminant).
    pub sty: u8,
    /// The character bytes + NUL (the C's `data[5]`).
    pub data: [u8; 5],
}

impl Cell {
    /// The character bytes (up to the first NUL — the C's NUL-terminated
    /// `data[0]` as a slice).
    #[must_use]
    pub fn char(&self) -> &[u8] {
        let end = self.data.iter().position(|&b| b == 0).unwrap_or(5);
        &self.data[..end]
    }

    /// The style discriminant.
    #[must_use]
    pub fn style(&self) -> Style {
        match self.sty {
            0 => Style::White,
            1 => Style::Green,
            2 => Style::Blue,
            3 => Style::Cyan,
            4 => Style::Red,
            5 => Style::Yellow,
            6 => Style::Magenta,
            _ => Style::Italics,
        }
    }
}

/// `caption_frame_buffer_t` — one 15×32 cell buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameBuffer {
    /// `cell[SCREEN_ROWS][SCREEN_COLS]` (row-major).
    pub cell: [[Cell; SCREEN_COLS]; SCREEN_ROWS],
}

/// The `write` selector (`caption_frame_t::write` — a `caption_frame_buffer_t*`
/// in C, NULL when no caption mode is active).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WriteTarget {
    /// NULL — no mode set yet; text words are ignored.
    #[default]
    None,
    /// `&frame->front` — paint-on / roll-up mode.
    Front,
    /// `&frame->back` — pop-on mode.
    Back,
}

/// `caption_frame_state_t` (`caption.h`) — the decoder's cursor state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct State {
    /// The underline attribute of the current position.
    pub uln: bool,
    /// The style of the current position.
    pub sty: u8,
    /// The roll-up line count minus 1 (0 = page/pop mode; 1..3 = roll-up
    /// 2/3/4 — [`Frame::rollup`] maps it to the row count).
    pub rup: u8,
    /// The current row (`int8_t` in C; −1 = the "unknown row" preamble
    /// sentinel).
    pub row: i8,
    /// The current column (`int8_t` in C).
    pub col: i8,
    /// The last decoded word (the duplicate-skip memory).
    pub cc_data: u16,
}

/// `caption_frame_t` (`caption.h`) — the caption frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// The frame timestamp in seconds (−1 until the first accepted word).
    pub timestamp: f64,
    /// The XDS state machine (intercepts words while a packet is open).
    pub xds: Xds,
    /// The decoder cursor state.
    pub state: State,
    /// The displayed buffer.
    pub front: FrameBuffer,
    /// The pop-on staging buffer.
    pub back: FrameBuffer,
    /// Which buffer incoming words paint into.
    pub write: WriteTarget,
    /// The library status.
    pub status: Status,
}

/// `CAPTION_FRAME_TEXT_BYTES` (`caption.h`) — the `to_text` output capacity.
pub const CAPTION_FRAME_TEXT_BYTES: usize = 4 * ((SCREEN_COLS + 2) * SCREEN_ROWS) + 1;

impl Frame {
    /// A fresh frame: [`Frame::init`] semantics — `write` NULL, timestamp
    /// −1, state cleared with `row = 14`, both buffers zeroed. `status`
    /// takes the zero value (the C's `caption_frame_init` leaves it
    /// uninitialized; unobservable — see the module docs).
    #[must_use]
    pub fn new() -> Self {
        let mut f = Self {
            timestamp: -1.0,
            xds: Xds::new(),
            state: State {
                row: (SCREEN_ROWS - 1) as i8,
                ..State::default()
            },
            front: FrameBuffer::default(),
            back: FrameBuffer::default(),
            write: WriteTarget::None,
            status: Status::default(),
        };
        f.init();
        f
    }

    /// `caption_frame_init` — re-initialize in place (xds, state, buffers).
    /// Does not touch `status` (the C doesn't either).
    pub fn init(&mut self) {
        self.xds = Xds::new();
        self.state_clear();
        self.back = FrameBuffer::default();
        self.front = FrameBuffer::default();
    }

    /// `caption_frame_state_clear` — write NULL, timestamp −1, state cleared
    /// with `row = SCREEN_ROWS - 1`.
    pub fn state_clear(&mut self) {
        self.write = WriteTarget::None;
        self.timestamp = -1.0;
        self.state = State {
            row: (SCREEN_ROWS - 1) as i8,
            ..State::default()
        };
    }

    /// `caption_frame_popon` — writing into the back (pop-on staging)
    /// buffer.
    #[must_use]
    pub fn popon(&self) -> bool {
        self.write == WriteTarget::Back
    }

    /// `caption_frame_painton` — writing into the front (displayed) buffer.
    #[must_use]
    pub fn painton(&self) -> bool {
        self.write == WriteTarget::Front
    }

    /// `caption_frame_rollup` — the roll-up row count for the current `rup`
    /// (`_caption_frame_rollup[] = {0, 2, 3, 4}`).
    #[must_use]
    pub fn rollup(&self) -> u8 {
        match self.state.rup {
            0 => 0,
            1 => 2,
            2 => 3,
            _ => 4,
        }
    }

    /// `caption_frame_timestamp`.
    #[must_use]
    pub fn frame_timestamp(&self) -> f64 {
        self.timestamp
    }

    fn write_buffer(&self) -> Option<&FrameBuffer> {
        match self.write {
            WriteTarget::None => None,
            WriteTarget::Front => Some(&self.front),
            WriteTarget::Back => Some(&self.back),
        }
    }

    fn write_buffer_mut(&mut self) -> Option<&mut FrameBuffer> {
        match self.write {
            WriteTarget::None => None,
            WriteTarget::Front => Some(&mut self.front),
            WriteTarget::Back => Some(&mut self.back),
        }
    }

    /// `frame_buffer_cell` — the bounds-checked cell of a buffer (the C
    /// returns NULL for a NULL buffer or out-of-range row/col).
    fn buffer_cell(buffer: Option<&FrameBuffer>, row: i32, col: i32) -> Option<&Cell> {
        let buffer = buffer?;
        if row < 0 || row >= SCREEN_ROWS as i32 || col < 0 || col >= SCREEN_COLS as i32 {
            return None;
        }
        Some(&buffer.cell[row as usize][col as usize])
    }

    /// Read one cell of a buffer by target (the runner's dump access; the
    /// C has no such accessor — it indexes the struct directly).
    #[must_use]
    pub fn cell(&self, target: WriteTarget, row: i32, col: i32) -> Option<&Cell> {
        let buffer = match target {
            WriteTarget::None => None,
            WriteTarget::Front => Some(&self.front),
            WriteTarget::Back => Some(&self.back),
        };
        Self::buffer_cell(buffer, row, col)
    }

    /// `caption_frame_write_char` — write one character into the write
    /// buffer at (row, col) with the given style/underline. Returns false
    /// (no write) when no mode is set, the character is not CEA-608
    /// encodable (`_eia608_from_utf8(c) == 0` — **including the empty
    /// character**, the backspace/delete quirk), or (row, col) is out of
    /// range.
    pub fn write_char(
        &mut self,
        row: i32,
        col: i32,
        style: Style,
        underline: bool,
        c: &[u8],
    ) -> bool {
        if self.write == WriteTarget::None || crate::from_utf8::from_utf8(c) == 0 {
            return false;
        }
        if row < 0 || row >= SCREEN_ROWS as i32 || col < 0 || col >= SCREEN_COLS as i32 {
            return false;
        }
        let Some(buffer) = self.write_buffer_mut() else {
            return false;
        };
        let cell = &mut buffer.cell[row as usize][col as usize];
        if utf8::char_copy(&mut cell.data, c) != 0 {
            cell.uln = underline;
            cell.sty = style as u8;
            true
        } else {
            false
        }
    }

    /// `caption_frame_read_char` — read one cell of the FRONT buffer (the C
    /// always reads from front). `None` for out-of-range (row, col) — the
    /// C returns `EIA608_CHAR_NULL` with style white / underline 0, which
    /// the callers treat identically (the character is empty either way).
    #[must_use]
    pub fn read_char(&self, row: i32, col: i32) -> Option<(Style, bool, &[u8])> {
        let cell = Self::buffer_cell(Some(&self.front), row, col)?;
        Some((cell.style(), cell.uln, cell.char()))
    }

    /// `caption_frame_carriage_return` — the roll-up scroll: with a valid
    /// row and roll-up mode active (`rup ≥ 1`), shift the write buffer's
    /// rows `[row - (rup - 1) .. 15)` up by one, reset the column and clear
    /// the last row. Without roll-up mode the C returns OK without moving
    /// anything; an out-of-range row is an ERROR.
    fn carriage_return(&mut self) -> Status {
        let row = self.state.row;
        if row < 0 || i32::from(row) >= SCREEN_ROWS as i32 {
            return Status::Error;
        }
        let r = i32::from(row) - (self.state.rup as i32 - 1);
        if r <= 0 || self.rollup() == 0 {
            return Status::Ok;
        }
        // Shift rows up by one: row r-1 ← r, …, 13 ← 14. The C memcpys
        // whole rows of cells (the stale bytes past each character's NUL
        // travel along — unobservable through the NUL-terminated reads).
        let rows: Vec<[Cell; SCREEN_COLS]> = (r as usize..SCREEN_ROWS)
            .map(|i| {
                self.write_buffer()
                    .map_or([Cell::default(); SCREEN_COLS], |b| b.cell[i])
            })
            .collect();
        if let Some(buffer) = self.write_buffer_mut() {
            for (offset, src) in rows.into_iter().enumerate() {
                buffer.cell[r as usize + offset - 1] = src;
            }
        }
        self.state.col = 0;
        if let Some(buffer) = self.write_buffer_mut() {
            buffer.cell[SCREEN_ROWS - 1] = [Cell::default(); SCREEN_COLS];
        }
        Status::Ok
    }

    /// `eia608_write_char` — write the character at the state cursor
    /// (advancing the column on success). Out-of-range row/col: no-op. The
    /// column is `int8_t` in C (truncating); reachable values stay 0..=32,
    /// so the wrapping add matches.
    fn eia608_write_char(&mut self, c: &[u8]) -> Status {
        if c.is_empty() || c[0] == 0 {
            // NO-OP (the C's `0 == c || 0 == c[0]`)
        } else if i32::from(self.state.row) < 0
            || i32::from(self.state.row) >= SCREEN_ROWS as i32
            || i32::from(self.state.col) < 0
            || i32::from(self.state.col) >= SCREEN_COLS as i32
        {
            // NO-OP (out of range)
        } else if self.write_char(
            i32::from(self.state.row),
            i32::from(self.state.col),
            self.state.style(),
            self.state.uln,
            c,
        ) {
            self.state.col = self.state.col.wrapping_add(1);
        }
        Status::Ok
    }

    /// `caption_frame_end` — pop the staging buffer onto the front (whole
    /// buffer copy), clear the staging buffer, READY.
    fn end(&mut self) -> Status {
        self.front = self.back;
        self.back = FrameBuffer::default();
        Status::Ready
    }

    /// `caption_frame_decode_preamble`.
    fn decode_preamble(&mut self, cc_data: u16) -> Status {
        let (row, col, sty, _chan, uln) = eia608::parse_preamble(cc_data);
        self.state.row = row;
        self.state.col = col as i8; // ≤ 28 — fits
        self.state.sty = sty as u8;
        self.state.uln = uln;
        Status::Ok
    }

    /// `caption_frame_decode_midrowchange`.
    fn decode_midrowchange(&mut self, cc_data: u16) -> Status {
        let (_chan, sty, uln) = eia608::parse_midrowchange(cc_data);
        if let (Some(sty), Some(uln)) = (sty, uln) {
            self.state.sty = sty as u8;
            self.state.uln = uln;
        }
        Status::Ok
    }

    /// `caption_frame_backspace` — column − 1 (never wrapping below 0),
    /// then a `write_char` with the EMPTY character — which `write_char`
    /// REJECTS (the C quirk: nothing is erased). READY.
    fn backspace(&mut self) -> Status {
        self.state.col = if 0 < self.state.col {
            self.state.col.wrapping_sub(1)
        } else {
            0
        };
        self.write_char(
            i32::from(self.state.row),
            i32::from(self.state.col),
            Style::White,
            false,
            charmap::CHAR_NULL,
        );
        Status::Ready
    }

    /// `caption_frame_delete_to_end_of_row` — `write_char` of the EMPTY
    /// character for every column from the cursor to the row end — all
    /// rejected (the C quirk: nothing is erased). READY.
    fn delete_to_end_of_row(&mut self) -> Status {
        if self.write != WriteTarget::None {
            for c in self.state.col..SCREEN_COLS as i8 {
                self.write_char(
                    i32::from(self.state.row),
                    i32::from(c),
                    Style::White,
                    false,
                    charmap::CHAR_NULL,
                );
            }
        }
        Status::Ready
    }

    /// `caption_frame_decode_control` — the control-command dispatch.
    fn decode_control(&mut self, cc_data: u16) -> Status {
        let (cmd, _cc) = eia608::parse_control(cc_data);
        match cmd {
            // PAINT ON
            Control::ResumeDirectCaptioning => {
                self.state.rup = 0;
                self.write = WriteTarget::Front;
                Status::Ok
            }
            Control::EraseDisplayMemory => {
                self.front = FrameBuffer::default();
                Status::Ready
            }
            // ROLL-UP
            Control::RollUp2 => {
                self.state.rup = 1;
                self.write = WriteTarget::Front;
                Status::Ok
            }
            Control::RollUp3 => {
                self.state.rup = 2;
                self.write = WriteTarget::Front;
                Status::Ok
            }
            Control::RollUp4 => {
                self.state.rup = 3;
                self.write = WriteTarget::Front;
                Status::Ok
            }
            Control::CarriageReturn => self.carriage_return(),
            // Corrections (the C's comment: "Is this only valid as part of
            // paint on?")
            Control::Backspace => self.backspace(),
            Control::DeleteToEndOfRow => self.delete_to_end_of_row(),
            // POP ON
            Control::ResumeCaptionLoading => {
                self.state.rup = 0;
                self.write = WriteTarget::Back;
                Status::Ok
            }
            Control::EraseNonDisplayedMemory => {
                self.back = FrameBuffer::default();
                Status::Ok
            }
            Control::EndOfCaption => self.end(),
            // cursor positioning
            Control::TabOffset0
            | Control::TabOffset1
            | Control::TabOffset2
            | Control::TabOffset3 => {
                self.state.col = self.state.col.wrapping_add((cmd.word() - 0x1720) as i8);
                Status::Ok
            }
            // Unhandled
            Control::AlarmOff
            | Control::AlarmOn
            | Control::TextRestart
            | Control::TextResumeTextDisplay
            | Control::Other(_) => Status::Ok,
        }
    }

    /// `caption_frame_decode_text` — the text path: westeu words
    /// backspace first (replace-previous), then write char1 (and char2 for
    /// basicna pairs).
    fn decode_text(&mut self, cc_data: u16) -> Status {
        let decoded = eia608::to_utf8(cc_data);
        if eia608::is_westeu(cc_data) {
            // Extended characters replace the previous character for back
            // compatibility (the C calls backspace BEFORE writing, and
            // backspace does not erase — the new character lands on the
            // previous cell; the cell after it keeps the old character).
            self.backspace();
        }
        if decoded.size > 0 {
            self.eia608_write_char(decoded.char1);
        }
        if decoded.size > 1 {
            self.eia608_write_char(decoded.char2);
        }
        Status::Ok
    }

    /// `caption_frame_decode` — decode one CEA-608 word into the frame.
    /// The whole protocol state machine; see the module docs for the order
    /// of the checks (parity → padding → timestamp → duplicate skip →
    /// XDS → control → text → preamble → midrow; an unclassified word
    /// leaves `status` UNCHANGED — the C does not reset it).
    pub fn decode(&mut self, cc_data: u16, timestamp: f64) -> Status {
        if !eia608::parity_varify(cc_data) {
            self.status = Status::Error;
            return self.status;
        }
        if eia608::is_padding(cc_data) {
            self.status = Status::Ok;
            return self.status;
        }
        if self.timestamp < 0.0 || self.status == Status::Ready {
            self.timestamp = timestamp;
        }
        // skip duplicate control commands. We also skip duplicate specialna
        // to match the behaviour of iOS/vlc
        if (eia608::is_specialna(cc_data) || eia608::is_control(cc_data))
            && cc_data == self.state.cc_data
        {
            self.status = Status::Ok;
            return self.status;
        }
        self.state.cc_data = cc_data;
        // The C has two branches with the identical body here (an open XDS
        // packet takes precedence, else an XDS word starts one); merged —
        // same behaviour, no clippy::if_same_then_else.
        if self.xds.state != 0 || eia608::is_xds(cc_data) {
            self.status = self.xds.decode(cc_data);
        } else if eia608::is_control(cc_data) {
            self.status = self.decode_control(cc_data);
        } else if eia608::is_basicna(cc_data)
            || eia608::is_specialna(cc_data)
            || eia608::is_westeu(cc_data)
        {
            // Don't decode text if we dont know what mode we are in.
            if self.write == WriteTarget::None {
                self.status = Status::Ok;
                return self.status;
            }
            self.status = self.decode_text(cc_data);
            // If we are in paint on mode, display immediately
            if self.status == Status::Ok && self.painton() {
                self.status = Status::Ready;
            }
        } else if eia608::is_preamble(cc_data) {
            self.status = self.decode_preamble(cc_data);
        } else if eia608::is_midrowchange(cc_data) {
            self.status = self.decode_midrowchange(cc_data);
        }
        self.status
    }

    /// `caption_frame_from_text` — fill the frame from a text string (the
    /// `obs-output.c` caption-text entry): leading whitespace per line is
    /// skipped, lines wrap at [`SCREEN_COLS`] characters
    /// ([`utf8::wrap_length`]), at most [`SCREEN_ROWS`] rows, then
    /// the staging buffer is popped onto the front. Characters that are not
    /// CEA-608-encodable are skipped but still consume a column
    /// (`write_char` rejects them).
    pub fn from_text(&mut self, data: &str) {
        // The C takes a NUL-terminated C string (strlen); a Rust &str may
        // contain interior NULs — operate on the contents up to the first
        // NUL, like C's strlen would.
        let bytes = data.as_bytes();
        let eff = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let bytes = &bytes[..eff];
        let mut size: isize = bytes.len() as isize; // ssize_t in C
        self.init();
        self.write = WriteTarget::Back;
        let mut i = 0;
        let mut r = 0;
        while i < bytes.len() && size > 0 && r < SCREEN_ROWS {
            // skip whitespace at start of line
            while size > 0 && utf8::char_whitespace(&bytes[i..]) {
                let s = utf8::char_length(&bytes[i..]) as isize;
                i += s as usize;
                size -= s;
            }
            // get character count for wrap (or rest of line)
            let char_count = utf8::wrap_length(&bytes[i..], SCREEN_COLS);
            // write to caption frame
            for c in 0..char_count {
                // i <= bytes.len() always (size tracks the remaining
                // bytes); past the end the character reads as the empty
                // slice (the C's NUL) and write_char rejects it.
                let char_length = utf8::char_length(&bytes[i..]);
                self.write_char(r as i32, c as i32, Style::White, false, &bytes[i..]);
                i += char_length;
                size -= char_length as isize;
            }
            r += usize::from(char_count != 0); // Update row num only if not blank
        }
        self.end();
    }

    /// `caption_frame_to_text` — render the FRONT buffer as text: per row,
    /// leading whitespace is skipped, trailing whitespace after the first
    /// printable character is kept; rows are joined with `\r\n` (emitted
    /// before the first character of each non-empty row). Returns the
    /// bytes (the C fills a caller buffer of
    /// [`CAPTION_FRAME_TEXT_BYTES`] and returns the size — the port
    /// returns exactly those bytes).
    #[must_use]
    pub fn to_text(&self) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::with_capacity(CAPTION_FRAME_TEXT_BYTES);
        let mut crlf = 0;
        let mut count = 0;
        for r in 0..SCREEN_ROWS {
            crlf += count;
            count = 0;
            for c in 0..SCREEN_COLS {
                // The C always reads from front; out-of-range cannot happen
                // here (r/c are in range) but the C's read_char would
                // return "" — same as the empty-cell path.
                let chr = self
                    .read_char(r as i32, c as i32)
                    .map_or(&[] as &[u8], |(_, _, ch)| ch);
                // dont start a new line until we encounter at least one
                // printable character
                if !chr.is_empty() && (count > 0 || !utf8::char_whitespace(chr)) {
                    if crlf > 0 {
                        out.extend_from_slice(b"\r\n");
                        crlf = 0;
                    }
                    out.extend_from_slice(chr);
                    count += 1;
                }
            }
        }
        out
    }
}

impl Default for Frame {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    fn style(&self) -> Style {
        match self.sty {
            0 => Style::White,
            1 => Style::Green,
            2 => Style::Blue,
            3 => Style::Cyan,
            4 => Style::Red,
            5 => Style::Yellow,
            6 => Style::Magenta,
            _ => Style::Italics,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eia608;

    /// A parity'd control word for the test sessions.
    fn ctrl(cmd: Control, cc: u16) -> u16 {
        eia608::control_command(cmd, cc)
    }

    #[test]
    fn fresh_frame_state() {
        let f = Frame::new();
        assert_eq!(f.timestamp, -1.0);
        assert_eq!(f.write, WriteTarget::None);
        assert_eq!(f.status, Status::Error); // the zero value (documented)
        assert_eq!(f.state.row, 14); // SCREEN_ROWS - 1 — the C's state_clear
        assert_eq!(f.state.col, 0);
        assert_eq!(f.state.rup, 0);
        assert!(!f.painton());
        assert!(!f.popon());
        assert_eq!(f.rollup(), 0);
    }

    #[test]
    fn popon_session() {
        // POP ON → text → END OF CAPTION → the text lands on the front.
        let mut f = Frame::new();
        assert_eq!(
            f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0),
            Status::Ok
        );
        assert_eq!(f.write, WriteTarget::Back);
        assert_eq!(f.timestamp, 1.0);
        // "HI" as a basicna pair
        let hi = eia608::parity(0x4849);
        assert_eq!(f.decode(hi, 1.0), Status::Ok); // pop-on: not READY yet
        assert_eq!(f.status, Status::Ok);
        assert_eq!(f.decode(ctrl(Control::EndOfCaption, 0), 1.0), Status::Ready);
        assert_eq!(f.write, WriteTarget::Back); // end() does not change write
        assert_eq!(f.to_text(), b"HI");
        // the back buffer was cleared by end()
        assert!(f.cell(WriteTarget::Back, 0, 0).unwrap().char().is_empty());
    }

    #[test]
    fn painton_session() {
        // PAINT ON → text displays immediately (READY per word).
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeDirectCaptioning, 0), 2.0);
        assert_eq!(f.write, WriteTarget::Front);
        assert_eq!(f.decode(eia608::parity(0x4100), 2.0), Status::Ready);
        assert_eq!(f.to_text(), b"A");
    }

    #[test]
    fn text_without_mode_is_ignored() {
        let mut f = Frame::new();
        // no POP ON / PAINT ON yet: text words are dropped (status OK)
        assert_eq!(f.decode(eia608::parity(0x4142), 1.0), Status::Ok);
        assert_eq!(f.to_text(), b"");
    }

    #[test]
    fn parity_failure_and_padding() {
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0);
        // a bad-parity word → ERROR, timestamp NOT updated
        assert_eq!(f.decode(0x1234, 5.0), Status::Error);
        assert_eq!(f.timestamp, 1.0);
        // padding → OK (and clears a previous ERROR)
        assert_eq!(f.decode(0x8080, 5.0), Status::Ok);
        assert_eq!(f.timestamp, 1.0); // padding does not update the timestamp
        // after READY the next accepted word re-timestamps
        f.decode(ctrl(Control::EndOfCaption, 0), 1.0);
        assert_eq!(f.status, Status::Ready);
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 7.5);
        assert_eq!(f.timestamp, 7.5);
    }

    #[test]
    fn duplicate_control_skip() {
        let mut f = Frame::new();
        let pop = ctrl(Control::ResumeCaptionLoading, 0);
        f.decode(pop, 1.0);
        // the same control word again → skipped (status OK, state.cc_data
        // unchanged)
        assert_eq!(f.decode(pop, 1.0), Status::Ok);
        assert_eq!(f.write, WriteTarget::Back);
        // a padding word in between does NOT break the skip (the C does not
        // update state.cc_data for padding)
        f.decode(0x8080, 1.0);
        assert_eq!(f.decode(pop, 1.0), Status::Ok);
        // a different control word resets the memory
        f.decode(ctrl(Control::Backspace, 0), 1.0);
        assert_eq!(f.decode(pop, 1.0), Status::Ok);
        assert_eq!(f.write, WriteTarget::Back);
        // the skip is observable through the status: the first backspace
        // returns READY, an identical repeat is skipped and returns OK
        // (verified against the compiled C)
        let bs = ctrl(Control::Backspace, 0);
        assert_eq!(f.decode(bs, 1.0), Status::Ready);
        assert_eq!(f.decode(bs, 1.0), Status::Ok);
        // ...and the column only moved once
        assert_eq!(f.state.col, 0);
    }

    #[test]
    fn backspace_does_not_erase() {
        // The pinned-C quirk: backspace moves the column but the cell keeps
        // its character (write_char rejects the empty character).
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0);
        // position at row 0 (the initial row is 14 — SCREEN_ROWS - 1)
        f.decode(eia608::row_column_preamble(0, 0, false, false), 1.0);
        f.decode(eia608::parity(0x4142), 1.0); // "AB" at cols 0..2
        f.decode(ctrl(Control::Backspace, 0), 1.0);
        assert_eq!(f.state.col, 1);
        assert_eq!(f.cell(WriteTarget::Back, 0, 1).unwrap().char(), b"B"); // still there
        // writing "C" now lands on col 1, overwriting B
        f.decode(eia608::parity(0x4300), 1.0); // "C"
        assert_eq!(f.cell(WriteTarget::Back, 0, 1).unwrap().char(), b"C");
        assert_eq!(f.cell(WriteTarget::Back, 0, 2).unwrap().char(), b"");
        f.decode(ctrl(Control::EndOfCaption, 0), 1.0);
        assert_eq!(f.to_text(), b"AC");
    }

    #[test]
    fn delete_to_end_of_row_does_not_erase() {
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0);
        f.decode(eia608::parity(0x4142), 1.0); // "AB"
        f.decode(ctrl(Control::DeleteToEndOfRow, 0), 1.0);
        f.decode(ctrl(Control::EndOfCaption, 0), 1.0);
        assert_eq!(f.to_text(), b"AB"); // nothing erased (the quirk)
    }

    #[test]
    fn westeu_replaces_previous() {
        // "CAFE" + westeu-Á (0x1220): backspace (col 4→3) then write Á at
        // col 3 — overwriting E; the text is "CAFÁ".
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0);
        for w in [0x4341, 0x4600, 0x4500] {
            f.decode(eia608::parity(w), 1.0);
        }
        // note: 0x4341 = "CA", 0x4600 = "F", 0x4500 = "E" → cols 0..3
        f.decode(eia608::parity(0x1220), 1.0); // westeu Á
        f.decode(ctrl(Control::EndOfCaption, 0), 1.0);
        assert_eq!(f.to_text(), "CAF\u{c1}".as_bytes());
    }

    #[test]
    fn rollup_session() {
        // ROLL UP 2 → three lines with CR → the screen shows the last two.
        let mut f = Frame::new();
        f.decode(ctrl(Control::RollUp2, 0), 1.0);
        assert_eq!(f.write, WriteTarget::Front);
        assert_eq!(f.state.rup, 1);
        assert_eq!(f.rollup(), 2);
        // position at row 13 (the roll-up anchor area) via preamble
        let pre = eia608::row_column_preamble(13, 0, false, false);
        f.decode(pre, 1.0);
        assert_eq!(f.state.row, 13);
        // line 1
        f.decode(eia608::parity(0x4141), 1.0); // "AA"
        f.decode(ctrl(Control::CarriageReturn, 0), 1.0);
        // line 2
        f.decode(eia608::parity(0x4242), 1.0); // "BB"
        f.decode(ctrl(Control::CarriageReturn, 0), 1.0);
        // line 3
        f.decode(eia608::parity(0x4343), 1.0); // "CC"
        // The shift window starts at row - (rup-1) = 13 and the anchor row
        // stays 13: the first CR moves AA to row 12; the second CR shifts
        // row 13 (BB) onto row 12 — AA is OVERWRITTEN (the roll-up 2 window
        // is rows 12..13, showing the last two lines).
        assert_eq!(f.cell(WriteTarget::Front, 12, 0).unwrap().char(), b"B");
        assert_eq!(f.cell(WriteTarget::Front, 13, 0).unwrap().char(), b"C");
        assert!(f.cell(WriteTarget::Front, 14, 0).unwrap().char().is_empty());
        // "CC" was written at row 13 cols 0..1 without a trailing CR — the
        // column sits at 2; the anchor row never moves.
        assert_eq!(f.state.col, 2);
        assert_eq!(f.state.row, 13);
    }

    #[test]
    fn carriage_return_without_rollup_is_noop() {
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0);
        // rup = 0 → rollup() == 0 → CR returns OK without moving
        assert_eq!(f.decode(ctrl(Control::CarriageReturn, 0), 1.0), Status::Ok);
        assert_eq!(f.state.col, 0); // unchanged (was 0)
    }

    #[test]
    fn tabs_move_the_column() {
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0);
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0); // dup — skipped
        // position at row 0 (the initial row is 14)
        f.decode(eia608::row_column_preamble(0, 0, false, false), 1.0);
        // tab offset 3 via the tab word family
        let tab3 = eia608::tab(3, 0);
        f.decode(tab3, 1.0);
        assert_eq!(f.state.col, 3);
        f.decode(eia608::parity(0x4100), 1.0); // "A" at col 3
        assert_eq!(f.cell(WriteTarget::Back, 0, 3).unwrap().char(), b"A");
        f.decode(ctrl(Control::EndOfCaption, 0), 1.0);
        // to_text skips EMPTY cells (only whitespace characters would be
        // skipped as leading) — the output is "A", not "   A".
        assert_eq!(f.to_text(), b"A");
    }

    #[test]
    fn erase_commands() {
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0);
        f.decode(eia608::parity(0x4142), 1.0);
        f.decode(ctrl(Control::EraseNonDisplayedMemory, 0), 1.0);
        assert!(f.cell(WriteTarget::Back, 0, 0).unwrap().char().is_empty());
        f.decode(ctrl(Control::EndOfCaption, 0), 1.0);
        assert_eq!(f.to_text(), b"");
        // front erase → READY
        f.decode(ctrl(Control::ResumeDirectCaptioning, 0), 1.0);
        f.decode(eia608::parity(0x4100), 1.0);
        assert_eq!(
            f.decode(ctrl(Control::EraseDisplayMemory, 0), 1.0),
            Status::Ready
        );
        assert_eq!(f.to_text(), b"");
    }

    #[test]
    fn xds_interception() {
        // An XDS word while no packet is open starts one; subsequent words
        // go to the XDS machine, not the caption path.
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeCaptionLoading, 0), 1.0);
        // is_xds needs (0x7070 & cc) == 0 and (0x0F0F & cc) != 0 — the
        // usable bits are 0..3 and 11; 0x000F parity'd is 0x808F.
        let xds_word = eia608::parity(0x000F);
        assert!(eia608::is_xds(xds_word));
        assert_eq!(xds_word, 0x808F);
        assert_eq!(f.decode(xds_word, 1.0), Status::Ok);
        assert_eq!(f.xds.state, 1);
        // a text word now goes to XDS, not the caption screen
        f.decode(eia608::parity(0x4142), 1.0);
        assert_eq!(f.to_text(), b"");
        assert_eq!(f.xds.size, 2);
    }

    #[test]
    fn from_text_wraps_and_skips() {
        let mut f = Frame::new();
        // 40 chars > 32 → two rows; leading whitespace skipped
        let text = "   ABCDEFGH IJKLMNOP QRSTUVWXYZ 0123456789";
        f.from_text(text);
        assert!(f.popon()); // from_text stages into back; end() pops but
        // leaves write=Back (the C does not reset it)
        let t = f.to_text();
        let t = std::str::from_utf8(&t).unwrap();
        // row 0: 32 chars; the wrap splits at the last whitespace ≤ 32
        assert!(t.contains("0123456789"), "{t:?}");
        assert!(t.starts_with("ABCDEFGH"), "{t:?}");
        // at most 15 rows
        assert!(t.matches("\r\n").count() <= 14);
    }

    #[test]
    fn from_text_multiline_and_unencodable() {
        let mut f = Frame::new();
        f.from_text("AB\nCD");
        let t = f.to_text();
        assert_eq!(&t, b"AB\r\nCD");
        // an unencodable character (CJK) is skipped but consumes a column
        let mut f2 = Frame::new();
        f2.from_text("A\u{4f60}B"); // 你 U+4F60 — not CEA-608
        let t2 = f2.to_text();
        // the unencodable character is skipped but consumes a column:
        // A at col 0, B at col 2; to_text emits the non-empty cells only.
        assert_eq!(&t2, b"AB");
        assert_eq!(f2.cell(WriteTarget::Front, 0, 1).unwrap().char(), b"");
        assert_eq!(f2.cell(WriteTarget::Front, 0, 2).unwrap().char(), b"B");
    }

    #[test]
    fn to_text_joins_rows_with_crlf() {
        let mut f = Frame::new();
        f.decode(ctrl(Control::ResumeDirectCaptioning, 0), 1.0);
        // row 0 via preamble, row 2 via preamble
        f.decode(eia608::row_column_preamble(0, 0, false, false), 1.0);
        f.decode(eia608::parity(0x4100), 1.0); // "A" row 0
        f.decode(eia608::row_column_preamble(2, 0, false, false), 2.0);
        f.decode(eia608::parity(0x4200), 2.0); // "B" row 2
        // rows 1 is empty → crlf carries over
        assert_eq!(f.to_text(), b"A\r\nB");
        assert_eq!(f.timestamp, 2.0);
    }

    #[test]
    fn status_update_sticky() {
        assert_eq!(status_update(Status::Ok, Status::Ready), Status::Ready);
        assert_eq!(status_update(Status::Ready, Status::Ok), Status::Ready);
        assert_eq!(status_update(Status::Ok, Status::Error), Status::Error);
        assert_eq!(status_update(Status::Error, Status::Ready), Status::Error);
        assert_eq!(status_update(Status::Ok, Status::Ok), Status::Ok);
    }
}
