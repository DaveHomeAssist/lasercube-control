# camrec: record the LaserCube webcam during tests

Runs on Mickey (MICKEY owns recordings). It reads Nick's `:8770` MJPEG stream, keeps a 30 s pre-roll and records H.264 (ffmpeg) whenever a test is running. Each clip gets a `.csv` with the UTC time of every frame.

Recording starts on any of:
- a Taildrop file from Nick's PC named `lc-test-start-<UTC>.txt` landing in `~/Downloads` (`lc-test-stop-*` ends it);
- `rec.start` / `rec.stop` flag files in the recordings folder;
- `tools/camwatch` reporting real laser light twice in a row.

It stops 90 s after the last trigger, and rolls to a new clip every 20 min. Finished clips are copied to iCloud Drive `LaserCube Recordings`.

```bash
python3 -I tools/camrec/camrec.py
```

Settings: `CAMREC_DIR` (default `~/Downloads/LaserCube/recordings`), `CAMREC_URL` (default Nick's `:8770/stream`). Needs `ffmpeg` on `PATH`. The frame rate follows whatever the camera sends.
