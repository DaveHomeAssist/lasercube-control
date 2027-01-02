//! T175: `calibrate-shift`. Made-up pictures and the simulator only. Nothing
//! here shows that the numbers hold on a real cube.

#[path = "support/comb_camera.rs"]
mod comb_camera;

use comb_camera::{jpeg, light, room, shoot, Pt, Rng, View, H, W};
use lasercube_control::calibrate_shift::{measure_shift, measure_skew, Frame, Measurement, DARK_FRAMES, LIT_FRAMES};
use lasercube_control::patterns::{generate_pattern, PatternKind};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_lasercube-control");

fn stream(kind: PatternKind) -> Vec<Pt> {
    generate_pattern(kind, 0.0)
        .iter()
        .map(|p| {
            let k = p.intensity as f64 / 65535.0 / 65535.0;
            Pt { x: p.x as f64, y: p.y as f64, rgb: [p.r as f64 * k, p.g as f64 * k, p.b as f64 * k] }
        })
        .collect()
}

/// Dark and lit pictures of `kind` with the mirrors `lag` points behind.
fn series(kind: PatternKind, lag: [f64; 3], view: &View, seed: u64) -> (Vec<Frame>, Vec<Frame>) {
    let mut rng = Rng(seed * 7919 + 1);
    let wall = room(0, 1.0);
    let dark = shoot(DARK_FRAMES, &vec![0.0; W * H * 3], &wall, view.noise, &mut rng);
    let lit = shoot(LIT_FRAMES, &light(&stream(kind), lag, view), &wall, view.noise, &mut rng);
    (dark, lit)
}

fn measure(lag: f64, view: &View, seed: u64) -> Result<Measurement, String> {
    let (dark, lit) = series(PatternKind::ShiftComb, [lag; 3], view, seed);
    measure_shift(&dark, &lit).map_err(|e| format!("{}: {}", e.code, e.message))
}

#[track_caller]
fn code(r: Result<Measurement, lasercube_control::calibrate_shift::Failure>) -> &'static str {
    match r {
        Ok(m) => panic!("got a number, {:+.2}, from a bad picture", m.offset_points),
        Err(e) => e.code,
    }
}

#[test]
fn known_shifts_come_back_within_a_point() {
    let views = [
        View::default(),
        View { yaw: 28.0, pitch: -12.0, gain: 90.0, noise: 7.0, ..View::default() },
        View { roll: 14.0, yaw: -20.0, blur: 4.0, barrel: 0.08, ..View::default() },
        View { zoom: 480.0, blur: 2.5, gain: 120.0, pan: (140.0, -60.0), ..View::default() },
        View { mirrored: true, pitch: 20.0, blur: 3.0, gain: 60.0, ..View::default() },
        View { roll: 180.0, yaw: 15.0, ..View::default() },
        View { roll: 90.0, zoom: 560.0, ..View::default() },
    ];
    let mut worst = 0f64;
    for (i, lag) in (-3..=8).map(f64::from).chain([2.5, -0.4, 0.3]).enumerate() {
        // Two different views for every shift.
        for v in [i % views.len(), (i + 3) % views.len()] {
            let m = measure(lag, &views[v], (i * 10 + v) as u64).unwrap_or_else(|e| panic!("lag {lag}, view {v}: {e}"));
            let off = (m.offset_points - lag).abs();
            println!("lag {lag:+.1} view {v}: {:+.3} +/- {:.3}, fit {:.2} px, {:.1} px/pt", m.offset_points, m.uncertainty_points, m.fit_error_px, m.px_per_point);
            assert!(off < 0.5, "lag {lag}, view {v}: measured {:+.2}", m.offset_points);
            worst = worst.max(off);
        }
    }
    println!("worst error {worst:.3} points");
}

#[test]
fn colour_skew_is_reported_and_an_even_cube_reads_even() {
    for (lag, red, blue) in [([3.0, 3.0, 3.0], 0.0, 0.0), ([4.5, 3.0, 2.0], 1.5, -1.0)] {
        let view = View { yaw: 15.0, ..View::default() };
        let (dark, lit) = series(PatternKind::ShiftComb, lag, &view, 5);
        let white = measure_shift(&dark, &lit).unwrap();
        let (_, lit) = series(PatternKind::ShiftCombRgb, lag, &view, 6);
        let s = measure_skew(&dark, &lit, &white).unwrap();
        println!("{s:?}");
        assert!((s.red_vs_green_points - red).abs() < 0.3 && (s.blue_vs_green_points - blue).abs() < 0.3, "{s:?}");
        assert_eq!(s.notable, red != 0.0);
    }
}

/// A late camera can still show the white comb when the colours are measured.
#[test]
fn a_white_comb_is_not_read_as_colours_in_step() {
    let (view, lag) = (View { yaw: 15.0, ..View::default() }, [4.2, 3.0, 3.0]);
    let (dark, lit) = series(PatternKind::ShiftComb, lag, &view, 5);
    let white = measure_shift(&dark, &lit).unwrap();
    let r = measure_skew(&dark, &lit, &white);
    assert_eq!(r.unwrap_err().code, "stale_picture");
}

#[test]
fn a_bad_picture_gives_a_reason_and_never_a_number() {
    let view = View::default();
    let mut rng = Rng(99);
    let wall = room(0, 1.0);
    let none = vec![0f32; W * H * 3];
    let dark = shoot(DARK_FRAMES, &none, &wall, 4.0, &mut rng);
    let comb = light(&stream(PatternKind::ShiftComb), [3.0; 3], &view);
    let mut lit = |l: &[f32], r: &[f32]| shoot(LIT_FRAMES, l, r, 4.0, &mut rng);
    let seen = |v: View| light(&stream(PatternKind::ShiftComb), [3.0; 3], &v);

    assert_eq!(code(measure_shift(&dark, &lit(&none, &wall))), "too_dark");
    assert_eq!(code(measure_shift(&dark, &lit(&seen(View { gain: 15.0, ..view.clone() }), &wall))), "too_dark");
    assert_eq!(code(measure_shift(&dark, &lit(&seen(View { gain: 900.0, ..view.clone() }), &wall))), "too_bright");
    // Half out of the picture, and cut by its edge.
    assert_eq!(code(measure_shift(&dark, &lit(&seen(View { pan: (560.0, 0.0), ..view.clone() }), &wall))), "comb_incomplete");
    assert_eq!(code(measure_shift(&dark, &lit(&seen(View { pan: (480.0, 0.0), ..view.clone() }), &wall))), "out_of_frame");
    assert_eq!(code(measure_shift(&dark, &lit(&seen(View { zoom: 200.0, blur: 1.2, ..view.clone() }), &wall))), "comb_too_small");
    // The camera was knocked after the dark pictures, or the room light came on.
    assert_eq!(code(measure_shift(&dark, &lit(&comb, &room(45, 1.0)))), "scene_changed");
    assert_eq!(code(measure_shift(&dark, &lit(&comb, &room(0, 3.0)))), "scene_changed");
    // Knocked half way through: a plain wall hides it, the comb does not.
    let flat = vec![10f32; W * H * 3];
    let plain = shoot(DARK_FRAMES, &none, &flat, 4.0, &mut Rng(3));
    let mut moving = lit(&comb, &flat);
    moving.truncate(5);
    moving.extend(lit(&seen(View { pan: (3.0, 4.0), ..view.clone() }), &flat).into_iter().take(5));
    assert_eq!(code(measure_shift(&plain, &moving)), "camera_moved");
    // Another light in the picture.
    let mut lamp = comb.clone();
    for y in 100..130 {
        for x in 200..260 {
            lamp[(y * W + x) * 3..(y * W + x) * 3 + 3].fill(150.0);
        }
    }
    assert_eq!(code(measure_shift(&dark, &lit(&lamp, &wall))), "extra_light");
    // Another picture on the wall.
    for kind in [PatternKind::TestGrid, PatternKind::RgbBars, PatternKind::VectorText, PatternKind::IldaTest, PatternKind::HorizonFan] {
        let c = code(measure_shift(&dark, &lit(&light(&stream(kind), [3.0; 3], &view), &wall)));
        println!("{kind:?}: {c}");
    }
    // The wrong camera, too few pictures, or none.
    let small: Vec<Frame> = (0..LIT_FRAMES).map(|_| Frame { w: 320, h: 180, rgb: vec![0; 320 * 180 * 3] }).collect();
    assert_eq!(code(measure_shift(&small, &small)), "camera_too_small");
    let good = lit(&comb, &wall);
    assert_eq!(code(measure_shift(&dark, &good[..4])), "camera_stopped");
    assert_eq!(code(measure_shift(&[], &good)), "camera_stopped");
    assert!(measure_shift(&dark, &good).is_ok(), "the same pictures, unspoiled, do measure");
}

/// Thirteen dashes in the wrong places must not pass for the comb.
#[test]
fn scattered_dashes_are_not_a_comb() {
    let flat = vec![10f32; W * H * 3];
    for seed in 1..=12u64 {
        let mut rng = Rng(seed * 104_729);
        let dark = shoot(DARK_FRAMES, &vec![0.0; W * H * 3], &flat, 3.0, &mut rng);
        let mut l = vec![0f32; W * H * 3];
        // The comb's own row counts, but with every dash moved along its row.
        for (row, n) in [4, 3, 3, 3].into_iter().enumerate() {
            let y = 180 + row * 114;
            for k in 0..n {
                let x0 = 250 + k * 780 / n + (rng.unit() * 120.0) as usize;
                for yy in y..y + 6 {
                    for xx in x0..x0 + 50 {
                        l[(yy * W + xx) * 3..(yy * W + xx) * 3 + 3].fill(160.0);
                    }
                }
            }
        }
        let c = code(measure_shift(&dark, &shoot(LIT_FRAMES, &l, &flat, 3.0, &mut rng)));
        assert!(matches!(c, "not_the_comb" | "unclear"), "seed {seed}: {c}");
    }
}

// --- end to end, with the real binary against the simulator ---

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lc-t175-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn http(port: u16, method: &str, path: &str, body: Value) -> (u16, Value) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let body = if method == "POST" { body.to_string() } else { String::new() };
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0), serde_json::from_str(body).unwrap_or(Value::Null))
}

fn state(port: u16) -> Value {
    http(port, "GET", "/api/state", Value::Null).1
}

/// A simulator engine, and a wire tap the tool talks through. The tap keeps
/// every request line and body.
struct Rig {
    child: Child,
    port: u16,
    tap: u16,
    seen: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// One whole HTTP request off `s`.
fn read_request(s: &mut TcpStream) -> Vec<u8> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..at]).to_ascii_lowercase();
            let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok()).unwrap_or(0);
            if raw.len() >= at + 4 + len {
                return raw;
            }
        }
        match s.read(&mut chunk) {
            Ok(n) if n > 0 => raw.extend_from_slice(&chunk[..n]),
            _ => return raw,
        }
    }
}

fn summary(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut line = head.lines().next().unwrap_or("").split_whitespace();
    format!("{} {} {body}", line.next().unwrap_or(""), line.next().unwrap_or("")).trim().to_string()
}

fn rig(name: &str) -> Rig {
    rig_with(name, &[])
}

fn rig_with(name: &str, extra: &[&str]) -> Rig {
    let dir = scratch(name);
    let tap = TcpListener::bind("127.0.0.1:0").unwrap();
    let tap_port = tap.local_addr().unwrap().port();
    let mut child = Command::new(BIN)
        .args(["serve", "--port", "0", "--osc-port", "0", "--allow-host", &format!("127.0.0.1:{tap_port}"), "--media-dir"])
        .arg(&dir)
        .args(extra)
        .env("LASERCUBE_INPUTS_FILE", "no-saved-inputs.json")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
                let port: String = rest.chars().take_while(char::is_ascii_digit).collect();
                let _ = tx.send(port.parse::<u16>().unwrap());
            }
        }
    });
    let port = rx.recv_timeout(Duration::from_secs(60)).expect("server never printed its port");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for mut c in tap.incoming().map_while(Result::ok) {
            let log = log.clone();
            std::thread::spawn(move || {
                let raw = read_request(&mut c);
                log.lock().unwrap().push(summary(&raw));
                let mut up = TcpStream::connect(("127.0.0.1", port)).unwrap();
                let _ = up.write_all(&raw);
                let mut back = Vec::new();
                let _ = up.read_to_end(&mut back);
                let _ = c.write_all(&back);
            });
        }
    });
    Rig { child, port, tap: tap_port, seen, stop: Arc::new(AtomicBool::new(false)), dir }
}

/// An MJPEG camera in front of the simulator: it draws the points the engine
/// really sends, after its output filter, with the mirrors `lag` behind.
fn camera(rig: &Rig, lag: [f64; 3]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/stream", listener.local_addr().unwrap());
    let (engine, stop) = (rig.port, rig.stop.clone());
    let view = View { yaw: 18.0, pitch: 8.0, gain: 1600.0, ..View::default() };
    let wall = room(0, 1.0);
    let mut rng = Rng(4242);
    let mut shot = move |l: &[f32]| -> Vec<Vec<u8>> { shoot(3, l, &wall, 4.0, &mut rng).iter().map(jpeg).collect() };
    // Ready before anyone connects: on a busy machine drawing takes seconds.
    let dark = shot(&vec![0.0; W * H * 3]);
    std::thread::spawn(move || {
        let mut known: Vec<(String, Vec<Vec<u8>>)> = Vec::new();
        for mut c in listener.incoming().map_while(Result::ok) {
            let _ = read_request(&mut c);
            let _ = c.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=f\r\n\r\n");
            for n in 0.. {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let s = state(engine);
                let points: Vec<Pt> = s["preview"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| {
                        let v = |k: &str| p[k].as_f64().unwrap();
                        Pt { x: v("x"), y: v("y"), rgb: [v("r") / 255.0, v("g") / 255.0, v("b") / 255.0] }
                    })
                    .collect();
                let set = if points.iter().all(|p| p.rgb == [0.0; 3]) {
                    &dark
                } else {
                    // By what is in the preview: the pattern name can be a frame ahead.
                    let key = format!("{:?}", points.iter().map(|p| p.rgb).collect::<Vec<_>>());
                    if !known.iter().any(|(k, _)| *k == key) {
                        // Empty lines meanwhile, so the tool does not take a slow
                        // test machine for a dead camera.
                        let drawn = std::thread::scope(|t| {
                            let job = t.spawn(|| shot(&light(&points, lag, &view)));
                            while !job.is_finished() {
                                let _ = c.write_all(b"\r\n");
                                std::thread::sleep(Duration::from_millis(100));
                            }
                            job.join().unwrap()
                        });
                        known.push((key.clone(), drawn));
                    }
                    &known.iter().find(|(k, _)| *k == key).unwrap().1
                };
                let j = &set[n % set.len()];
                let head = format!("--f\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", j.len());
                if c.write_all(head.as_bytes()).and_then(|_| c.write_all(j)).and_then(|_| c.write_all(b"\r\n")).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(60));
            }
        }
    });
    url
}

/// The person at the console: keeps the page's heartbeat going, and once the
/// comb is up presses ARM, then LASER ON. Talks to the engine directly.
fn operator(rig: &Rig) {
    let (port, stop) = (rig.port, rig.stop.clone());
    std::thread::spawn(move || {
        let mut pressed = false;
        while !stop.load(Ordering::SeqCst) {
            http(port, "POST", "/api/heartbeat", json!({}));
            if !pressed && state(port)["active_cue"] == 9001 {
                pressed = true;
                http(port, "POST", "/api/arm_step", json!({}));
                http(port, "POST", "/api/laser_on", json!({}));
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    });
}

fn calibrate(port: u16, cam: &str, lock: &Path, extra: &[&str]) -> Output {
    Command::new(BIN)
        .args(["calibrate-shift", "--port", &port.to_string(), "--cam-url", cam, "--lock-dir"])
        .arg(lock)
        .args(extra)
        .output()
        .unwrap()
}

/// Only these may leave the tool. ARM, LASER ON, heartbeats and settings are not here.
fn assert_harmless(seen: &[String]) {
    assert!(!seen.is_empty());
    for r in seen {
        let ok = matches!(
            r.as_str(),
            "GET /api/state" | r#"POST /api/cue {"id":9000}"# | r#"POST /api/cue {"id":9001}"# | r#"POST /api/cue {"id":9002}"# | "POST /api/disarm {}" | "POST /api/blackout {}"
        );
        assert!(ok, "the tool sent {r:?}");
    }
}

/// What the run may not touch: the show, every setting, the scan rate.
fn fingerprint(port: u16) -> Value {
    let mut show = http(port, "GET", "/api/show", Value::Null).1;
    show["saved_utc"] = Value::Null;
    json!([show, http(port, "GET", "/api/config", Value::Null).1, http(port, "GET", "/api/media", Value::Null).1])
}

#[test]
fn end_to_end_in_the_simulator_measures_and_leaves_everything_as_it_was() {
    let rig = rig("e2e");
    // The engine already shifts by 2, and the mirrors are 5 behind.
    let mut safety = http(rig.port, "GET", "/api/config", Value::Null).1["safety"].clone();
    safety["path_timing"]["blanking_shift"] = json!(2);
    http(rig.port, "POST", "/api/config", json!({ "safety": safety }));
    http(rig.port, "POST", "/api/cue", json!({ "id": 3 }));
    let before = fingerprint(rig.port);
    operator(&rig);
    let cam = camera(&rig, [6.2, 5.0, 5.0]);

    let out = calibrate(rig.tap, &cam, &rig.dir, &["--json"]);
    let err = String::from_utf8_lossy(&out.stderr);
    let r: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {err}"));
    println!("{r:#}\n{err}");
    assert!(out.status.success() && r["ok"] == true, "{r:#}");
    assert!(err.contains("press ARM, then LASER ON"), "{err}");
    assert_eq!(r["current_shift_points"], 2);
    let m = r["measured"]["offset_points"].as_f64().unwrap();
    assert!((m - 3.3).abs() < 1.0, "measured {m}");
    assert!((4..=6).contains(&r["suggested_shift_points"].as_i64().unwrap()), "{r:#}");
    assert!((r["rgb_skew"]["red_vs_green_points"].as_f64().unwrap() - 1.2).abs() < 0.5, "{r:#}");
    assert_eq!(r["rgb_skew"]["notable"], true);
    assert_eq!((&r["settings_changed"], &r["checked_on_hardware"]), (&json!(false), &json!(false)));

    assert_eq!(fingerprint(rig.port), before, "the show, the settings and the library are as they were");
    let s = state(rig.port);
    assert_eq!((&s["active_cue"], &s["pattern"], &s["output_state"]), (&json!(3), &json!("horizon_fan"), &json!("disarmed")));
    let seen = rig.seen.lock().unwrap().clone();
    assert_harmless(&seen);
    // Off first, then the earlier cue, and nothing after it.
    assert_eq!(seen[seen.len() - 2..], ["POST /api/disarm {}", r#"POST /api/cue {"id":9000}"#]);
}

#[test]
fn nothing_is_measured_unless_the_person_turns_the_laser_on() {
    let rig = rig("unlit");
    http(rig.port, "POST", "/api/cue", json!({ "id": 4 }));
    let cam = camera(&rig, [3.0; 3]);
    let out = calibrate(rig.tap, &cam, &rig.dir, &["--json", "--wait-secs", "2"]);
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(r["error"]["code"], "not_lit", "{r:#}");
    assert!(r.get("measured").is_none() && r.get("suggested_shift_points").is_none(), "{r:#}");
    let s = state(rig.port);
    assert_eq!((&s["active_cue"], &s["pattern"], &s["output_state"]), (&json!(4), &json!("tunnel"), &json!("disarmed")));
    assert_harmless(&rig.seen.lock().unwrap());

    // No camera at all: the cue on air is not even touched.
    rig.seen.lock().unwrap().clear();
    let out = calibrate(rig.tap, "http://127.0.0.1:1/stream", &rig.dir, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("NOT MEASURED: cannot read the camera"), "{out:?}");
    assert_eq!(*rig.seen.lock().unwrap(), ["GET /api/state"]);

    // Already lit, in Blind or in Forge: refused, and the look stays.
    let refused = |why: &str| {
        let out = calibrate(rig.tap, &cam, &rig.dir, &[]);
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains(why), "{out:?}");
        assert_eq!(state(rig.port)["active_cue"], 4);
    };
    http(rig.port, "POST", "/api/blind", json!({ "action": "enter" }));
    refused("Blind is on");
    http(rig.port, "POST", "/api/blind", json!({ "action": "discard" }));
    http(rig.port, "POST", "/api/mode", json!({ "op_mode": "burn" }));
    refused("the console is in Forge");
    http(rig.port, "POST", "/api/mode", json!({ "op_mode": "show" }));
    let stop = Arc::new(AtomicBool::new(false));
    let (port, quit) = (rig.port, stop.clone());
    let beat = std::thread::spawn(move || {
        while !quit.load(Ordering::SeqCst) {
            http(port, "POST", "/api/heartbeat", json!({}));
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    http(rig.port, "POST", "/api/arm_step", json!({}));
    http(rig.port, "POST", "/api/laser_on", json!({}));
    refused("the laser is on");
    stop.store(true, Ordering::SeqCst);
    beat.join().unwrap();
    assert_harmless(&rig.seen.lock().unwrap());
}

/// Cues that fire by themselves could swap the comb for a full-bright look.
#[test]
fn cues_that_change_on_the_beat_are_refused() {
    let dir = scratch("beat");
    let (port, seen) = fake_engine(json!({
        "allow_usb": false, "op_mode": "show", "blind": null, "output_state": "disarmed", "timeline": { "state": "stopped" },
        "active_cue": 1, "pattern": "test_grid", "live": {}, "cue_advance_every_beats": 4,
    }));
    let out = calibrate(port, "http://127.0.0.1:1/stream", &dir, &[]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("change on the beat"), "{out:?}");
    assert_eq!(*seen.lock().unwrap(), ["GET /api/state"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn timecode_that_fires_cues_is_refused() {
    let rig = rig_with("timecode", &["--timecode", "osc"]);
    http(rig.port, "POST", "/api/cue", json!({ "id": 4 }));
    let out = calibrate(rig.tap, "http://127.0.0.1:1/stream", &rig.dir, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("timecode is on"), "{out:?}");
    assert_eq!(*rig.seen.lock().unwrap(), ["GET /api/state"]);
}

/// Ctrl-C, a plain `kill` or a closed terminal while it waits: the comb comes
/// down and the earlier cue is back.
#[cfg(unix)]
#[test]
fn being_stopped_puts_the_earlier_cue_back() {
    for signal in ["-INT", "-TERM", "-HUP"] {
        stopped_by(signal);
    }
}

#[cfg(unix)]
fn stopped_by(signal: &str) {
    let rig = rig(&format!("stop{signal}"));
    http(rig.port, "POST", "/api/cue", json!({ "id": 5 }));
    let cam = camera(&rig, [3.0; 3]);
    let mut child = Command::new(BIN)
        .args(["calibrate-shift", "--json", "--port", &rig.tap.to_string(), "--cam-url", &cam])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let limit = Instant::now() + Duration::from_secs(60);
    while state(rig.port)["active_cue"] != 9001 {
        if let Some(code) = child.try_wait().unwrap() {
            let mut said = String::new();
            let _ = child.stdout.take().unwrap().read_to_string(&mut said);
            panic!("{signal}: the tool ended early, {code}: {said}");
        }
        assert!(Instant::now() < limit, "the comb never came up");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(Command::new("kill").args([signal, &child.id().to_string()]).status().unwrap().success());
    let out = child.wait_with_output().unwrap();
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((out.status.code(), &r["error"]["code"]), (Some(1), &json!("stopped")), "{signal}: {r:#}");
    let s = state(rig.port);
    assert_eq!((&s["active_cue"], &s["pattern"], &s["output_state"]), (&json!(5), &json!("liquid_sheet"), &json!("disarmed")));
    assert_harmless(&rig.seen.lock().unwrap());
}

/// An engine that says it drives hardware. It is only a listener with a canned
/// answer: no test here starts `serve --allow-usb`.
fn fake_hardware_engine(live: Value) -> (u16, Arc<Mutex<Vec<String>>>) {
    fake_engine(json!({
        "allow_usb": true, "op_mode": "show", "blind": null, "output_state": "disarmed", "timeline": { "state": "stopped" },
        "active_cue": 1, "pattern": "test_grid", "live": live,
    }))
}

fn fake_engine(answer: Value) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let body = answer.to_string();
    std::thread::spawn(move || {
        for mut c in l.incoming().map_while(Result::ok) {
            log.lock().unwrap().push(summary(&read_request(&mut c)));
            let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (port, seen)
}

#[test]
fn a_hardware_lock_stops_it_before_anything_is_sent() {
    let dir = scratch("lock");
    let pause = |action: &str| {
        let o = Command::new(BIN).args(["pause", action, "--by", "TEST", "--dir"]).arg(&dir).output().unwrap();
        assert!(o.status.success(), "{o:?}");
    };
    let refused = |port: u16, seen: &Mutex<Vec<String>>, why: &str| {
        let out = calibrate(port, "http://127.0.0.1:1/stream", &dir, &["--json"]);
        let r: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!((out.status.code(), &r["error"]["code"]), (Some(1), &json!("paused")), "{r:#}");
        assert!(r["error"]["message"].as_str().unwrap().contains(why), "{r:#}");
        assert!(r.get("measured").is_none() && r.get("suggested_shift_points").is_none());
        assert_eq!(*seen.lock().unwrap(), ["GET /api/state"], "one look at the engine and nothing else");
        seen.lock().unwrap().clear();
    };
    let (port, seen) = fake_hardware_engine(json!({}));
    refused(port, &seen, "no lock file"); // missing counts as locked
    pause("set");
    refused(port, &seen, "Hardware locked by TEST");
    std::fs::write(dir.join("PAUSE.json"), "{").unwrap();
    refused(port, &seen, "can't be read");
    pause("clear");
    // Clear here, but the engine knows of a lock.
    let (other, heard) = fake_hardware_engine(json!({ "paused": "Hardware locked on origin/main by DAVE" }));
    refused(other, &heard, "origin/main by DAVE");
    // Clear everywhere: it gets as far as the missing camera.
    let out = calibrate(port, "http://127.0.0.1:1/stream", &dir, &["--json"]);
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["error"]["code"], "no_camera", "{r:#}");

    // The simulator is never locked, as everywhere else.
    pause("set");
    let sim = rig("lock-sim");
    let out = calibrate(sim.tap, "http://127.0.0.1:1/stream", &dir, &["--json"]);
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["error"]["code"], "no_camera", "{r:#}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_blackout_or_another_cue_half_way_gives_no_number() {
    let rig = rig("interrupt");
    http(rig.port, "POST", "/api/cue", json!({ "id": 2 }));
    operator(&rig);
    let cam = camera(&rig, [3.0; 3]);
    let port = rig.port;
    // The person presses BLACKOUT as soon as the laser is on.
    let interrupt = |body: (&'static str, Value)| {
        std::thread::spawn(move || {
            let limit = Instant::now() + Duration::from_secs(60);
            while Instant::now() < limit {
                let s = state(port);
                if s["output_state"] == "laser_on" && s["active_cue"] == 9001 {
                    std::thread::sleep(Duration::from_millis(400));
                    http(port, "POST", body.0, body.1);
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })
    };
    let t = interrupt(("/api/blackout", json!({})));
    let out = calibrate(rig.tap, &cam, &rig.dir, &["--json", "--wait-secs", "30"]);
    t.join().unwrap();
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(r["ok"] == false && r.get("measured").is_none() && r.get("suggested_shift_points").is_none(), "{r:#}");
    let s = state(port);
    assert_eq!((&s["active_cue"], &s["pattern"], &s["output_state"]), (&json!(2), &json!("circle"), &json!("disarmed")));
    assert_harmless(&rig.seen.lock().unwrap());

    // Someone fires another cue: theirs now, so it is not replaced or switched off.
    let arm = std::thread::spawn(move || {
        let limit = Instant::now() + Duration::from_secs(60);
        while Instant::now() < limit {
            if state(port)["active_cue"] == 9001 {
                http(port, "POST", "/api/arm_step", json!({}));
                http(port, "POST", "/api/laser_on", json!({}));
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let t = interrupt(("/api/cue", json!({ "id": 7 })));
    let out = calibrate(rig.tap, &cam, &rig.dir, &["--json", "--wait-secs", "30"]);
    arm.join().unwrap();
    t.join().unwrap();
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(r["ok"] == false && r.get("suggested_shift_points").is_none(), "{r:#}");
    let s = state(port);
    assert_eq!((&s["active_cue"], &s["output_state"]), (&json!(7), &json!("laser_on")), "{r:#}");
    assert_harmless(&rig.seen.lock().unwrap());
}
