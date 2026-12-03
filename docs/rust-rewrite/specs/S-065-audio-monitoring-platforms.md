# S-065 Audio monitoring: win32 (WASAPI), osx (CoreAudio), null backends

|              |                                                                                                                                                                                                                                                                                                                                                                                           |
| ------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Status       | Draft (written from the C reference; no vectors yet — the backends need Windows / macOS hardware)                                                                                                                                                                                                                                                                                         |
| Spec version | initial (E21S2, 2026-11-28)                                                                                                                                                                                                                                                                                                                                                               |
| Reference    | OBS Studio 33.0.1: `libobs/audio-monitoring/win32/wasapi-enum-devices.c` (174), `wasapi-monitoring-available.c` (6), `wasapi-output.c` (463), `wasapi-output.h` (22); `libobs/audio-monitoring/osx/coreaudio-enum-devices.c` (226), `coreaudio-monitoring-available.c` (6), `coreaudio-output.c` (322), `mac-helpers.h` (13); `libobs/audio-monitoring/null/null-audio-monitoring.c` (35) |
| Target crate | `obs-audio-monitor-win`, `obs-audio-monitor-mac`, `obs-audio-monitor-null` (the `MonitorBackend` trait of P2-15.1)                                                                                                                                                                                                                                                                        |
| Depends on   | S-055 §7 (the shared monitor contract, engine inputs, log-level conventions), S-013-R07 (`get_audio_channels`), S-013-R58 (the FFmpeg resampler), S-013 (cfstr helpers), S-005 (deque/darray), S-006 (`astrstri`), S-023 (`os_wcs_to_utf8`, `os_utf8_to_wcs`), S-024 (`util_mul_div64`), S-009 (`close_float`, `EPSILON`)                                                                 |
| Conformance  | none yet (P2-15.3/.4 verification is "plays a tone" on real hardware)                                                                                                                                                                                                                                                                                                                     |

## 1. Scope

The three non-PulseAudio implementations of the audio-monitoring backend contract. CMake compiles exactly
one backend per platform (S-055 §9): `win32` on Windows, `osx` on macOS, `null` where no backend is wanted
(Linux without PulseAudio, BSD, and CI smoke builds). Each backend exports the same six functions:

```c
bool obs_audio_monitoring_available(void);
void obs_enum_audio_monitoring_devices(obs_enum_audio_device_cb cb, void *data);
struct audio_monitor *audio_monitor_create(obs_source_t *source);
void audio_monitor_reset(struct audio_monitor *monitor);
void audio_monitor_destroy(struct audio_monitor *monitor);
bool devices_match(const char *id1, const char *id2);
```

Out of scope: PulseAudio (S-055 §7 — S-065 mirrors it, and every difference from it is called out); the
engine side (`obs->audio.monitors` darray, `monitoring_mutex`, `monitoring_device_id`, the
`DO_NOT_SELF_MONITOR` flag handling in `obs_source`); capture (input) devices — WASAPI capture is S-051
§5.G, CoreAudio capture S-052; the audio output (S-044); the resampler internals (S-013-R58).

Device ids are the platform endpoint ids (WASAPI `MMDevice` id strings, CoreAudio device UIDs). The id
`"default"` means "the current default render endpoint" in both backends; `NULL`/empty means "no
monitoring".

## 2. Shared contract (from S-055 §7.3, restated for the port)

- `create`: zero a local (or freshly allocated) monitor struct, run the backend `init`; on failure free the
  struct's resources and return NULL (nothing registered). On success push the pointer into
  `obs->audio.monitors` under `obs->audio.monitoring_mutex`, then run `init_final` (record
  `source_has_video` where applicable, add the audio-capture callback — plus the audio-pause callback on
  osx).
- `destroy(NULL)` is a no-op; otherwise run the backend `free`, erase the pointer from the monitor list
  (under the mutex), free the struct.
- `reset`: backend-specific (each section pins it).
- **Ignore mode**: a source with `OBS_SOURCE_DO_NOT_SELF_MONITOR` whose own `device_id` setting matches the
  monitoring device id is created with `ignore = true`: no stream/queue, **no callbacks added** by
  `init_final`. `free` on an ignore monitor: win32 returns immediately (R12); osx has no ignore guard
  and runs its full teardown, each step no-oping on the never-initialised monitor (R29). (The
  `devices_match` call is `devices_match(source_device_id, monitoring_device_id)`; a missing `device_id`
  setting is NULL → no match.)
- **Callbacks are removed unconditionally** in `free` when a source is set — even for a monitor that never
  added them (the failed-create path), exactly like S-055 Q-3. `obs_source_remove_audio_capture_callback`
  on a never-added callback is a no-op in the reference (S-040), so this is harmless.
- **`muted` is ignored**: the monitor plays regardless of source mute (the callback signature carries
  `muted`; both backends mark it unused — same as S-055 R39).
- `audio_resampler_destroy(NULL)` is a no-op (S-013-R58), so free routines may call it unconditionally.

## 3. The null backend (`null-audio-monitoring.c`, 35 lines)

- **S-065-R01** `obs_audio_monitoring_available() -> false`; `obs_enum_audio_monitoring_devices` delivers
  nothing (arguments unused); `audio_monitor_create -> NULL`; `audio_monitor_reset` and
  `audio_monitor_destroy` are no-ops for **any** pointer (including non-NULL); `devices_match -> false`.
- There is no state, no logging, no thread. The port is six trivial functions; keep the
  "destroy of a non-NULL foreign pointer is a no-op" shape (the engine only destroys monitors it created,
  but the reference accepts anything).

## 4. The win32 backend (WASAPI render)

All logs of this backend carry the prefix `[audio monitoring: '<source name>'] ` where `<source name>` is
`obs_source_get_name(monitor->source)` (R08).

### 4.1 Enumeration and availability (`wasapi-enum-devices.c`)

- **S-065-R02** `obs_audio_monitoring_available() -> true`.
- **S-065-R03** `obs_enum_audio_monitoring_devices(cb, data)`: `CoCreateInstance(CLSID_MMDeviceEnumerator, CLSCTX_ALL, IID_IMMDeviceEnumerator)`. On failure: return, **no log**. `EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)`; on failure return, no log. `GetCount`; for `i in 0..count`: deliver device `i`; if
  `cb(data, name, id)` returns false stop (remaining devices are not delivered). Per-device COM failures
  are skipped silently (R04).
- **S-065-R04** Per device: `collection->Item(i, &device)` → `device->GetId(&w_id)` (a `CoTaskMemFree`
  string) → `OpenPropertyStore(STGM_READ)` → `GetValue(PKEY_Device_FriendlyName)`. Any `FAILED(hr)` at these
  four steps: release what was acquired and **continue with the next index** (no log, no callback). On
  success: `os_wcs_to_utf8` the id and the friendly name (each into a 512-byte buffer, NUL-truncated at
  511\) and call `cb(data, utf8_name, utf8_id)`.
- **S-065-R05** `get_default_id(&id)` (internal): if `*id` already set return. `CoCreateInstance` +
  `GetDefaultAudioEndpoint(eRender, eConsole)` + `GetId` + `os_wcs_to_utf8_ptr`. Any failure: `*id =`
  empty string.
- **S-065-R06** `devices_match(id1, id2)`: false if either NULL. Independently, an argument equal to
  `"default"` is replaced by the default render endpoint id (R05, freshly resolved each time — no cache).
  Result: `strcmp(id1, id2) == 0`. **No `.monitor` suffix is involved** (the WASAPI endpoint is the render
  endpoint itself — unlike PulseAudio, S-055 R34/Q-5). Two `"default"` arguments **always** match: with
  a default endpoint both resolve to its id; without one both resolve to `""` and `strcmp("", "")` is 0.

### 4.2 Monitor struct

```c
struct audio_monitor {
	obs_source_t *source;
	IAudioClient *client;        /* NULL after free_for_reconnect until the next playback re-inits */
	IAudioRenderClient *render;
	uint64_t last_recv_time;     /* ns, os_gettime_ns of the last playback */
	uint64_t prev_video_ts;      /* source last_frame_ts of the last processed block */
	uint64_t time_since_prev;    /* ns accumulated while the video ts did not advance */
	audio_resampler_t *resampler;
	uint32_t sample_rate;        /* device mix rate */
	uint32_t channels;           /* device mix channel count */
	bool source_has_video;
	bool ignore;
	int64_t lowest_audio_offset; /* dead in 33.0.1 (Q-3) */
	struct deque delay_buffer;   /* ts(u64) + frames(u32) + bytes blocks */
	uint32_t delay_size;         /* dead in 33.0.1 (Q-3) */
	DARRAY(float) buf;            /* one popped block's audio */
	SRWLOCK playback_mutex;       /* exclusive: playback + reset */
};
```

### 4.3 Init

- **S-065-R07** `audio_monitor_init(monitor, source)` (in order):
  1. `monitor->source = source`.
  1. `id = obs->audio.monitoring_device_id`. If NULL: **warn** `audio_monitor_init: No device ID set`,
     return false. (PulseAudio had no log here — S-055 R37/D-2; WASAPI logs. Keep the log.)
  1. Ignore mode (S-065-R07a, §2): **no log** on ignore (unlike PulseAudio's "Prevented feedback-loop",
     S-055 R37 — Q-1).
  1. `InitializeSRWLock(&playback_mutex)`.
  1. `audio_monitor_init_wasapi` (R08).
- **S-065-R08** `audio_monitor_init_wasapi(monitor)` (every `FAILED(hr)` logs **warn** with the
  `%08lX` code shown; each failure `return false` after releasing `immde` and the mix format):
  1. `CoCreateInstance` the enumerator → `Failed to create IMMDeviceEnumerator: %08lX`.
  1. Device: `id == "default"` → `GetDefaultAudioEndpoint(eRender, eConsole)`; else
     `os_utf8_to_wcs(id, 0, w_id, 512)` + `GetDevice(w_id)` → `Failed to get device: %08lX`.
  1. `device->Activate(IID_IAudioClient, CLSCTX_ALL)` into `monitor->client`; `device` is released
     immediately after Activate (before the error check) → `Failed to activate device: %08lX`.
  1. `client->GetMixFormat(&wfex)` → `Failed to get mix format: %08lX`.
  1. `client->Initialize(AUDCLNT_SHAREMODE_SHARED, 0, /*buffer duration*/ 10000000 /*= 1 s in 100 ns units*/, /*periodicity*/ 0, wfex, NULL)` (all six args) → `Failed to initialize: %08lX`.
  1. Resampler: `from = (engine rate, engine speakers, AUDIO_FORMAT_FLOAT_PLANAR)`,
     `to = (wfex->nSamplesPerSec, convert_speaker_layout(ext->dwChannelMask, wfex->nChannels), AUDIO_FORMAT_FLOAT)` (packed). `monitor->sample_rate = wfex->nSamplesPerSec`,
     `monitor->channels = wfex->nChannels`. Creation failure: **no log**, return false (the resampler is
     NULL; `free`/`free_for_reconnect` handle it — R09/R12).
  1. `client->GetBufferSize(&frames)` → `Failed to get buffer size: %08lX`. (The value is not used.)
  1. `client->GetService(IID_IAudioRenderClient)` into `monitor->render` → `Failed to get IAudioRenderClient: %08lX`.
  1. `client->Start()` → `Failed to start audio: %08lX`.
- **S-065-R09** `convert_speaker_layout(DWORD mask, WORD channels)`: `KSAUDIO_SPEAKER_2POINT1`
  (STEREO|LFE) → `SPEAKERS_2POINT1`; `KSAUDIO_SPEAKER_SURROUND` → `SPEAKERS_4POINT0`;
  `KSAUDIO_SPEAKER_4POINT1` (SURROUND|LFE) → `SPEAKERS_4POINT1`; `KSAUDIO_SPEAKER_5POINT1` →
  `SPEAKERS_5POINT1`; `KSAUDIO_SPEAKER_7POINT1` → `SPEAKERS_7POINT1`; **every other mask →
  `(enum speaker_layout)channels`** (raw cast, S-013-R07 then turns unknown into 0 channels — which the
  resampler treats as the channel count per S-013-R58).

### 4.4 Playback and the A/V delay loop

- **S-065-R10** `on_audio_playback(monitor, source, audio, muted)` (muted unused), under
  `TryAcquireSRWLockExclusive(&playback_mutex)` (busy → return, no log):
  1. `activate_refs == 0` → unlock and return.
  1. **Lazy reconnect**: if `monitor->client == NULL` and `audio_monitor_init_wasapi` fails →
     `free_for_reconnect` (R11) and unlock.
  1. Resample `audio` (planar) into `resample_data` (packed float, `resample_frames`, `ts_offset`);
     failure → unlock and return (no log).
  1. `client->GetCurrentPadding(&pad)`; failure → `free_for_reconnect` + unlock.
  1. `decouple = source->async_unbuffered && source->async_decoupled`. If `source_has_video && !decouple`:
     `ts = audio.timestamp - ts_offset`; if `process_audio_delay(monitor, &resample_data[0], &resample_frames, ts, pad)` returns false → unlock and return (the block stays in / is cut from the
     delay buffer, R10a). Non-video sources (and decoupled sources) skip the delay loop entirely: the
     raw resample output goes straight to the device.
  1. `render->GetBuffer(resample_frames, &output)`; failure → `free_for_reconnect` + unlock (Q-7).
  1. Volume: if `!close_float(source->user_volume, 1.0f, EPSILON)` scale `resample_data[0]` in place
     (`*cur *= vol` per sample, no clipping — S-009 `close_float`).
  1. `memcpy(output, resample_data[0], resample_frames * channels * 4)`.
  1. `render->ReleaseBuffer(resample_frames, 0)`; failure → `free_for_reconnect` + unlock.
- **S-065-R10a** `process_audio_delay(monitor, data, frames, ts, pad)` — keeps audio from rushing ahead of
  or dragging behind the video clock, by delaying or cutting blocks:
  - `blocksize = channels * 4`. `cur_time = os_gettime_ns()`. If `cur_time - last_recv_time > 1 s`:
    `deque_free(delay_buffer)` (stale audio after a 1 s silence). `last_recv_time = cur_time`.
  - `ts += source->sync_offset`. Push the block: `ts` (8 B), `*frames` (4 B), `*data`
    (`*frames * blocksize` B) onto `delay_buffer`.
  - `last_frame_ts = source->last_frame_ts`. If `prev_video_ts == 0`: `prev_video_ts = last_frame_ts`.
    Else if `prev_video_ts == last_frame_ts` (video not advancing):
    `time_since_prev += util_mul_div64(*frames, 1e9, sample_rate)`. Else: `time_since_prev = 0`.
  - Loop while `delay_buffer.size != 0`: peek the front block's `cur_ts`;
    `front_ts = cur_ts - util_mul_div64(pad, 1e9, sample_rate)`; `diff = (i64)front_ts - (i64) last_frame_ts`; `bad_diff = !last_frame_ts || llabs(diff) > 5 s || time_since_prev > 100 ms`.
    - **Rushing**: `!bad_diff && diff > 75 ms` → return **false** without consuming the block (it stays
      queued; later blocks accumulate behind it).
    - Pop `cur_ts`; pop the block's frames **into `*frames`** (the caller's variable is updated to this
      block's frame count); resize `buf` to `*frames * blocksize`; pop that many bytes into `buf.array`.
    - **Dragging**: `!bad_diff && diff < -75 ms && delay_buffer.size > 0` → `continue` (this block is
      dropped; the next block is examined). A dragging block that is the *last* one in the buffer is
      **kept** (the `size > 0` condition) — so the audio may end up slightly late rather than cut at the
      very end.
    - Otherwise: `*data = buf.array`; return **true**.
  - Empty buffer → return false (nothing played this call).
- **S-065-R11** `free_for_reconnect(monitor)` (called from the failure labels, under the lock):
  `client->Stop()` if a client exists; `render->Release()` + NULL; `client->Stop()` **again** if a client
  exists (Q-2), `client->Release()` + NULL; `audio_resampler_destroy(resampler)` + NULL;
  `deque_free(delay_buffer)`; `da_free(buf)`. The next playback call re-runs R08 lazily (R10 step 2).

### 4.5 Free, create, reset, destroy

- **S-065-R12** `audio_monitor_free(monitor)`: if `ignore` return. If `source`: remove the
  `on_audio_playback` callback. If `client`: `Stop()`. Release `client` and `render`. Destroy the
  resampler. `deque_free(delay_buffer)`. `da_free(buf)`. (The lock is **not** destroyed here; the struct
  is freed or overwritten afterwards.)
- **S-065-R13** `audio_monitor_create(source)`: zero a **local** struct; on `init` failure run R12 on the
  local struct and return NULL. On success: `out = bmemdup(&monitor, sizeof(monitor))` (the SRW lock is
  copied in its initial, uncontended state — the port SHOULD re-initialize the lock in the copy instead
  of memcpy'ing a lock), push `out` into the monitor list under the mutex, run `init_final` (set
  `source_has_video = (flags & OBS_SOURCE_VIDEO)`, add the callback — skipped in ignore mode), return
  `out`.
- **S-065-R14** `audio_monitor_reset(monitor)`: zero `new_monitor`; **hold**
  `AcquireSRWLockExclusive(&monitor->playback_mutex)` while running `init(&new_monitor, monitor->source)`; release. If success: `audio_monitor_free(monitor)`; `*monitor = new_monitor`;
  `init_final(monitor)`. If failure: R12 on `new_monitor`; the old monitor is untouched (no dangling —
  unlike PulseAudio D-3, the WASAPI reset is safe on failure).
- **S-065-R15** `audio_monitor_destroy`: as §2 (R12 + erase from list + bfree; NULL no-op).
- **S-065-R16** `init_final` (win32): ignore → nothing. Else set `source_has_video` and add the playback
  callback. (Order in `create`: list push **before** `init_final` — a callback firing before the push
  would find the monitor already in the list; keep the order.)

### 4.6 Log lines (normative, for future vectors)

warn only, all prefixed (R08): `audio_monitor_init: No device ID set`;
`audio_monitor_init_wasapi: Failed to create IMMDeviceEnumerator: %08lX`; `…: Failed to get device: %08lX`; `…: Failed to activate device: %08lX`; `…: Failed to get mix format: %08lX`; `…: Failed to initialize: %08lX`; `…: Failed to get buffer size: %08lX`; `…: Failed to get IAudioRenderClient: %08lX`;
`…: Failed to start audio: %08lX`. (`__FUNCTION__` in the reference = the named function.)

## 5. The osx backend (CoreAudio)

Logs use `mac-helpers.h` `success(stat, call)`: on non-`noErr`, **warning** `'%s: %s failed: %d'`
(`__FUNCTION__`, `call`, `stat`).

### 5.1 Enumeration and availability (`coreaudio-enum-devices.c`)

- **S-065-R17** `obs_audio_monitoring_available() -> true`.
- **S-065-R18** `obs_enum_audio_monitoring_device(cb, data, device_id, allow_inputs)` (one device):
  1. Output-capability gate: size of the `kAudioDevicePropertyStreams` (scope Output) property; the
     property query result is **not** checked — a failed query leaves size 0. If `!allow_inputs && size == 0`: return true (skip, no log).
  1. `kAudioDevicePropertyDeviceUID` → `CFStringRef cf_uid` (fail: `get audio device UID`).
  1. `kAudioDevicePropertyDeviceNameCFString` → `cf_name` (fail: `get audio device name`).
  1. `cfstr_copy_cstr(…, kCFStringEncodingUTF8)` both (fail: `failed to convert name` / `failed to convert uid`).
  1. `cb(data, name, uid)`; false stops the enumeration.
- **S-065-R19** `enum_audio_devices(cb, data, allow_inputs)`: `kAudioHardwarePropertyDevices` size
  (fail: `get data size`, return) → `malloc(size)` → `count = size / sizeof(AudioDeviceID)` → fetch
  (fail: `get data`, still free) → iterate ids (R18), stop on cb false.
- **S-065-R20** `obs_enum_audio_monitoring_devices` = `enum_audio_devices(cb, data, /*allow_inputs=*/ false)` — render-capable devices only, in system order.
- **S-065-R21** `get_default_id(&id)` (internal): if already set return. `kAudioHardwareProperty DefaultOutputDevice` → device id → resolve it through R18 with `allow_inputs = true` and a callback that
  stores the **uid** string (`*id = bstrdup(id)`; returns false after the first). Still NULL afterwards:
  `*id =` empty string.
- **S-065-R22** `devices_match(id1, id2)`: false if either NULL. `"default"` → R21 (each independently,
  no cache). Then for **each** id: enumerate **all** devices (`allow_inputs = true`) and capture the
  device **name** of the first device whose uid equals the id. Result: `name1 && name2 && strcmp(name1, name2) == 0` — matching is by **name**, not id (Q-5). An id that matches no device yields
  a NULL name → false.
- **S-065-R23** `get_desktop_default_id(&id)` (Apple-only extra export, called by
  `obs_source_audio_output_capture_device_changed`, obs-source.c:434): if already set return.
  `kAudioHardwarePropertyDefaultSystemOutputDevice` (note: System, not Output) → device id → resolve uid
  via R18 (`allow_inputs = false`). If the resolved uid is an "input" device — `device_is_input(uid)`:
  `astrstri` (case-insensitive substring, S-006) finds **none** of `soundflower`, `wavtap`, `soundsiphon`,
  `ishowu`, `blackhole`, `loopback`, `groundcontrol`, `vbcable` in the uid — free it and instead take the
  **first** device in system order whose uid contains one of those substrings (Q-6). Failure/no match:
  `*id =` empty string.

### 5.2 Monitor struct and init

```c
struct audio_monitor {
	obs_source_t *source;
	AudioQueueRef queue;
	AudioQueueBufferRef buffers[3];
	pthread_mutex_t mutex;      /* guards empty_buffers + new_data + paused/wait_size */
	struct deque empty_buffers; /* AudioQueueBufferRef (8 B) each */
	struct deque new_data;      /* resampled packed-float bytes */
	audio_resampler_t *resampler;
	size_t buffer_size;         /* bytes per AudioQueueBuffer = 300 ms of audio */
	size_t wait_size;           /* refill threshold to unpause */
	uint32_t channels;          /* engine channel count (S-013-R07) */
	volatile bool active;
	bool paused;                /* our pause, via AudioQueuePause */
	bool ignore;
};
```

- **S-065-R24** `audio_monitor_init(monitor, source)` (in order; `info` = engine audio output info,
  S-044):
  1. `channels = get_audio_channels(info->speakers)` (S-013-R07 — unknown layout → 0 channels; the ASBD
     below (R24b) then describes a 0-channel format).
  1. ASBD (R24b): `mSampleRate = info->samples_per_sec`, `kAudioFormatLinearPCM`,
     `kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked`, `mBytesPerFrame = mBytesPerPacket = 4 * channels`, `mFramesPerPacket = 1`, `mChannelsPerFrame = channels`, `mBitsPerChannel = 32`. The
     queue therefore plays at **engine** rate — CoreAudio does any conversion to the hardware rate;
     unlike WASAPI there is no resample to the device rate.
  1. `buffer_size = 4 * channels * rate / 100 * 3` (300 ms); `wait_size = 3 * buffer_size` (900 ms);
     `pthread_mutex_init_value(&mutex)` (static init, so a later failure path can still safely
     `pthread_mutex_destroy`).
  1. `uid = obs->audio.monitoring_device_id`. If `!uid || !*uid`: return false — **no log** (WASAPI logs
     "No device ID set"; CoreAudio does not — Q-4).
  1. Ignore mode (S-065-R24a, §2) — **no log** (Q-1).
  1. `AudioQueueNewOutput(&desc, buffer_audio, monitor, NULL, NULL, 0)` → fail: `AudioStreamBasicDescription` (the `success` call-argument — keep the exact text, Q-8).
  1. If `uid != "default"`: `CFStringCreateWithBytes(uid, UTF8)` →
     `AudioQueueSetProperty(queue, kAudioQueueProperty_CurrentDevice, &cf_uid, sizeof(cf_uid))` → CFRelease
     (fail: `set current device`). ("default" uses the system default output implicitly.)
  1. `AudioQueueSetParameter(queue, kAudioQueueParam_Volume, 1.0)` (fail: `set volume`). (The source
     volume is applied in software at playback — R26.)
  1. Three `AudioQueueAllocateBuffer(queue, buffer_size)` (fail: `allocation of buffer`); push all three
     into `empty_buffers`.
  1. `pthread_mutex_init` (fail: `Failed to init mutex`).
  1. Resampler: `from = (rate, speakers, FLOAT_PLANAR)`, `to = (rate, speakers, FLOAT)` — **same rate
     and layout**, planar→packed only (fail: `Failed to create resampler`).
  1. `AudioQueueStart(queue)` (fail: `start`).
  1. `active = true`.

### 5.3 Playback, buffer completion, pause

- **S-065-R25** `on_audio_pause` (audio-pause callback, S-040): lock the mutex; `deque_free(new_data)`;
  unlock. (A pause discards queued monitor audio; the queue keeps draining its already-enqueued buffers.)
- **S-065-R26** `on_audio_playback` (muted unused): if `!active` return; if `activate_refs == 0` return.
  Resample (planar → packed float, `resample_frames`, `ts_offset` ignored); failure → return (no log).
  `bytes = 4 * channels * resample_frames`. If `!close_float(user_volume, 1.0f, EPSILON)` scale
  `resample_data[0]` in place (no clipping). Lock the mutex; push `bytes` into `new_data`; if
  `new_data.size >= wait_size`: `wait_size = 0`; fill as many empty buffers as possible (R27, break on
  insufficient data); if `paused`: `AudioQueueStart(queue)` and `paused = false`. Unlock.
  Note the initial `wait_size` is 900 ms but the queue starts empty and running at init: the first
  playback with any data fills buffers immediately (`new_data.size >= 0` is always true when `wait_size`
  is 0 — after the first refill `wait_size` stays 0 until a pause, R28).
- **S-065-R27** `fill_buffer(monitor)` (mutex held): if `new_data.size < buffer_size` return false. Pop a
  buffer from `empty_buffers`; pop `buffer_size` bytes from `new_data` into `buf->mAudioData`;
  `mAudioDataByteSize = buffer_size`; `AudioQueueEnqueueBuffer`. Failure: warning `fill_buffer: AudioQueueEnqueueBuffer failed: %d` **and** `fill_buffer: Failed to enqueue buffer` (two lines, the
  `success` macro + the explicit line), then `AudioQueueStop(queue, /*immediate=*/false)` — and the queue
  is never started again except via the unpause path (D-1). Returns true either way.
- **S-065-R28** `buffer_audio` (AudioQueue completion callback, per consumed buffer): lock the mutex;
  push the buffer into `empty_buffers`; fill as many as possible (R27). If `empty_buffers.size == 3 * sizeof(AudioQueueBufferRef)` (all three back, i.e. the queue starved): `paused = true`;
  `wait_size = 3 * buffer_size`; `AudioQueuePause(queue)`. Unlock. The queue therefore pauses on
  underrun and resumes only when 900 ms of new audio has accumulated (R26).

### 5.4 Free, create, reset, destroy

- **S-065-R29** `audio_monitor_free(monitor)`: if `source`: remove **both** callbacks (playback +
  pause), unconditionally (S-065 §2). If `active`: `AudioQueueStop(queue, /*immediate=*/true)`. Free each
  non-NULL buffer (`AudioQueueFreeBuffer`). If `queue`: `AudioQueueDispose(queue, true)`. Destroy the
  resampler (NULL-safe). `deque_free` both deques; `pthread_mutex_destroy`.
- **S-065-R30** `audio_monitor_create(source)`: `bzalloc` the monitor **directly on the heap** (unlike
  win32's local-then-`bmemdup` — the zeroed allocation also serves as the "uninitialized" state for the
  failure path); on `init` failure: R29 + `bfree` + NULL. On success: push into the monitor list under
  the mutex; `init_final` (ignore → nothing; else add **both** callbacks); return.
- **S-065-R31** `audio_monitor_reset(monitor)`: `source = monitor->source`; **R29 on the existing
  monitor; `memset(monitor, 0, …)`; `init(monitor, source)`**; on success `init_final`. **No lock is held
  during free/init** — the reference races the playback callback (D-2). On a failed reset the monitor is
  left zeroed and inert (no queue, no callbacks, `active == false`); `destroy` is safe on it.
- **S-065-R32** `audio_monitor_destroy`: as §2 (R29 + erase + bfree; NULL no-op).

## 6. Reference defects and quirks

- **Q-1 (QUIRK)** Both real backends log **nothing** when a feedback loop is prevented (ignore mode),
  while PulseAudio logs "Prevented feedback-loop in '…'" (S-055 R37). Required: keep (no log).
- **Q-2 (QUIRK)** `free_for_reconnect` calls `client->Stop()` twice (once per COM pointer block).
  `IAudioClient::Stop` on a stopped client is `S_OK`; required: keep the double-stop order or drop the
  second stop with no observable change.
- **Q-3 (QUIRK)** `lowest_audio_offset` and `delay_size` are dead fields in the win32 monitor (never
  written or read). Required: the port MAY delete them.
- **Q-4 (QUIRK)** `!uid || !*uid` (empty-string check) on CoreAudio vs the win32 `!id` (NULL only): on
  macOS an **empty** device id disables monitoring without a log, on Windows it is passed to
  `GetDevice` (which fails: "Failed to get device"). The engine never sets an empty id, but the
  difference is part of the contract. Required: keep both checks as written.
- **Q-5 (QUIRK)** CoreAudio `devices_match` compares device **names** (two different devices sharing a
  name match; a renamed device stops matching its saved id). WASAPI compares ids. Required: keep — the
  feedback-loop check (§2) must produce the same answer as the reference.
- **Q-6 (QUIRK)** `get_desktop_default_id`'s virtual-device list is a hard-coded, case-insensitive
  substring set (`soundflower, wavtap, soundsiphon, ishowu, blackhole, loopback, groundcontrol, vbcable`) matched against the **uid** (not the name). A new virtual device not on the list is treated
  as an "input". Required: keep the list verbatim.
- **Q-7 (QUIRK)** WASAPI `GetBuffer` failure (e.g. not enough free space in the shared buffer) is
  handled as a full reconnect (R11 → device re-init on next playback). Required: keep — the reconnect
  path is the only error recovery the backend has.
- **Q-8 (QUIRK)** The CoreAudio `AudioQueueNewOutput` failure log says `audio_monitor_init: AudioStreamBasicDescription failed: %d` — the `success` macro's `call` argument is the descriptor
  variable name, not a call name. Required: keep the text (vectors compare it).
- **D-1 (DEFECT)** After `fill_buffer` fails and stops the queue (R27), the queue is never restarted
  (the unpause path only starts when `paused`, which stays false): the monitor stalls permanently while
  `new_data` grows without bound (every playback keeps pushing). Required: the port MUST NOT grow
  `new_data` unboundedly after an enqueue failure — either restart the queue or drop new audio (document
  whichever; both are deviations from the literal reference, the growth is not).
- **D-2 (DEFECT)** `audio_monitor_reset` (R31) frees and zeroes the monitor **without holding the
  mutex** while a playback callback can run concurrently on the audio thread: it can lock the
  half-destroyed/zeroed mutex (UB) or push into freed deques. Required: the port MUST synchronize reset
  against the callbacks (e.g. hold the mutex around free+init as the win32 reset does, or gate callbacks
  on a refcounted/atomic "in use" flag); the observable contract is: after `reset` returns, the monitor
  is either fully re-initialised (callbacks attached) or inert, and no callback runs on a freed monitor.
- **Q-9 (QUIRK)** The win32 `create` `bmemdup`s an initialized `SRWLOCK` (copying a lock object is
  undefined in the reference; it works because the lock is uncontended and zero-filled after
  `InitializeSRWLock`). Required: the port re-initializes the lock in the copy (observable behaviour
  unchanged).
- **Q-10 (QUIRK)** WASAPI step 6 (R08) casts `GetMixFormat`'s result to `WAVEFORMATEXTENSIBLE` to read
  `dwChannelMask`; for a plain `WAVEFORMATEX` (18 B, e.g. some `WAVE_FORMAT_PCM` endpoints) that reads
  past the allocation (latent OOB read). In practice `GetMixFormat` returns extensible formats. Required:
  read the mask only when `wFormatTag == WAVE_FORMAT_EXTENSIBLE`, else fall back to the
  channels-only conversion (R09 default) — a documented deviation that cannot change extensible-format
  behaviour.

## 7. Concurrency

- win32: one `SRWLOCK` per monitor, held exclusively by `on_audio_playback` and `reset`. The audio thread
  is the only playback caller; `create`/`destroy` run on the caller thread (destroy races with playback
  the same way in all three backends — the engine serializes monitor lifetime against the audio thread
  through source deactivation, S-040).
- osx: one `pthread_mutex` per monitor guarding `empty_buffers`, `new_data`, `paused`, `wait_size`; held
  by playback, the AudioQueue completion callback (`buffer_audio`) and the pause callback. The queue
  itself runs on an AudioToolbox thread; `buffer_audio` may interleave with playback arbitrarily — the
  mutex is the only ordering.
- null: none.

## 8. Conformance coverage

| Rule(s)                                                                                                                                                 | Script                                                                                                                                                                                     |
| ------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| R01–R32                                                                                                                                                 | none yet — the backends are platform-hardware-bound (Windows WASAPI render, macOS AudioQueue); P2-15.3 Done-when = "plays a tone" on real hardware, P2-15.4 = "compile and play on macOS". |
| R06, R09, R10a, R22, R23 (the pure logic: `devices_match` resolution rules, layout conversion, the delay-buffer state machine, the virtual-device list) | candidates for future unit tests against fakes (`IMMDevice*` / `AudioObject*` stubs); not scheduled — record if a Phase 2 WP wants them.                                                   |

## 9. Open questions

1. WASAPI `GetBufferSize` result is unused (R08.7) — keep the call (it validates the device state) but
   drop the variable.
1. `KSAUDIO_SPEAKER_SURROUND_AVUTIL` (wasapi-output.h) is defined but unused; drop it in the port.
1. The osx backend has no `last_recv_time`-style staleness cut (win32 R10a drops stale audio after 1 s of
   silence; osx simply pauses via the underrun path). Not a defect to fix — different mechanisms, same
   goal.
1. Both backends' `devices_match` resolve `"default"` on **every** call (no caching). If Phase 2 ports
   want a cache, it must be invalidated on default-endpoint change events (which the 33.0.1 backend does
   not receive here) — out of scope for this spec.
