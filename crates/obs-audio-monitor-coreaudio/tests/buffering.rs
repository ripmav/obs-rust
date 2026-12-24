//! The queue-bookkeeping tests (P2-15.4, S-065 §5.3): the R26 playback
//! refill, the R27 fill loop (incl. the D-1 enqueue-failure deviation),
//! the R28 completion/starvation-pause cycle and the R25 pause discard —
//! driven through a fake [`QueueActions`] (the real AudioToolbox side
//! lives in the macOS-only `output` module).

use obs_audio_monitor_coreaudio::buffering::{BUFFER_COUNT, QueueActions, QueueBuffering};

/// The fake AudioToolbox side: records the enqueue/start/pause/stop
/// calls; enqueues can be made to fail (the D-1 path).
struct FakeQueue {
    enqueued: Vec<(usize, Vec<u8>)>,
    starts: u32,
    pauses: u32,
    stops: u32,
    /// Fail every enqueue with this status (the D-1 trigger).
    fail_with: Option<i32>,
}

impl FakeQueue {
    fn new() -> Self {
        Self {
            enqueued: Vec::new(),
            starts: 0,
            pauses: 0,
            stops: 0,
            fail_with: None,
        }
    }

    fn failing() -> Self {
        Self {
            fail_with: Some(-10_868),
            ..Self::new()
        }
    }
}

impl QueueActions for FakeQueue {
    fn enqueue(&mut self, buffer: usize, data: &[u8]) -> Result<(), i32> {
        match self.fail_with {
            Some(stat) => Err(stat),
            None => {
                self.enqueued.push((buffer, data.to_vec()));
                Ok(())
            }
        }
    }

    fn start(&mut self) {
        self.starts += 1;
    }

    fn pause(&mut self) {
        self.pauses += 1;
    }

    fn stop(&mut self) {
        self.stops += 1;
    }
}

/// The init's construction (S-065-R24 step 3): `wait_size = 3 ×
/// buffer_size`; the three buffers arrive as the init allocates them
/// (R24 step 9).
#[test]
fn initial_wait_size_is_3x_buffer_size() {
    let mut q = QueueBuffering::new(100);
    assert_eq!(q.wait_size(), 300);
    assert!(!q.paused());
    assert_eq!(q.empty_buffers_len(), 0);
    for token in 1..=BUFFER_COUNT {
        q.push_empty_buffer(token);
    }
    assert_eq!(q.empty_buffers_len(), BUFFER_COUNT);
}

/// R26: the first playback with **any** data fills immediately —
/// `wait_size` starts at 3 × `buffer_size` (90 ms in real terms — 3 ×
/// the 30 ms buffer) but drops to 0 after the first refill,
/// and every later push refills straight away (R28: it stays 0 until an
/// underrun resets it).
#[test]
fn first_playback_fills_immediately() {
    let mut q = QueueBuffering::new(100);
    let mut f = FakeQueue::new();
    for token in 1..=BUFFER_COUNT {
        q.push_empty_buffer(token);
    }
    // The C's initial wait_size is 3 × buffer_size (90 ms in real terms):
    // below it, nothing is enqueued yet — the data just accumulates in
    // `new_data`.
    q.push(&[7u8; 150], &mut f);
    assert_eq!(
        q.wait_size(),
        300,
        "below the 3 × buffer_size threshold: no refill"
    );
    assert!(f.enqueued.is_empty());
    assert_eq!(q.new_data_len(), 150);
    // 150 more bytes → 300 total ≥ wait_size → refill: wait_size drops
    // to 0 and all three buffers fill (300 bytes exactly).
    q.push(&[7u8; 150], &mut f);
    assert_eq!(q.wait_size(), 0, "wait_size drops to 0 after the refill");
    assert_eq!(f.enqueued.len(), 3);
    assert_eq!(f.enqueued[0], (1, vec![7u8; 100]));
    assert_eq!(f.enqueued[1], (2, vec![7u8; 100]));
    assert_eq!(f.enqueued[2], (3, vec![7u8; 100]));
    assert_eq!(q.new_data_len(), 0);
    assert_eq!(q.empty_buffers_len(), 0);
    assert_eq!(f.pauses, 0);
    // From here on, wait_size is 0 → every push refills immediately
    // (R28: it stays 0 until an underrun resets it) — with no empty
    // buffers the data just accumulates.
    q.push(&[9u8; 100], &mut f);
    assert_eq!(f.enqueued.len(), 3);
    assert_eq!(q.new_data_len(), 100);
}

/// R27: `fill_buffer` returns false (nothing enqueued) while fewer than
/// `buffer_size` bytes are queued; the enqueue payload is exactly one
/// `buffer_size` chunk per call.
#[test]
fn fill_buffer_threshold_and_payloads() {
    let mut q = QueueBuffering::new(64);
    let mut f = FakeQueue::new();
    // 63 bytes queued: below the `buffer_size` threshold — the fill loop
    // (reached here through the completion side) enqueues nothing.
    q.push(&[1u8; 63], &mut f);
    q.buffer_completed(1, &mut f);
    assert!(f.enqueued.is_empty(), "63 < 64 bytes: no fill");
    // One more byte → 64: the fill runs, the payload is exactly one
    // `buffer_size` chunk.
    q.push(&[2u8; 1], &mut f);
    q.buffer_completed(2, &mut f);
    let mut expected = vec![1u8; 63];
    expected.push(2);
    assert_eq!(f.enqueued, vec![(1, expected)]);
    assert_eq!(q.empty_buffers_len(), 1, "buffer 2 stays empty");
}

/// R28: the completion callback returns the buffer to `empty_buffers` and
/// refills; when **all three** buffers are back (the queue starved) the
/// monitor pauses and `wait_size` resets to 3 × `buffer_size` (90 ms in
/// real terms).
#[test]
fn starvation_pauses_and_resets_wait_size() {
    let mut q = QueueBuffering::new(100);
    let mut f = FakeQueue::new();
    for token in 1..=BUFFER_COUNT {
        q.push_empty_buffer(token);
    }
    // Fill all three buffers (300 bytes).
    q.push(&[5u8; 300], &mut f);
    assert_eq!(f.enqueued.len(), 3);
    // All three complete back → starvation → pause + wait_size reset.
    for token in 1..=BUFFER_COUNT {
        q.buffer_completed(token, &mut f);
    }
    assert!(q.paused(), "the queue pauses on underrun (R28)");
    assert_eq!(q.wait_size(), 300, "wait_size = 3 × buffer_size again");
    assert_eq!(f.pauses, 1);
    assert_eq!(f.enqueued.len(), 3, "nothing new to enqueue");
    // Playback while paused: new audio accumulates; once 3 × buffer_size
    // (90 ms in real terms) are queued, the refill + unpause run (R26).
    q.push(&[6u8; 250], &mut f);
    assert!(
        q.paused(),
        "below the 3 × buffer_size threshold: still paused"
    );
    q.push(&[6u8; 50], &mut f);
    assert!(!q.paused(), "wait_size accumulated → the queue restarts");
    assert_eq!(f.starts, 1);
    // The 300 accumulated bytes fill all three buffers; wait_size is 0
    // from here on.
    assert_eq!(f.enqueued.len(), 6);
    assert_eq!(q.new_data_len(), 0);
}

/// R25: the pause callback discards the queued monitor audio; the
/// already-enqueued buffers keep draining (nothing else changes).
#[test]
fn pause_discards_new_data() {
    let mut q = QueueBuffering::new(100);
    let mut f = FakeQueue::new();
    q.push_empty_buffer(1);
    // 300 bytes ≥ wait_size (3 × 100) → the refill runs: the one empty
    // buffer fills (100 bytes), 200 remain queued.
    q.push(&[3u8; 300], &mut f);
    assert_eq!(f.enqueued.len(), 1);
    assert_eq!(q.new_data_len(), 200);
    q.discard_new_data();
    assert_eq!(q.new_data_len(), 0);
    assert_eq!(f.enqueued.len(), 1, "the enqueued buffers are untouched");
    assert_eq!(f.pauses, 0, "the queue itself is not paused by R25");
}

/// D-1 (the required deviation): after an enqueue failure the queue is
/// stopped (R27's shape — the two log lines + `AudioQueueStop` live in
/// the macOS module) and **new audio is dropped** instead of growing
/// `new_data` without bound (the C's unbounded growth is NOT reproduced).
#[test]
fn enqueue_failure_stops_and_drops_new_audio() {
    let mut q = QueueBuffering::new(100);
    let mut f = FakeQueue::failing();
    for token in 1..=BUFFER_COUNT {
        q.push_empty_buffer(token);
    }
    // 300 bytes ≥ wait_size (3 × 100) → the refill runs: one empty
    // buffer, one failing enqueue.
    q.push(&[4u8; 300], &mut f);
    assert!(q.enqueue_failed());
    assert_eq!(f.stops, 1, "AudioQueueStop(queue, false) ran (R27)");
    assert!(f.enqueued.is_empty());
    assert_eq!(q.new_data_len(), 200, "the un-enqueued bytes stay queued");
    // The C would keep pushing new_data here (unbounded growth); the port
    // drops the audio outright.
    q.push(&[4u8; 1000], &mut f);
    assert_eq!(q.new_data_len(), 200, "new audio is dropped (D-1)");
    assert_eq!(f.stops, 1, "no second stop");
    // The failure is sticky until the state is rebuilt (the next init /
    // reset — the C's queue never restarts either, D-1).
    assert!(q.enqueue_failed());
}

/// The completion side also respects the D-1 guard: a buffer completing
/// after a failure refills nothing new (the empty-buffer accounting only).
#[test]
fn completion_after_failure_does_not_restart() {
    let mut q = QueueBuffering::new(100);
    let mut f = FakeQueue::failing();
    q.push_empty_buffer(1);
    q.push(&[4u8; 300], &mut f);
    assert!(q.enqueue_failed());
    q.buffer_completed(1, &mut f);
    assert_eq!(f.stops, 1, "no re-enqueue attempt after the failure (D-1)");
    assert_eq!(q.new_data_len(), 200, "the queued bytes are untouched");
    assert!(!q.paused(), "one buffer back ≠ starvation (3 needed)");
}
