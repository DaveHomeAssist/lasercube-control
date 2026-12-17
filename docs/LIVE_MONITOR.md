# Live monitor

The Live monitor shows what the LaserCube is doing right now, so the operator
can watch the cube instead of answering step-by-step prompts.

- **UI:** the "Live" strip under the status bar of the operator console. It polls
  `GET /api/live` every 500 ms.
- **API:** `GET /api/live` returns the telemetry below. The same object is in
  `GET /api/state` under `live`. Both GETs use the same Host checks as every other GET.
- **Console:** about once a second while streaming, one `LIVE ...` line goes to
  stdout and to the log (stderr). The existing `USB LISTEN` log line is unchanged.

```
LIVE usb=on out=ON rate=25000 ring=412/768 drain=yes sps=25010 lit=72% rgb=(76,0,0) | Sending light, cube consuming — ...
```

## What USB can and cannot tell us

The USB protocol reports the output flag (`CMD_GET_OUTPUT` 0x81), DAC rate,
ring-buffer capacity and free space, DAC value range and firmware.

**The key switch, interlock and E-stop are hardware-only. They are not reported
over USB, so the software cannot read them.** If the verdict says the cube is
consuming lit samples and there is still no beam, check those by hand.

All reads are read-only. While streaming, the backend reads the cube's status
back about every 400 ms. A failed read-back only records `last_usb_error`; it
never changes output, disarms or disconnects. While nothing is streaming
(DISARMED, or ARMED before LASER ON) the session sends no samples. While
DISARMED the keep-alive below reads the same status every 2 s, and the output
flag shown is the latest of those reads (or the safety check's on connect or
disarm).

**Keep-alive (T155).** Windows selectively suspends an idle USB device after
its idle timeout (5 s by default), the top cause of Gen 1 drops in the T153
field checklist (`docs/research/gen1-usb-drops-field-checklist-d3.md`). So
while a USB session is open, output is DISARMED and nothing has used the link
for 2 s (`usb_output::USB_KEEPALIVE_INTERVAL`), a separate `usb-keepalive`
thread reads the cube's status once (the same read-only status read as above:
`0x81` `GET_OUTPUT` and the other GETs of `refresh_device_info`). No read
starts while ARMED or LASER ON (while streaming the writes keep the cube
awake), or while the session has the cube's output enabled, so a keep-alive
read is never in flight when a disarm's `SET_OUTPUT(0)` needs the link and a
BLACKOUT is never delayed by one. A read already in flight when the state
leaves DISARMED finishes; reads resume within about 0.1 s of DISARMED once
the link has been idle for 2 s. The keep-alive ends on disconnect or on any
USB fault. It never sends `SET_OUTPUT`, samples or any other command, never
changes output or safety state, and never waits for the session: it only
tries the link's lock, and skips if a transfer is in flight. ARMED and idle
gets no keep-alive by design, so do not leave the cube ARMED and idle for
long on a PC where selective suspend is on.
A failed keep-alive read only records `last_usb_error` (`cube status read-back
failed (keep-alive): ...`, logged once until reads work again) and is retried
2 s later; it is not a drop and does not disconnect. It does not help while the
server is stopped or disconnected; T170
(`docs/research/windows-per-device-usb-selective-suspend.md`) covers the
per-device Windows settings for that.

Every USB data transfer is bounded (T159): `max(500 ms, 4 x (ring + 64) / rate)`,
so 500 ms at show rates and 3.3 s at 1 kpps (`usb_output::data_write_timeout`).
A cube that stops accepting data is a write-timeout fault like an unplug:
DISARMED at once, `usb_drops` counted, then `SET_OUTPUT(0)`, a ring clear and a
`0x81` read-back (each logged), then the handle is dropped. Stock `laser-dac`
0.14.2 waits forever here; see `vendor/laser-dac/PATCHES.md`.

## Verdict

One plain-English line, checked in this order (`live::verdict`):

| Verdict | When | Red? |
|---|---|---|
| Simulator only (USB output not enabled) | started without `--allow-usb` | no |
| Cube not connected | no verified USB session | no |
| Connected, output OFF at the cube | last 0x81 read-back is 0 (normal while disarmed) | no |
| Connected, but no data is flowing to the cube | output not read back as off, and no USB write for 1.5 s | yes |
| Sending black (no light in the data) | every R/G/B byte sent in the last ~1 s is 0 | no |
| Sending light, waiting for the cube's read-back | lit data, fewer than two status reads so far | no |
| Sending light, cube not consuming (buffer stuck) | lit data, ring free space unchanged between reads | yes |
| Sending light, cube consuming. If you see nothing: keys ON, E-stop OUT, then press the green RESET button once (after the white light flashes twice) | lit data and the cube is draining its buffer | no |

`fault` is true only for the two red rows. The UI uses the neutral colour for
everything else, and red for `last_usb_error` text.

## Fields

| Field | Meaning |
|---|---|
| `verdict`, `fault` | the line above, and whether it is a real fault |
| `usb_allowed` | server started with `--allow-usb` |
| `usb_connected` | a verified USB session is open |
| `cube_output_enabled` | last `CMD_GET_OUTPUT` (0x81) read-back; `null` before the first read |
| `dac_rate` | DAC rate the cube reports (points/s) |
| `ring_free`, `ring_capacity` | free samples in the cube's ring buffer, and its size (768 on the 1.2W Gen1) |
| `ring_draining` | `true` if the cube is consuming samples: free space changed between two reads, or the buffer reads empty while we keep writing. `null` until two reads exist |
| `dac_min`, `dac_max`, `firmware` | DAC value range and firmware the cube reports |
| `frames_sent`, `samples_sent` | USB data writes and samples sent since connect (a "frame" here is one USB write chunk) |
| `samples_per_sec` | samples sent per second over the last ~1 s |
| `last_frame_samples`, `last_frame_lit`, `lit_fraction` | samples in the last USB write, how many had any colour, and the fraction |
| `peak_r`, `peak_g`, `peak_b` | highest R/G/B byte (0-255) sent over the last ~1 s; all 0 means black |
| `last_usb_error`, `last_usb_error_at_ms`, `last_usb_error_age_ms` | last USB or read-back error, when it happened (Unix ms) and how long ago |
| `usb_drops` | USB faults that ended an open session (unplug, write timeout, read-back fault) since the server started; kept across reconnects. A failed connect does not count (T159) |
| `idle_ms_before_fault` | at the last drop, ms since the previous successful USB transfer (keep-alive reads count); `null` until the first drop. Up to about 2 s is normal while DISARMED (the keep-alive reads every 2 s); while ARMED and idle there is no keep-alive, so it can be long. Much longer while DISARMED = keep-alive reads were failing before the drop (see `last_usb_error`), so suspect USB selective suspend or the cable; about the write timeout (500 ms at 25 kpps) = the cube stopped accepting data mid-stream (T153 field checklist) |
| `keepalive_reads` | successful keep-alive status reads this session (T155; one every 2 s while connected and DISARMED; 0 after a reconnect until the first) |
| `keepalive_last_ms_ago` | ms since the last successful keep-alive read, computed when served; `null` until the first one this session. Stays under about 2000 while connected and DISARMED, and grows while ARMED or LASER ON (no keep-alive then). Growing past 2000 while DISARMED means the reads are failing (see `last_usb_error`) |
| `updated_at_ms` | Unix ms of the last telemetry update |
| `last_write_at_ms`, `data_age_ms` | Unix ms of the last USB data write, and its age when served |
| `latched` | `true` when lit data has flowed for 3 s and a fresh camera frame taken since then reads `DARK`: most likely the US E-stop latch. Advisory, never a fault; always `false` without a camera |
| `cam` | Optional object present only when `--camwatch-log PATH` is passed: `verdict`, `detail`, `peak`, `ts`, `age_s`, `stale` (`true` if older than 5 s). Read by tailing only the last 4 KiB of `camwatch.jsonl` (non-blocking, no lock on the output path). |

## Combining USB telemetry with camera verdicts (`--cam-url` or `--camwatch-log`)

`GET /api/live` includes the `cam` object and folds a fresh (`<= 5 s`) camera verdict into the main verdict line while output is ON and lit bytes are flowing:

- `Sending light, cam sees LIGHT` (cam reports `LIGHT`)
- `Sending light, cam sees nothing yet (checking for 3 s)` (cam reports `DARK`, light flowing under 3 s, or the newest frame is older than the light)
- `No light on camera: press the green RESET button once (after the white light flashes twice)` (cam reports `DARK` for a frame taken after lit data has flowed 3 s; sets `latched: true` and the UI turns the line amber)

The camera sits behind the `EmissionSensor` trait in `src/live.rs` (`CamwatchLog`, or `NoCamera` when `--camwatch-log` is not given). With no fresh camera reading in USB mode, the UI shows a manual E-stop check before ARM instead.

### Recommended on Nick's PC (Windows, no Python needed): `--cam-url`

Pass `--cam-url` directly to `lasercube-control.exe serve` so the built-in pure-Rust MJPEG watcher reads Nick's webcam stream (`http://127.0.0.1:8770/stream`) on a background thread (decodes at most ~1 frame every 2 s, never shares a lock with the output path, and marks `stale: true` if frames stop for more than 5 s):

```powershell
cd C:\Users\nickt\Code\lasercube-control
target\debug\lasercube-control.exe serve --allow-usb --port 8766 --cam-url http://127.0.0.1:8770/stream
```

### Alternative (when running Python `camwatch.py` separately): `--camwatch-log`

In terminal 1, start `camwatch.py` against the local webcam stream (`http://127.0.0.1:8770/stream`):

```powershell
cd C:\Users\nickt\Code\lasercube-control\tools\camwatch
python camwatch.py --url http://127.0.0.1:8770/stream --out out
```

In terminal 2, start the server pointing at `out\camwatch.jsonl`:

```powershell
cd C:\Users\nickt\Code\lasercube-control
target\debug\lasercube-control.exe serve --allow-usb --port 8766 --camwatch-log tools\camwatch\out\camwatch.jsonl
```

Code: `src/live.rs` (telemetry, verdict, camwatch tail reader, console line), `src/usb_output.rs`
(`VerifiedLaserCubeBackend` records writes and read-backs; `UsbLink` and `keepalive_loop` are the T155 keep-alive), `src/server.rs`
(`/api/live`), `src/ui/index.html` (`renderLive`).
