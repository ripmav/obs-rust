//! The pure AudioQueue buffer bookkeeping of the CoreAudio monitor
//! (S-065-R26/R27/R28) — portable on every platform: the AudioToolbox
//! calls the actions perform live in the `#[cfg(target_os = "macos")]`
//! [`output`](crate) module, which implements [`QueueActions`] over the
//! real `AudioQueue*` API.
//!
//! [`QueueBuffering`] is the monitor's mutex-guarded state (C:
//! `empty_buffers` + `new_data` + `paused` + `wait_size`, guarded by
//! `monitor->mutex`): the playback side ([`push`](QueueBuffering::push),
//! R26), the buffer-completion side
//! ([`buffer_completed`](QueueBuffering::buffer_completed), R28) and the
//! refill loop ([`fill`](QueueBuffering::fill), R27). The queue buffers
//! are **tokens** (C's `AudioQueueBufferRef` pointers, as `usize`); the
//! actions interpret them.

use std::collections::VecDeque;

/// C `monitor->buffers[3]` — the three AudioQueue buffers the init
/// allocates (S-065-R24 step 9).
pub const BUFFER_COUNT: usize = 3;

/// The AudioToolbox side effects the buffering state machine performs —
/// the `#[cfg(target_os = "macos")]` [`output`](crate) module implements
/// this over the real `AudioQueue*` calls (+ the R27 log lines); the tests
/// use a fake.
pub trait QueueActions {
    /// C `AudioQueueEnqueueBuffer(queue, buf, 0, NULL)` — enqueue one
    /// filled buffer (the token is the `AudioQueueBufferRef`). The
    /// `Err` payload is the `OSStatus`; the R27 failure path (two log
    /// lines + `AudioQueueStop`) is the implementer's, the
    /// `enqueue_failed` bookkeeping below is [`QueueBuffering`]'s.
    fn enqueue(&mut self, buffer: usize, data: &[u8]) -> Result<(), i32>;

    /// C `AudioQueueStart(queue, NULL)` — the unpause path (R26).
    fn start(&mut self);

    /// C `AudioQueuePause(queue)` — the underrun path (R28).
    fn pause(&mut self);

    /// C `AudioQueueStop(queue, false)` — the R27 enqueue-failure path.
    fn stop(&mut self);
}

/// The monitor's mutex-guarded queue bookkeeping (C's `empty_buffers`
/// deque + `new_data` deque + `paused` + `wait_size` — S-065-R24 step 3,
/// R26/R27/R28).
///
/// # Reference defects handled here (S-065 §6)
///
/// - **D-1** (`fill_buffer` failure stalls the monitor while `new_data`
///   grows without bound): the port keeps the C's stop-and-return-true
///   shape (R27) but sets [`enqueue_failed`](QueueBuffering::enqueue_failed)
///   — after a failed enqueue, [`push`](QueueBuffering::push) **drops new
///   audio** instead of growing `new_data` unboundedly (the documented
///   deviation the spec requires; the unbounded growth is not reproduced).
/// - **D-2** (reset races the callbacks): the monitor's lifecycle holds
///   this state's lock across teardown+init — see the macos `output`
///   module; the state machine itself is lock-agnostic (the caller holds
///   the lock, as in C).
pub struct QueueBuffering {
    /// C `monitor->buffer_size` — bytes per AudioQueueBuffer (the R24
    /// formula — [`crate::device::buffer_size`]).
    buffer_size: usize,
    /// C `monitor->wait_size` — the refill threshold to unpause; starts
    /// at 3 × `buffer_size` and drops to 0 after the first
    /// refill (R26/R28: it stays 0 until an underrun resets it).
    wait_size: usize,
    /// C `new_data` — the resampled packed-float bytes awaiting a buffer.
    new_data: Vec<u8>,
    /// C `empty_buffers` — the free AudioQueue buffer tokens.
    empty_buffers: VecDeque<usize>,
    /// C `paused` — our pause, via `AudioQueuePause` (R28).
    paused: bool,
    /// The D-1 guard: an enqueue failed and the queue was stopped — new
    /// audio is dropped instead of accumulating (the documented deviation).
    enqueue_failed: bool,
}

impl QueueBuffering {
    /// The init's construction (S-065-R24 step 3): `wait_size = 3 ×
    /// buffer_size`; the three buffers are **not** here yet — the init
    /// pushes them as it allocates them (C: `deque_push_back` per
    /// `AudioQueueAllocateBuffer`, R24 step 9).
    pub fn new(buffer_size: usize) -> Self {
        Self {
            buffer_size,
            wait_size: crate::device::wait_size(buffer_size),
            new_data: Vec::new(),
            empty_buffers: VecDeque::new(),
            paused: false,
            enqueue_failed: false,
        }
    }

    /// C `deque_push_back(&empty_buffers, &buffer, …)` (R24 step 9) —
    /// register a freshly allocated AudioQueue buffer.
    pub fn push_empty_buffer(&mut self, buffer: usize) {
        self.empty_buffers.push_back(buffer);
    }

    /// C `on_audio_playback`'s guarded section (S-065-R26): push the
    /// resampled bytes; once `new_data.size >= wait_size`, zero
    /// `wait_size`, fill as many empty buffers as possible and, if
    /// paused, restart the queue. The D-1 guard drops the data outright
    /// after a failed enqueue (the C would keep growing `new_data`).
    pub fn push(&mut self, data: &[u8], actions: &mut impl QueueActions) {
        if self.enqueue_failed {
            // D-1 deviation: drop new audio — the C's unbounded growth is
            // not reproduced (S-065 §6 D-1 "Required").
            return;
        }
        self.new_data.extend_from_slice(data);
        if self.new_data.len() >= self.wait_size {
            self.wait_size = 0;
            while !self.empty_buffers.is_empty() {
                if !self.fill(actions) {
                    break;
                }
            }
            if self.paused {
                actions.start();
                self.paused = false;
            }
        }
    }

    /// C `buffer_audio` (S-065-R28) — the AudioQueue completion callback
    /// for one consumed buffer: return it to `empty_buffers`, refill as
    /// many as possible, and on full starvation (all
    /// [`BUFFER_COUNT`] buffers back) pause the queue and reset
    /// `wait_size` to 3 × `buffer_size`.
    pub fn buffer_completed(&mut self, buffer: usize, actions: &mut impl QueueActions) {
        self.empty_buffers.push_back(buffer);
        while !self.empty_buffers.is_empty() {
            if !self.fill(actions) {
                break;
            }
        }
        if self.empty_buffers.len() == BUFFER_COUNT {
            self.paused = true;
            self.wait_size = self.buffer_size * 3;
            actions.pause();
        }
    }

    /// C `fill_buffer` (S-065-R27; mutex held): with at least
    /// `buffer_size` bytes queued, pop one empty buffer, pop
    /// `buffer_size` bytes into it and enqueue. Returns `false` when
    /// there is not enough data (the C's only `false` path). On an
    /// enqueue failure the C logs two lines, stops the queue (not
    /// immediate) and still returns `true` — the port keeps that shape
    /// and additionally sets the D-1 guard (new audio drops afterwards).
    fn fill(&mut self, actions: &mut impl QueueActions) -> bool {
        if self.enqueue_failed {
            // D-1 deviation: once the enqueue failed (and the queue was
            // stopped), no further enqueues are attempted — the C would
            // keep failing (and logging) on every completion; the port
            // stays stopped (the queue never restarts in the reference
            // either — D-1).
            return false;
        }
        if self.new_data.len() < self.buffer_size {
            return false;
        }
        // The callers only invoke this while `empty_buffers` is non-empty
        // (both loops check) — the defensive `else` keeps the C's
        // unconditional pop from being a port panic.
        let Some(buffer) = self.empty_buffers.pop_front() else {
            return false;
        };
        let data: Vec<u8> = self.new_data.drain(..self.buffer_size).collect();
        match actions.enqueue(buffer, &data) {
            Ok(()) => true,
            Err(_) => {
                // R27: the two log lines + the stop are the actions'
                // (the macos module logs via `mac-helpers.h`'s `success`
                // shape); D-1: new audio drops from here on.
                actions.stop();
                self.enqueue_failed = true;
                true
            }
        }
    }

    /// C `on_audio_pause` (S-065-R25): a pause discards the queued
    /// monitor audio (`deque_free(&new_data)`); the queue keeps draining
    /// its already-enqueued buffers.
    pub fn discard_new_data(&mut self) {
        self.new_data.clear();
    }

    /// C `monitor->buffer_size`.
    pub fn buffer_size(&self) -> usize {
        self.buffer_size
    }

    /// C `monitor->paused`.
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// C `monitor->wait_size`.
    pub fn wait_size(&self) -> usize {
        self.wait_size
    }

    /// C `new_data.size`.
    pub fn new_data_len(&self) -> usize {
        self.new_data.len()
    }

    /// C `empty_buffers.size` — returned here as an **element count**:
    /// the port's deque holds buffer tokens, not bytes (the C deque's
    /// byte size is 3 × 8 B per pointer token; the starvation check
    /// `size == sizeof(buf) * 3` is semantically the port's
    /// `len() == BUFFER_COUNT`).
    pub fn empty_buffers_len(&self) -> usize {
        self.empty_buffers.len()
    }

    /// The D-1 guard flag (an enqueue failed; new audio drops).
    pub fn enqueue_failed(&self) -> bool {
        self.enqueue_failed
    }
}
