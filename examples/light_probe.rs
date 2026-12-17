//! Standalone LaserCube Gen1 USB light probe (hardware test tool, not part of the app).
//!
//! Drives the cube with raw USB so the exact command order can be A/B tested
//! against what known-working clients do. It streams a lit square for a short,
//! hard-capped time, then always disables output and clears the ring buffer.
//!
//!   cargo run --release --example light_probe -- <variant> [seconds] [level] [color]
//!
//! variants:
//!   wicked      laserdocklib demo order: set rate, clear ring, enable, then stream (no runner toggle)
//!   core        libLaserdockCore order: clear ring, disable, set rate, enable, then stream (no runner toggle)
//!   ours        what lasercube-control does today: runner toggle, disable, stream blanks, enable mid-stream
//!   ours-norun  same as `ours` without the runner toggle
//!
//! seconds: 1..=60 (default 8); level: 0..=255 (default 255); color: green|white|red|blue (default green)
//!
//! Treat the cube as a Class 4 laser: only run with someone responsible at the unit.

use laser_dac::lasercube_usb::rusb::{self, UsbContext};
use std::time::{Duration, Instant};

const VID: u16 = 0x1fc9;
const PID: u16 = 0x04d8;
const EP_CTRL_OUT: u8 = 0x01;
const EP_CTRL_IN: u8 = 0x81;
const EP_DATA_OUT: u8 = 0x03;
const T: Duration = Duration::from_millis(500);

type H = rusb::DeviceHandle<rusb::Context>;

fn ts() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let s = now % 86400;
    format!("{:02}:{:02}:{:02}Z", s / 3600, (s / 60) % 60, s % 60)
}

fn ctrl(h: &H, pkt: &[u8]) -> rusb::Result<[u8; 64]> {
    h.write_bulk(EP_CTRL_OUT, pkt, T)?;
    let mut r = [0u8; 64];
    h.read_bulk(EP_CTRL_IN, &mut r, T)?;
    Ok(r)
}

fn get_u32(h: &H, cmd: u8) -> Option<u32> {
    let r = ctrl(h, &[cmd]).ok()?;
    if r[1] != 0 {
        return None;
    }
    Some(u32::from_le_bytes([r[2], r[3], r[4], r[5]]))
}

fn set_output(h: &H, on: bool) {
    let r = ctrl(h, &[0x80, on as u8]);
    println!("{}  SET_OUTPUT({}) -> {:?}", ts(), on as u8, r.map(|r| r[1]));
}
fn set_rate(h: &H, rate: u32) {
    let b = rate.to_le_bytes();
    let r = ctrl(h, &[0x82, b[0], b[1], b[2], b[3]]);
    println!("{}  SET_RATE({}) -> {:?}", ts(), rate, r.map(|r| r[1]));
}
fn clear_ring(h: &H) {
    let r = ctrl(h, &[0x8D, 0]);
    println!("{}  CLEAR_RING -> {:?}", ts(), r.map(|r| r[1]));
}
fn runner_toggle(h: &H) {
    for p in [[0xC0, 0x01, 1], [0xC0, 0x01, 0], [0xC0, 0x09, 1], [0xC0, 0x09, 0]] {
        let _ = ctrl(h, &p);
    }
    println!("{}  RUNNER toggle sent", ts());
}

fn sample(r: u8, g: u8, b: u8, x: u16, y: u16) -> [u8; 8] {
    let rg = (r as u16) | ((g as u16) << 8);
    let mut o = [0u8; 8];
    o[0..2].copy_from_slice(&rg.to_le_bytes());
    o[2..4].copy_from_slice(&(b as u16).to_le_bytes());
    o[4..6].copy_from_slice(&x.to_le_bytes());
    o[6..8].copy_from_slice(&y.to_le_bytes());
    o
}

/// One 512-point square, about a third of the field, with blanked dwell at the corners.
fn square(rgb: (u8, u8, u8), lit: bool) -> Vec<u8> {
    let (lo, hi) = (1400u16, 2700u16);
    let corners = [(lo, lo), (hi, lo), (hi, hi), (lo, hi)];
    let mut out = Vec::with_capacity(512 * 8);
    for i in 0..4 {
        let (x0, y0) = corners[i];
        let (x1, y1) = corners[(i + 1) % 4];
        for k in 0..128u32 {
            let x = x0 as i32 + (x1 as i32 - x0 as i32) * k as i32 / 128;
            let y = y0 as i32 + (y1 as i32 - y0 as i32) * k as i32 / 128;
            let (r, g, b) = if lit && k >= 4 { rgb } else { (0, 0, 0) };
            out.extend_from_slice(&sample(r, g, b, x as u16, y as u16));
        }
    }
    out
}

fn stream_for(h: &H, frame: &[u8], dur: Duration, label: &str) {
    let start = Instant::now();
    let mut last = Instant::now() - Duration::from_secs(2);
    let mut sent = 0usize;
    while start.elapsed() < dur {
        for chunk in frame.chunks(512) {
            if h.write_bulk(EP_DATA_OUT, chunk, Duration::from_millis(200)).is_ok() {
                sent += chunk.len() / 8;
            }
        }
        if last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            println!(
                "{}  {label}: out={:?} ring_free={:?} rate={:?} samples_sent={sent}",
                ts(),
                get_u32(h, 0x81).map(|v| v & 0xFF),
                get_u32(h, 0x8A),
                get_u32(h, 0x83)
            );
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let variant = args.get(1).map(String::as_str).unwrap_or("wicked").to_string();
    let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(8).clamp(1, 60);
    let level: u8 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(255);
    let color = args.get(4).map(String::as_str).unwrap_or("green");
    let rgb = match color {
        "white" => (level, level, level),
        "red" => (level, 0, 0),
        "blue" => (0, 0, level),
        _ => (0, level, 0),
    };
    let rate = 25_000u32;

    let ctx = rusb::Context::new().expect("libusb");
    let dev = ctx
        .devices()
        .expect("list")
        .iter()
        .find(|d| d.device_descriptor().map(|dd| dd.vendor_id() == VID && dd.product_id() == PID).unwrap_or(false))
        .expect("LaserCube 1fc9:04d8 not found (is LaserOS or the server holding it?)");
    let h = dev.open().expect("open");
    h.claim_interface(0).expect("claim 0");
    h.claim_interface(1).expect("claim 1");
    h.set_alternate_setting(1, 1).expect("alt 1");
    println!(
        "{}  opened: fw={:?}.{:?} max_rate={:?} ring={:?}/{:?} out={:?}  variant={variant} {secs}s level={level} color={color}",
        ts(),
        get_u32(&h, 0x8B),
        get_u32(&h, 0x8C),
        get_u32(&h, 0x84),
        get_u32(&h, 0x8A),
        get_u32(&h, 0x89),
        get_u32(&h, 0x81).map(|v| v & 0xFF)
    );

    let lit = square(rgb, true);
    let dark = square(rgb, false);
    let dur = Duration::from_secs(secs);
    let mut keep_on = false;
    match variant.as_str() {
        "wicked" => {
            set_rate(&h, rate);
            clear_ring(&h);
            set_output(&h, true);
            println!("{}  LIT START", ts());
            stream_for(&h, &lit, dur, "lit");
        }
        "core" => {
            clear_ring(&h);
            set_output(&h, false);
            set_rate(&h, rate);
            set_output(&h, true);
            println!("{}  LIT START", ts());
            stream_for(&h, &lit, dur, "lit");
        }
        "ours" | "ours-norun" => {
            if variant == "ours" {
                runner_toggle(&h);
            }
            set_output(&h, false);
            set_rate(&h, rate);
            stream_for(&h, &dark, Duration::from_secs(2), "blank");
            set_output(&h, true);
            println!("{}  LIT START", ts());
            stream_for(&h, &lit, dur, "lit");
        }
        // Re-latch probes. They never send SET_OUTPUT(0) except "off-on", and they leave the
        // output enabled on exit with a blank point held, so the next run sees the cube as it was.
        "resume" => {
            set_rate(&h, rate);
            set_output(&h, true);
            println!("{}  LIT START", ts());
            stream_for(&h, &lit, dur, "lit");
            stream_for(&h, &dark, Duration::from_millis(300), "blank");
            keep_on = true;
        }
        "idle" => {
            set_rate(&h, rate);
            set_output(&h, true);
            println!("{}  LIT START", ts());
            stream_for(&h, &lit, Duration::from_secs(4), "lit");
            stream_for(&h, &dark, Duration::from_millis(300), "blank");
            println!("{}  IDLE START (output on, no samples, ring drains)", ts());
            std::thread::sleep(Duration::from_secs(8));
            println!("{}  IDLE END out={:?} ring_free={:?}", ts(), get_u32(&h, 0x81).map(|v| v & 0xFF), get_u32(&h, 0x8A));
            println!("{}  LIT START (after idle)", ts());
            stream_for(&h, &lit, dur, "lit");
            stream_for(&h, &dark, Duration::from_millis(300), "blank");
            keep_on = true;
        }
        "off-on" => {
            set_rate(&h, rate);
            set_output(&h, true);
            println!("{}  LIT START", ts());
            stream_for(&h, &lit, Duration::from_secs(4), "lit");
            stream_for(&h, &dark, Duration::from_millis(300), "blank");
            set_output(&h, false);
            std::thread::sleep(Duration::from_secs(3));
            set_output(&h, true);
            println!("{}  LIT START (after SET_OUTPUT 0 then 1)", ts());
            stream_for(&h, &lit, dur, "lit");
            stream_for(&h, &dark, Duration::from_millis(300), "blank");
            keep_on = true;
        }
        other => {
            eprintln!("unknown variant {other}");
        }
    }
    if keep_on {
        println!("{}  LIT END (blank point held, output left ON, no SET_OUTPUT(0))", ts());
    } else {
        set_output(&h, false);
        clear_ring(&h);
        println!("{}  LIT END (output off, ring cleared)", ts());
    }
    let _ = h.release_interface(1);
    let _ = h.release_interface(0);
}
