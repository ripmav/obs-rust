# S-066 `win-wasapi` plugin: device enumeration, capture, process loopback

|              |                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| ------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Status       | Draft (E21S3, 2026-11-28) — completes the [SRC] halves of S-051 §5.G / §13.4 for the port                                                                                                                                                                                                                                                                                                                                                                                                     |
| Spec version | initial                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| Reference    | OBS Studio 33.0.1: `plugins/win-wasapi/win-wasapi.cpp` (1648), `enum-wasapi.cpp` (97) + `.hpp` (41), `wasapi-notify.cpp` (109) + `.hpp` (31), `plugin-main.cpp` (76), `CMakeLists.txt`                                                                                                                                                                                                                                                                                                        |
| Target crate | `crates/obs-modules/win-wasapi` (P5-30.7)                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| Depends on   | S-051 §5.G (R80–R89: source types, update/restart decisions, default-device tracking, layout maps, properties) and §13.4 (R145–R148: object layout, notify, enum, module load — pinned there, cited here, not re-specified), S-051 §5.A (window strings `ms_build_window_strings`, `ms_find_window`, window property helpers), S-013-R07 (`get_audio_channels`), S-024 (`util_mul_div64`), S-040 (source flags, signals, procs, activate/deactivate, `obs_source_output_audio`, weak sources) |
| Conformance  | `test/conformance/scripts/wincapture/wasapi_{defaults,update,default_device,layout}.script` (S-051, tag M/R) — unchanged; the new rules are thread/COM runtime behaviour with no vectors (same class as S-051's [SRC] rules)                                                                                                                                                                                                                                                                  |

## 1. Scope

The complete `win-wasapi` module: the three WASAPI audio sources (input, device output, process
output) — device enumeration, client/capture initialisation, the capture loop (RTWQ and
thread-based), reconnect, default-device notification, process loopback via
`ActivateAudioInterfaceAsync`, rerouting, properties, and module lifecycle.

Where S-051 already pins a rule (R80–R89, R145–R148), this spec cites it and only adds the details S-051
left open. Rule ids here are `S-066-Rxx`; S-051 ids are cited as `S-051-Rxx`.

Out of scope: the window-capture/hook/vqueue machinery (S-051 proper), the audio-mixing engine the audio
feeds into (S-044), the monitoring backends (S-065).

## 2. Module and source registration

- **S-066-R01** (S-051-R148 + details) `obs_module_load`: `process_filter_supported = Windows build >= 10.0.19041.0` (MS documents 20348; the reference deliberately registers earlier — keep). Register
  input + device output always, process output iff supported. Then create the global `WASAPINotify`
  (S-051-R146) and add the default-device-changed callback: read the current monitoring device
  (`obs_get_audio_monitoring_device(nullptr, &id)`); act only when `id` is exactly `"default"` (NULL or
  other → ignore) **and** `flow == eRender`; then queue an `OBS_TASK_UI` task running
  `obs_reset_audio_monitoring()`. Unload: delete the notify object. `obs_module_description` =
  "Windows WASAPI audio input/output sources"; locale en-US.
- **S-066-R02** (S-051-R80 + details) Source info (all three): `type = OBS_SOURCE_TYPE_INPUT`,
  `update`/`activate`/`deactivate`/`destroy` per §6, `icon_type` = `OBS_ICON_TYPE_AUDIO_INPUT` /
  `OBS_ICON_TYPE_AUDIO_OUTPUT` / `OBS_ICON_TYPE_PROCESS_AUDIO_OUTPUT`; `get_name` = module text
  `AudioInput` / `AudioOutput` / `ApplicationAudioCapture`. Flags: input `AUDIO | DO_NOT_DUPLICATE`;
  device output and process output add `DO_NOT_SELF_MONITOR`.
- **S-066-R03** (S-051-R89 + details) Properties:
  - input / device output: `device_id` string list titled by module text "Device" — the active
    endpoints (S-051-R147: `input ? eCapture : eRender`, `DEVICE_STATE_ACTIVE`) **with a leading
    `"default"` entry (label module text "Default") iff at least one endpoint was enumerated** (a
    COM failure yields an empty list and no "Default" entry); then one entry per device
    (`name` = friendly name via `GetDeviceName`, `id` = endpoint id). Then `use_device_timing` bool
    (module text "UseDeviceTiming"). `get_properties` re-enumerates on every call.
  - process output: `window` string list (S-051-R23 via `ms_fill_window_list(INCLUDE_MINIMIZED, nullptr)`) with modified callback → `OnWindowChanged(settings)` (S-051-R82's restart rule, no
    settings log — R08) **then** `ms_check_window_property_setting(props, p, settings, "window", 0)`;
    `priority` int list (module texts `Priority.Title` = `WINDOW_PRIORITY_TITLE`, `Priority.Class` =
    `WINDOW_PRIORITY_CLASS`, `Priority.Exe` = `WINDOW_PRIORITY_EXE`). The properties object carries
    the source pointer as param (`obs_properties_set_param`).
  - `UpdateWASAPIMethod` → `source->Update(settings)` (same as the source update — S-051-R82), but it
    is **dead code in 33.0.1**: defined (win-wasapi.cpp:1504) and never attached to any property — the
    only `obs_property_set_modified_callback` in the plugin is `wasapi_window_changed` on the
    process-window list property, so a device-list edit triggers no immediate `Update` (the source
    next sees it through the normal `Update`/activate path). Port: do not attach it.

## 3. Enumeration (`enum-wasapi.cpp`)

- **S-066-R04** (S-051-R147 + details) `GetDeviceName(device)`: `OpenPropertyStore(STGM_READ)`;
  `GetValue(PKEY_Device_FriendlyName)`; the name is used only when both succeed **and**
  `pwszVal != NULL && *pwszVal != 0`; it is converted with `os_wcs_to_utf8` (exact length + 1). Any
  failure/empty: empty string, no log.
- **S-066-R05** (S-051-R147 + details) `GetWASAPIAudioDevices(devices, input)`: clears `devices`
  first. `CoCreateInstance(MMDeviceEnumerator)` ("Failed to create enumerator"),
  `EnumAudioEndpoints(input ? eCapture : eRender, DEVICE_STATE_ACTIVE)` ("Failed to enumerate
  devices"), `GetCount` ("Failed to get device count") — any `FAILED` throws `HRError`. Per index:
  `Item` failure → skip the index; `GetId` failure **or empty id** → skip the index; else
  `name = GetDeviceName(device)`, `id` = UTF-8 of the wide id, push. The catch-all around the whole
  enumeration logs **warning** `[GetWASAPIAudioDevices] %s: %lX` and returns the (empty or
  partial) list.

## 4. Construction, RTWQ, lifecycle

- **S-066-R06** (S-051-R145 + details) Constructor, in order: `LoadLibrary(L"Mmdevapi")` +
  `GetProcAddress` for `ActivateAudioInterfaceAsync` (NULL if absent — only process output needs it,
  and it fails at init then, R09); `UpdateSettings(BuildUpdateParams(settings))` (R07) + `LogSettings`
  (R08); create the seven events: `idleSignal` (manual-reset), `stopSignal` (manual),
  `receiveSignal` (auto), `restartSignal` (manual), `reconnectExitSignal` (manual), `exitSignal`
  (manual), `initSignal` (auto), plus `reconnectSignal` (auto) — each creation failure **throws**
  the named string (create fails, R19); `CoCreateInstance(MMDeviceEnumerator)` (throw `Failed to create enumerator`); RTWQ: `rtwq_supported = (GetModuleHandle("RTWorkQ.dll") != NULL) && Windows build >= 10.0.15063.0` (the reference comment: RTWQ is Win 8.1+ but "silently fails to
  capture Desktop Audio" on some systems, hence the 15063 gate) — if supported, resolve the five
  `Rtwq*` functions, create the three async results (`startCapture`, `sampleReady`, `restart`),
  `RtwqLockSharedWorkQueue(L"Capture", 0, &taskId, &id)` and set the queue id on all three callbacks;
  any failure logs **error** `RTWQ setup failed: %s (0x%08X)` and falls back to `rtwq_supported = false`; if not supported: `CreateThread(CaptureThread)` (failure throws `Failed to create capture thread`); register the default-device-changed callback (S-051-R146, per-source
  `SetDefaultDevice` R10); `Start()` (R12).
- **S-066-R07** (S-051-R81 + details) `BuildUpdateParams`: `device_id` = setting `device_id`;
  `use_device_timing` = setting; `is_default = _strcmpi(device_id, "default") == 0` (case-insensitive
  — S-051-Q-8); `priority` = setting `priority` as int; window strings only for non-input sources via
  `ms_build_window_strings(window setting)` (S-051-R20; missing parts stay empty).
- **S-066-R08** `LogSettings` (**info**, on construction and on every `Update` — not on
  `OnWindowChanged`):
  - process output: `[win-wasapi: '<name>'] update settings:` newline-tab `executable: <exe>` newline-tab `title: <title>` newline-tab `class: <class>` newline-tab `priority: <int>`.
  - otherwise: `[win-wasapi: '<name>'] update settings:` newline-tab `device id: <id>` newline-tab `use device timing: <0|1>`.
    (S-051-R82's "log line `update settings` per type" is this text.)
- **S-066-R09** (S-051-R82 + details) `Update(settings)`: `BuildUpdateParams`; restart iff
  (S-051-R82): process output — `priority`, `window_class`, `title` or `executable` differs; else —
  `device_id` differs **byte-exactly**. Then `UpdateSettings` (stores all params; **before**
  storing, a device-output source whose `device_id` changed raises
  `obs_source_audio_output_capture_device_changed(source, new_id)` — S-051-R82's "additionally
  raises"); `LogSettings`; if restart: `SetEvent(restartSignal)` (manual-reset in both modes — R06; the
  consumer explicitly `ResetEvent`s it: RTWQ's `OnSampleReady` (R15), thread mode's `restartSignal`
  branch (R14)).
  `OnWindowChanged` = `Update` minus `LogSettings`.
- **S-066-R10** (S-051-R83 + details) `SetDefaultDevice(flow, role, id)`: no-op unless
  `isDefaultDevice` (atomic) and `flow/role` are the expected pair (input: `eCapture`/
  `eCommunications`; else `eRender`/`eConsole`). Non-null `id`: same as tracked `default_id` (wide)
  → no-op; else store, **info** `WASAPI: Default input device changed` / `WASAPI: Default output device changed`. Null `id`: no-op unless something was tracked, then clear. Then
  `SetEvent(restartSignal)`. (S-051-R83's "tracked id not seeded at construction" holds: the first
  matching notification after creation always restarts.)
- **S-066-R11** `Activate` / `Deactivate` (engine callbacks, S-040): `Activate`: if no reconnect
  thread, `ResetEvent(reconnectExitSignal)` and create `ReconnectThread` (R13). `Deactivate`: if a
  thread exists: `SetEvent(reconnectExitSignal)`, join, clear. The thread exists only while the
  source is active **and** has failed at least once (it is created by `Activate` at any time, but
  does nothing until a `reconnectSignal`, R13).
- **S-066-R12** `Start()`: RTWQ → `rtwq_put_work_item(queue, 0, startCaptureAsyncResult)`; thread
  mode → `SetEvent(initSignal)`. Called by the constructor and by the reconnect thread (R13).
- **S-066-R13** `ReconnectThread` (name "win-wasapi: reconnect thread"): loop until
  `reconnectExitSignal`: wait on `{reconnectExitSignal, reconnectSignal}`; on the reconnect signal,
  if `reconnectDuration > 0` wait up to that duration on `{reconnectExitSignal, stopSignal}`
  (interrupting the delay), then `Start()`.
- **S-066-R14** `CaptureThread` (name "win-wasapi: capture thread"), thread mode only:
  `CoInitializeEx(0, COINIT_MULTITHREADED)` (failure: **error** `[WASAPISource::CaptureThread] CoInitializeEx failed: 0x%08X`, the thread continues anyway); `AvSetMmThreadCharacteristics(L"Audio", &unused)` (+ revert at exit). Two wait states: **inactive** waits on `{exitSignal, stopSignal, initSignal}` (timeout `INFINITE`); **active** waits on `{exitSignal, stopSignal, receiveSignal, restartSignal}` (timeout **10 ms** iff `sourceType != Input` — "Windows 7 does not seem to wake up
  for LOOPBACK", else `INFINITE`). Per wake (the inner `do…while(!stop)` loop):
  - `exitSignal` → exit, stop, idle.
  - `stopSignal` → stop, idle.
  - `initSignal` (inactive only): `TryInitialize` (R16): success → switch to active state; failure →
    if `reconnectDuration == 0` **info** `WASAPI: Device '<device_id>' failed to start (source: <name>)`; stop, reconnect, `reconnectDuration = 3000`.
  - `receiveSignal` or `WAIT_TIMEOUT` (active): `stop = !ProcessCaptureData()` (R17); on stop: **info**
    `Device '<device_name>' invalidated.  Retrying (source: <name>)` (two spaces after "invalidated"),
    process output + `hooked` → `hooked = false` + emit `unhooked` (R20); stop, reconnect,
    `reconnectDuration = 3000`.
  - `restartSignal` (active): stop, reconnect, `reconnectDuration = 0`, `ResetEvent(restartSignal)`.
    After the inner loop (each iteration ends here): back to inactive state; if a client exists:
    `client->Stop()`, clear capture and client; then if `idle`: `SetEvent(idleSignal)`; else if
    `reconnect`: the invalidated/unhooked log+signal of the active branch (for the `restartSignal`
    path this fires with `reconnectDuration == 0`), `SetEvent(reconnectSignal)`.
    At thread exit: revert AVRT, `CoUninitialize` iff it was initialised.
- **S-066-R15** RTWQ callbacks (queue "Capture", shared): `OnStartCapture`: if `stopSignal` is set:
  `SetEvent(idleSignal)`. Else `TryInitialize`: success does nothing (the capture loop is re-armed by
  `OnSampleReady`'s requeue); failure: if `reconnectDuration == 0` the "failed to start" info log
  (R14 text, with `device_id`), `reconnectDuration = 3000`, `SetEvent(reconnectSignal)`.
  `OnSampleReady`: first `ProcessCaptureData` (R17) — on failure: stop, reconnect, duration 3000.
  Then if `restartSignal` set: stop, reconnect, duration 0, `ResetEvent(restartSignal)` + re-queue
  `restartAsyncResult` on `restartSignal`. Then if `stopSignal` set: stop, no reconnect. If still not
  stopped: re-queue `sampleReadyAsyncResult` on `receiveSignal` (failure: **error** `Could not requeue sample receive work`, stop, reconnect, 3000). If stopped: `client->Stop()`, clear capture/client;
  reconnect → the invalidated log + `unhooked` + `SetEvent(reconnectSignal)`; else
  `SetEvent(idleSignal)`. `OnRestart`: `SetEvent(receiveSignal)` (wakes the pending
  `OnSampleReady`, which sees `restartSignal`).
- **S-066-R16** `TryInitialize()`: `Initialize()` (R18) in a try/catch; on `HRError` or `const char*`
  failure log **warning** `[WASAPISource::TryInitialize]:[<device_name or device_id if empty>] <msg>: %lX` (HRError) / `…<msg>` (string) **only if this is the first failure of the current attempt
  sequence** (`previouslyFailed` latch: warnings repeat only after a success). `previouslyFailed = !success`.
- **S-066-R17** `ProcessCaptureData()` — the capture loop, per invocation:
  - First, process output only: if `!IsWindow(hwnd)`: **warning**
    `[WASAPISource::ProcessCaptureData] window disappeared`, return false (→ reconnect, R14/R15).
  - Loop: `GetNextPacketSize(&n)` — `FAILED`: unless `AUDCLNT_E_DEVICE_INVALIDATED` (silent),
    **warning** `…capture->GetNextPacketSize failed: %lX`; return false. `n == 0` → break (idle,
    return true).
  - `GetBuffer(&buffer, &frames, &flags, &pos, &ts)` — `FAILED`: unless `AUDCLNT_E_DEVICE_INVALIDATED`
    (silent), **warning** `…capture->GetBuffer failed: %lX`; return false.
  - `flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR`: **warning** `…Timestamp error!` **once per source
    lifetime** (`sawBadTimestamp` latch).
  - `flags & AUDCLNT_BUFFERFLAGS_SILENT`: `buffer` is replaced by a process-wide-per-source `silence`
    byte vector, grown to `get_audio_channels(speakers) * frames * 4` (Q-3).
  - Build `obs_source_audio`: `data[0] = buffer`, `frames`, `speakers`/`samples_per_sec`/`format` from
    init (R18), timestamp: process output `ts * 100` (device 100-ns → ns); device sources
    `useDeviceTiming ? ts * 100 : os_gettime_ns() - util_mul_div64(frames, 1e9, sampleRate)` (the
    system-clock fallback backs the timestamp up by the block duration).
  - Delivery: if a `reroute_target` weak reference is set: resolve it; if alive
    `obs_source_output_audio(target, …)` (+ release); if **dead the audio is dropped** (Q-4). Else
    `obs_source_output_audio(source, …)`.
  - `ReleaseBuffer(frames)`.
  - Returns true when the loop ended at `n == 0`.
- **S-066-R18** `Initialize()` — (re)initialise device + client + capture (all failures throw; the
  caught strings are normative, R16):
  1. Process output: `device_name = "[VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK]"`;
     `hwnd = ms_find_window(INCLUDE_MINIMIZED, priority, class, title, exe)` (S-051-R22); none →
     throw `Failed to find window`; `GetWindowThreadProcessId(hwnd, &pid)` returns 0 → `hwnd = NULL`,
     throw `Failed to get process id of window`; `process_id = pid`. (S-051-R84.)
  1. Else: `InitDevice` (R18a); `device_name = GetDeviceName(device)` (R04).
  1. `ResetEvent(receiveSignal)`.
  1. `InitClient` (R18b) → client + `speakers`/`format`/`sampleRate` out-params.
  1. Device output only: `ClearBuffer(device)` (R18c).
  1. `InitCapture(client, receiveSignal)` (R18d).
  1. Move client/capture into the source fields.
  1. RTWQ: `RtwqPutWaitingWorkItem(receiveSignal, 0, sampleReadyAsyncResult)` then
     `(restartSignal, 0, restartAsyncResult)` — failure clears client/capture, throw `RtwqPutWaitingWorkItem failed`.
  1. **Info** `WASAPI: Device '<device_name>' [%u Hz] initialized (source: <name>)`.
  1. Process output, first success (`hooked` was false): `hooked = true`; emit signal
     `hooked` with `source`, `title`/`class`/`executable` freshly read from `hwnd`
     (`ms_get_window_title/class/exe`) (S-051-R88).
- **S-066-R18a** `InitDevice(enumerator, is_default, type, device_id)`: default →
  `GetDefaultAudioEndpoint(input ? eCapture : eRender, input ? eCommunications : eConsole)` (throw
  `Failed GetDefaultAudioEndpoint` — the missing "to" is in the reference, keep). Else UTF-8 → wide
  (`os_utf8_to_wcs_ptr`, allocation failure throws `Failed to widen device id string`),
  `GetDevice(w_id)` (throw `Failed to enumerate device`). (S-051-R84.)
- **S-066-R18b** `InitClient(device, type, process_id, activate_fn, &speakers, &format, &rate)`:
  - Process output: `activate_fn` must be non-NULL (throw `ActivateAudioInterfaceAsync is not available`). Synthesised format from the OBS audio output info (S-051-R85): `WAVE_FORMAT_EXTENSIBLE`,
    `nChannels = get_audio_channels(oai.speakers)`, `nSamplesPerSec = oai.samples_per_sec`,
    `wBitsPerSample = 32`, `nBlockAlign = channels * 4`, `nAvgBytesPerSec = rate * blockAlign`,
    `cbSize = 22`, `wValidBitsPerSample = 32`, `dwChannelMask = GetSpeakerChannelMask(oai.speakers)`
    (S-051-R87), `SubFormat = KSDATAFORMAT_SUBTYPE_IEEE_FLOAT`.
    `AUDIOCLIENT_ACTIVATION_PARAMS { ActivationType = PROCESS_LOOPBACK, ProcessLoopbackParams.TargetProcessId = process_id, ProcessLoopbackMode = PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE }` as a `VT_BLOB`
    PROPVARIANT; `ActivateAudioInterfaceAsync("[VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK]", IID_IAudioClient, params, handler)` (throw `Failed to get activate audio client`); the handler
    (a WRL classic-COM `IActivateAudioInterfaceCompletionHandler` holding an auto-reset event)
    signals on `ActivateCompleted` (result = inner `hr_activate` when the outer call succeeded, else
    the outer `hr`); `GetActivateResult` waits `INFINITE` (throw `Async activation failed`).
    `pFormat` = the synthesised format.
  - Device sources: `device->Activate(IID_IAudioClient)` (throw `Failed to activate client context`); `GetMixFormat` (throw `Failed to get mix format`); `pFormat` = the mix format.
  - `InitFormat` (R18e) fills speakers/format/rate.
  - `client->Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 5 * 10^7 /*5 s, 100-ns units*/, 0, pFormat, NULL)` where `flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | (AUDCLNT_STREAMFLAGS_LOOPBACK iff type != Input)` (throw `Failed to initialize audio client`). (S-051-R85.)
- **S-066-R18c** `ClearBuffer(device)` (device output only, S-051-R85's "plays one buffer of
  silence"): a **second, separate** `IAudioClient` on the same device: `Activate` (throw `Failed to activate client context`), `GetMixFormat` (throw `Failed to get mix format`),
  `Initialize(SHARED, 0, 5 * 10^7, mix format)` (throw `Failed to initialize audio client`),
  `GetBufferSize(&frames)` (throw `Failed to get buffer size`), `GetService(IAudioRenderClient)`
  (throw `Failed to get render client`), `GetBuffer(frames, &buffer)` (throw `Failed to get buffer`), `memset(buffer, 0, frames * nBlockAlign)`, `ReleaseBuffer(frames, 0)`. Purpose per the
  reference comment: prevent loopback from stalling (and timestamps glitching) during silence.
- **S-066-R18d** `InitCapture(client, receiveSignal)`: `GetService(IAudioCaptureClient)` (throw
  `Failed to create capture context`), `SetEventHandle(receiveSignal)` (throw `Failed to set event handle`), `client->Start()` (throw `Failed to start capture client`).
- **S-066-R18e** `InitFormat(wfex, &speakers, &format, &rate)` (S-051-R86): `layout = dwChannelMask` only when `wFormatTag == WAVE_FORMAT_EXTENSIBLE` else 0; `speakers = ConvertSpeakerLayout(layout, nChannels)` (S-051-R86's table; `OBS_KSAUDIO_SPEAKER_4POINT1 = KSAUDIO_SPEAKER_SURROUND | SPEAKER_LOW_FREQUENCY`); `format = AUDIO_FORMAT_FLOAT` always;
  `rate = nSamplesPerSec`.
- **S-066-R19** `Create*` (per source type): `new WASAPISource(…)` — **any** thrown `const char*`
  (event creation, enumerator, thread, RTWQ-throwing path) is caught, logged **error**
  `[CreateWASAPISource] <msg>`, and create returns NULL (source creation fails). Process output
  additionally registers the signals `void unhooked(ptr source)` and `void hooked(ptr source, string title, string class, string executable)`, and the procs `void get_hooked(out bool hooked, out string title, out string class, out string executable)` and `void reroute_audio(in ptr target)`.
  `get_hooked`: if `hooked && hwnd`: `hooked = true` + title/class/executable read from `hwnd`; else
  `hooked = false` + three empty strings. `reroute_audio`: `SetRerouteTarget(target)` — releases the
  previous weak reference and stores a weak reference to `target` (NULL clears it; the reference is
  taken via `obs_source_get_weak_source`).
- **S-066-R20** `unhooked` signal (process output): emitted with `source` only, whenever a
  capture failure tears down a hooked source (R14/R15 reconnect paths), after `hooked = false`.
- **S-066-R21** `Stop()` (called by the destructor and by engine deactivation-of-death paths):
  `SetEvent(stopSignal)`; **info** `WASAPI: Device '<device_name>' Terminated`; RTWQ:
  `SetEvent(receiveSignal)` (wake the pending `OnSampleReady`). Then wait for quiescence: with a
  reconnect thread — `idleSignal`; without — `WaitForMultipleObjects({reconnectSignal, idleSignal})`.
  Then `SetEvent(exitSignal)`; reconnect thread: `SetEvent(reconnectExitSignal)` + join. RTWQ:
  `rtwq_unlock_work_queue(sampleReady queue)`; thread mode: join the capture thread. Finally release
  the `reroute_target` weak reference.
- **S-066-R22** Destructor: remove the default-device callback; device output only:
  `obs_source_audio_output_capture_device_changed(source, NULL)` ("If the device is also used for
  monitoring, a cleanup is needed"); `Stop()`.

## 5. Defaults and settings

- **S-066-R23** (S-051-R80 + details) `get_defaults`: input — `device_id = "default"`,
  `use_device_timing = false`; device output — `device_id = "default"`, `use_device_timing = true`;
  process output — **no defaults at all** (missing `window`/`priority` are empty/0). Setting keys:
  `device_id`, `use_device_timing`, `window`, `priority`.

## 6. Quirks, defects, and required behaviour

- **Q-1 (QUIRK)** The reconnect "failed to start" / invalidation logs use `device_id` while
  inactive and `device_name` once a device was ever initialised (they can differ; both can be empty
  early on). Keep the per-state choice.
- **Q-2 (QUIRK)** `TryInitialize`'s warning is printed once per failure *sequence* (the
  `previouslyFailed` latch resets on success) — repeated reconnect failures are silent after the
  first. Keep (log spam control is the point).
- **Q-3 (QUIRK)** The SILENT-flag silence buffer is sized with `get_audio_channels(speakers)`, which
  is **0** for the invalid layout number 7 (S-051-Q-1) — the buffer then stays empty and an empty
  (possibly NULL) pointer with `frames > 0` is delivered. Keep the sizing; the port MAY guard the
  zero-channel case with a log (recorded deviation).
- **Q-4 (QUIRK)** With a stale (dead) `reroute_target` weak reference the audio is **dropped
  silently** (the fallback to the own source happens only when no reroute target is set at all).
  Keep.
- **Q-5 (QUIRK)** The `"default"` property-list entry exists only when ≥ 1 active endpoint is
  enumerated (R03) — a machine with no audio devices gets a device list without a "Default" option.
  Keep.
- **Q-6 (QUIRK)** `ClearBuffer` initialises a second client with **no** `LOOPBACK`/`EVENTCALLBACK`
  flags and a 5 s buffer, plays exactly one silent buffer, and is never used again (the client is
  released when the function returns). Keep (it is the silence-stall workaround, S-051-R85).
- **Q-7 (QUIRK)** The RTWQ gate is `10.0.15063` while the process-loopback registration gate is
  `10.0.19041` (S-051-Q6) — on 15063–19040 builds device sources use RTWQ but process output is not
  registered. Keep both gates.
- **Q-8 (QUIRK)** `Stop()` without a reconnect thread waits on `{reconnectSignal, idleSignal}` —
  `reconnectSignal` is only set by the capture thread when it is *still running*; a source whose
  capture thread already exited before `Stop` relies on `idleSignal`. In practice the thread exits
  only via `exitSignal` (set inside `Stop`), so the wait is safe; keep the two-handle wait.
- **D-1 (DEFECT)** In RTWQ mode a pending `OnSampleReady`/`OnStartCapture` work item references the
  `WASAPISource` by raw pointer; `Stop()` drains them (R21's `receiveSignal` + `idleSignal` wait), but
  a work item enqueued *after* the drain (e.g. by `RtwqPutWaitingWorkItem` inside the same
  `OnSampleReady` restart path racing `Stop`) can run on a freed object. The reference's ordering
  (stopSignal set first, callbacks check it before touching `client`) makes the race narrow but real.
  Required: the port keeps the same observable contract (no audio after `Stop` returns, no crash
  under normal deactivation) and MAY use a `WeakRef`/RCU for the callback target (recorded
  deviation, no vector).
- **D-2 (DEFECT)** `CaptureThread` continues after a `CoInitializeEx` failure (logged, R14) —
  COM calls then fail with `CO_E_NOTINITIALIZED` and the source sits in the reconnect loop. Required:
  the port MAY abort init on COM failure (recorded deviation); the log line is kept either way.
- **Q-9 (QUIRK)** `OnWindowChanged` (property callback) re-applies settings **without** logging
  (R09) — the "update settings" log appears only for construction + `Update`. Keep.
- **Q-10 (QUIRK)** The `hooked` signal's title/class/executable are read **at init time**; a window
  renamed afterwards does not re-emit `hooked` (the `get_hooked` proc, in contrast, re-reads on
  every call). Keep.

## 7. Concurrency

- One capture thread per source (thread mode) or one shared RTWQ queue "Capture" per process
  (RTWQ mode, all sources' start/sample/restart callbacks on it). `Update`/`OnWindowChanged` run on
  the UI thread and only mutate fields + edge-trigger `restartSignal` (S-051 §7: the field races are
  benign because restart is edge-triggered; the `useDeviceTiming`/`isDefaultDevice`/`sawBadTimestamp`
  atomics are read by the capture side). Default-device notifications arrive on the COM notification
  thread and set `restartSignal` without a lock (S-051 §7 names the `default_id` race; R10 keeps the
  reference behaviour — the port MAY lock it).
- `Stop()` is the single synchronisation point: after it returns, no callback or thread touches the
  object (D-1's narrow race excepted).

## 8. Conformance coverage

| Rule(s)                                             | Script (in `test/conformance/scripts/wincapture/`)                                                                                                            |
| --------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| R02, R03, R07, R08, R09 (update/restart + log), R23 | `wasapi_defaults`, `wasapi_update` (S-051, tag M)                                                                                                             |
| R10                                                 | `wasapi_default_device` (S-051, tag M)                                                                                                                        |
| R18e                                                | `wasapi_layout` (S-051, tag M)                                                                                                                                |
| R01, R04–R06, R11–R19, R21–R22                      | none — thread/COM runtime behaviour (the same [SRC] class as S-051-R145–R148); verified by P5-30.3/.4/.5 smoke on Windows (hotplug, levels, one-app loopback) |

P5-30.6 (latency): the measurement knob is `use_device_timing` (R17 timestamps) — compare
`ts * 100` vs the backed-up system clock between C and Rust builds.

## 9. Open questions

1. RTWQ's `RtwqLockSharedWorkQueue(L"Capture", 0, …)` base priority 0 — keep the exact usage class
   string and priority (they affect scheduling class selection on Windows).
1. The reference never calls `GetMixFormat` on the process-loopback client (the synthesised format
   *is* the client format). If a future Windows build changes process-loopback's actual format,
   S-051-R85's contract still stands: the source format is the synthesised one.
1. `GetWASAPIAudioDevices` partial lists (a per-device `Item` failure mid-enumeration) keep the
   earlier devices — preserve that (R05).
