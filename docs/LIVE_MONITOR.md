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
never changes output, disarms or disconnects. While the output is disarmed the
session sends no samples, so there are no read-backs then; the output flag shown
is the one read back by the safety check on connect or disarm.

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
| Sending light, cube consuming — if you see nothing: keys ON, E-stop OUT, interlock re-armed (GREEN button twice)? | lit data and the cube is draining its buffer | no |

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
| `updated_at_ms` | Unix ms of the last telemetry update |
| `last_write_at_ms`, `data_age_ms` | Unix ms of the last USB data write, and its age when served |

Code: `src/live.rs` (telemetry, verdict, console line), `src/usb_output.rs`
(`VerifiedLaserCubeBackend` records writes and read-backs), `src/server.rs`
(`/api/live`), `src/ui/index.html` (`renderLive`).
