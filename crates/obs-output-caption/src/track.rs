//! The caption-queue state of the OBS output layer — `struct
//! obs_source_cea_708` (`obs.h:282`), `struct caption_text`
//! (`obs-internal.h:1179`) and `struct caption_track_data`
//! (`obs-internal.h:1185`), ported for P2-21.2.
//!
//! The C's `caption_track_data` owns a `pthread_mutex` (`caption_mutex`)
//! guarding every access; the port keeps the lock at the output level
//! (see [`crate::output`]) and this module is the unlocked state machine —
//! exactly the C's split (`add_caption` and the entry points' loop bodies
//! run with the caller holding the track's lock).
//!
//! Queue semantics (the done-when's "CEA-608 bytes equal" covers these):
//!
//! - The CC-packet queue (`caption_data`) is a FIFO of 3-byte CEA-708 CC
//!   packets (`deque_push_back`/`deque_pop_front`, 3 bytes per item);
//!   [`add_caption`](crate::inject::add_caption) drains it ENTIRELY per
//!   call (the C's `while (ctrack->caption_data.size > 0)` loop).
//! - The text-node queue (`caption_head`/`caption_tail`) is a FIFO of
//!   [`CaptionText`] nodes (the C's manual linked list + tail pointer);
//!   [`add_caption`](crate::inject::add_caption) pops ONE head node per
//!   call.
//! - [`CaptionTrackData::new`] mirrors `create_caption_track`
//!   (`obs-output.c:1001`): `bzalloc` — both timestamps 0, both queues
//!   empty.

use std::collections::VecDeque;

use crate::CAPTION_LINE_BYTES;

/// `struct obs_source_cea_708` (`obs.h:282`) — one batch of CEA-708 caption
/// packets as handed to [`obs_output_caption`](crate::CaptionOutput::output_caption):
/// `data` carries `packets` 3-byte CC packets (the C's
/// `deque_push_back(..., captions->data + (i * 3), 3)` loop reads exactly
/// `packets * 3` bytes), `timestamp` the source's packet timestamp (the C
/// output code does not read it on this path — it rides along in the
/// struct).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cea708Data<'a> {
    /// `data` — the CC-packet bytes (`packets * 3` of them).
    pub data: &'a [u8],
    /// `packets` — the number of 3-byte CC packets in `data`.
    pub packets: u32,
    /// `timestamp` — the source timestamp (carried, unread on this path).
    pub timestamp: u64,
}

/// `struct caption_text` (`obs-internal.h:1179`) — one queued caption-text
/// node: the (truncated) text, the display duration and the `next`
/// pointer. The C stores the text in a fixed buffer of
/// `CAPTION_LINE_BYTES + 1` bytes filled by `snprintf` (see
/// [`CaptionText::new`]); the port stores the truncated bytes as a
/// [`String`]. The C's `next` pointer is
/// the queue's linkage — modelled by the [`VecDeque`] in
/// [`CaptionTrackData::text_queue`] (append-at-tail / pop-head are the
/// only operations the C performs).
#[derive(Debug, Clone, PartialEq)]
pub struct CaptionText {
    /// `text` — the node's text: the first `min(strlen(input),
    /// CAPTION_LINE_BYTES)` bytes (up to the first NUL — the C's
    /// `strlen`-based `bytes` argument), NUL-terminated in the C's fixed
    /// buffer.
    pub text: String,
    /// `display_duration` — how long the caption stays on screen (seconds;
    /// the gating adds it to `caption_timestamp` after a successful send,
    /// `obs-output.c:1704`).
    pub display_duration: f64,
}

impl CaptionText {
    /// `caption_text_new` (`obs-output.c:3131`) — build one node:
    ///
    /// ```c
    /// struct caption_text *next = bzalloc(sizeof(struct caption_text));
    /// snprintf(&next->text[0], CAPTION_LINE_BYTES + 1, "%.*s", (int)bytes, text);
    /// next->display_duration = display_duration;
    /// ```
    ///
    /// with the caller's `bytes = strlen(text)` — i.e. the stored text is
    /// the first `min(strlen, CAPTION_LINE_BYTES)` bytes of the input, up
    /// to its first NUL (the C's `snprintf` writes at most
    /// `CAPTION_LINE_BYTES` characters + the NUL).
    ///
    /// Deviation (documented): the C truncates BYTE-wise — a truncation
    /// that splits a UTF-8 character keeps the partial tail and the C's
    /// `caption_frame_from_text` processes it byte-wise. The port's
    /// [`String`] invariant backs the cut up to the previous character
    /// boundary; the difference only manifests for input longer than
    /// [`CAPTION_LINE_BYTES`] ending mid-character (no conformance vector
    /// exercises it).
    #[must_use]
    pub fn new(text: &str, display_duration: f64) -> Self {
        let bytes = text.as_bytes();
        // The C's `bytes` argument is `strlen(text)` — the length up to the
        // first NUL (a Rust `&str` may carry interior NULs; C's `const
        // char *` may not).
        let effective = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let mut end = effective.min(CAPTION_LINE_BYTES);
        // Back up to a character boundary (see the deviation note above).
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        Self {
            text: text.get(..end).unwrap_or_default().to_owned(),
            display_duration,
        }
    }
}

/// `struct caption_track_data` (`obs-internal.h:1185`) — one video track's
/// caption state: the pending text nodes, the pending CEA-608 CC packets
/// and the two gating timestamps. All fields are public (the C's struct is
/// internal-header-public too); every access in the C happens with the
/// owning output's `caption_mutex` held — see the module docs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaptionTrackData {
    /// `caption_head`/`caption_tail` — the pending caption-text nodes,
    /// FIFO order (the C's linked list + tail pointer; append/pop-head
    /// only).
    pub text_queue: VecDeque<CaptionText>,
    /// `caption_data` — the CEA-608 CC-packet queue: the C's `deque` of
    /// 3-byte items; the port's `VecDeque<[u8; 3]>` preserves the item
    /// boundaries (`deque_pop_front(..., 3 * sizeof(uint8_t))`).
    pub cc_queue: VecDeque<[u8; 3]>,
    /// `caption_timestamp` — the frame timestamp at which the head text
    /// node was last sent; the gating sends the head when
    /// `caption_timestamp <= frame_timestamp` and then sets
    /// `caption_timestamp = frame_timestamp + display_duration`
    /// (`obs-output.c:1698-1705`). Starts at 0 (`bzalloc`; reset to 0 on
    /// start, `obs-output.c:387`).
    pub caption_timestamp: f64,
    /// `last_caption_timestamp` — the frame timestamp of the last CC-data
    /// injection; the gating injects when
    /// `last_caption_timestamp < frame_timestamp` and then sets it to
    /// `frame_timestamp` (`obs-output.c:1708-1712`). Starts at 0
    /// (`bzalloc`).
    pub last_caption_timestamp: f64,
}

impl CaptionTrackData {
    /// `create_caption_track` (`obs-output.c:1001`) — `bzalloc`: all state
    /// zeroed/empty (the C also initialises the `caption_mutex`, which the
    /// port keeps at the output level).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The push side of `obs_output_caption` (`obs-output.c:3122-3127`):
    /// queue the `packets` 3-byte CC packets from `data`, FIFO.
    ///
    /// Deviation (documented): the C reads `data + (i * 3)` for every
    /// `i < packets` — a buffer shorter than `packets * 3` bytes is an
    /// out-of-bounds read (UB) in C. The port clamps to the whole 3-byte
    /// packets available (a truncated batch contributes its complete
    /// packets only); no conformance vector exercises a short buffer (the
    /// C runner guard-pages would kill the run).
    pub fn push_cc_packets(&mut self, data: &[u8], packets: u32) {
        let count = (packets as usize).min(data.len() / 3);
        for i in 0..count {
            self.cc_queue
                .push_back([data[3 * i], data[3 * i + 1], data[3 * i + 2]]);
        }
    }

    /// The push side of `obs_output_output_caption_text2`
    /// (`obs-output.c:3168-3170`): append one text node at the tail
    /// (the C's `caption_tail = caption_text_new(text, size, ctrack->
    /// caption_tail, &ctrack->caption_head, display_duration)` — the head
    /// is set on the first append; the [`VecDeque`] handles both).
    pub fn push_text(&mut self, text: &str, display_duration: f64) {
        self.text_queue
            .push_back(CaptionText::new(text, display_duration));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CAPTION_LINE_BYTES, MAX_OUTPUT_VIDEO_ENCODERS};

    #[test]
    fn new_matches_bzalloc() {
        // create_caption_track: bzalloc — empty queues, zero timestamps.
        let t = CaptionTrackData::new();
        assert!(t.text_queue.is_empty());
        assert!(t.cc_queue.is_empty());
        assert_eq!(t.caption_timestamp, 0.0);
        assert_eq!(t.last_caption_timestamp, 0.0);
        assert_eq!(MAX_OUTPUT_VIDEO_ENCODERS, 10);
        assert_eq!(CAPTION_LINE_BYTES, 128);
    }

    #[test]
    fn cc_queue_is_fifo_of_3_byte_items() {
        let mut t = CaptionTrackData::new();
        // Two batches: 3-byte items keep their boundaries.
        t.push_cc_packets(&[0x00, 0x94, 0x20, 0x00, 0x94, 0x2f], 2);
        t.push_cc_packets(&[0x00, 0x94, 0xae], 1);
        let items: Vec<[u8; 3]> = t.cc_queue.iter().copied().collect();
        assert_eq!(
            items,
            vec![[0x00, 0x94, 0x20], [0x00, 0x94, 0x2f], [0x00, 0x94, 0xae]]
        );
        // The drain order add_caption uses (pop_front).
        assert_eq!(t.cc_queue.pop_front(), Some([0x00, 0x94, 0x20]));
        assert_eq!(t.cc_queue.len(), 2);
    }

    #[test]
    fn cc_queue_clamps_a_short_buffer() {
        // The C would read out of bounds (UB); the port clamps to the
        // whole 3-byte packets — 5 bytes with packets=3 contribute 1 item.
        let mut t = CaptionTrackData::new();
        t.push_cc_packets(&[0x01, 0x02, 0x03, 0x04, 0x05], 3);
        assert_eq!(t.cc_queue.len(), 1);
        // packets=0 contributes nothing; an empty buffer nothing.
        t.push_cc_packets(&[0x01, 0x02, 0x03], 0);
        t.push_cc_packets(&[], 7);
        assert_eq!(t.cc_queue.len(), 1);
    }

    #[test]
    fn text_truncates_at_caption_line_bytes() {
        // snprintf(buf, 129, "%.*s", bytes, text): min(strlen, 128) bytes.
        let short = "Hello, world";
        let node = CaptionText::new(short, 2.0);
        assert_eq!(node.text, short);
        assert_eq!(node.display_duration, 2.0);

        let long = "x".repeat(300);
        let node = CaptionText::new(&long, 1.5);
        assert_eq!(node.text.len(), CAPTION_LINE_BYTES);
        assert!(node.text.chars().all(|c| c == 'x'));

        // Exactly 128 bytes: no truncation.
        let exact = "y".repeat(CAPTION_LINE_BYTES);
        assert_eq!(CaptionText::new(&exact, 0.0).text.len(), CAPTION_LINE_BYTES);
    }

    #[test]
    fn text_stops_at_the_first_nul() {
        // The C's bytes argument is strlen(text) — interior NULs end the
        // stored text (snprintf %.*s stops at `bytes`).
        let node = CaptionText::new("ab\0cd", 2.0);
        assert_eq!(node.text, "ab");
        // A NUL at the start: the empty text.
        assert_eq!(CaptionText::new("\0abc", 2.0).text, "");
    }

    #[test]
    fn text_truncation_backs_up_to_a_char_boundary() {
        // Documented deviation: a truncation that would split a UTF-8
        // character backs up to the previous boundary (the C keeps the
        // partial tail; see CaptionText::new).
        // 127 ASCII bytes + a 3-byte character (U+3042 'あ' = E3 81 82):
        // the cut at 128 splits it; the port keeps 127 bytes.
        let mut s = "z".repeat(127);
        s.push('あ');
        s.push_str("tail");
        let node = CaptionText::new(&s, 2.0);
        assert_eq!(node.text.len(), 127);
        assert!(node.text.ends_with('z'));
        // A character entirely within the first 128 bytes is kept.
        let mut s2 = "z".repeat(125);
        s2.push('あ'); // bytes 125..128 — inside the bound
        s2.push_str("tail");
        let node2 = CaptionText::new(&s2, 2.0);
        assert_eq!(node2.text.len(), 128);
        assert!(node2.text.ends_with('あ'));
    }

    #[test]
    fn text_queue_is_fifo_with_durations() {
        let mut t = CaptionTrackData::new();
        t.push_text("first", 2.0);
        t.push_text("second", 3.5);
        t.push_text("third", 1.0);
        let texts: Vec<&str> = t.text_queue.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(texts, vec!["first", "second", "third"]);
        // add_caption pops ONE head per call (obs-output.c:1604-1613).
        let head = t.text_queue.pop_front().expect("head");
        assert_eq!(head.text, "first");
        assert_eq!(head.display_duration, 2.0);
        assert_eq!(t.text_queue.len(), 2);
        assert_eq!(t.text_queue.front().expect("head").text, "second");
    }
}
