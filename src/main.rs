use lasercube_control::{calibrate_shift, chase, dmx, inputs, ltc, midi, pause, probe, server, supervisor, timecode, walkthrough};

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "lasercube-control", about = "Safety-first v1 operator console and offline simulator for LaserCube Gen 1 USB")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

// Parsed once at startup and matched once, so the size gap between Serve
// (many flags) and the small subcommands costs nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Command {
    /// Strictly read-only Interface 0 USB probe (firmware, max rate, ring buffer; zero mutations)
    ProbeInfo,
    /// Launch local viewport-locked operator UI, simulator, and OSC receiver (boots DISARMED)
    Serve {
        /// Localhost HTTP port for the operator UI
        #[arg(long, default_value_t = 8765)]
        port: u16,
        /// UDP port for OSC receiver (/lasercube/cue/<n>, /blackout, /dimmer, /mode).
        /// Default: the port saved in the console, else 9000. This and the other input
        /// flags (--osc-feedback, --dmx, --midi-port) win over the saved settings for this
        /// session and are not saved.
        #[arg(long)]
        osc_port: Option<u16>,
        /// Allow USB output mode (still boots DISARMED and requires ARM -> LASER ON)
        #[arg(long, default_value_t = false)]
        allow_usb: bool,
        /// Send read-only OSC status feedback (state, mode, cue, dimmer, watchdog) to HOST:PORT,
        /// e.g. Companion's Generic OSC feedback port. Repeat for several targets. Off unless given.
        #[arg(long = "osc-feedback", value_name = "HOST:PORT")]
        osc_feedback: Vec<String>,
        /// Simulator only: also accept this HOST:PORT in the Host/Origin guard, e.g. a Windows
        /// port-forward address. Repeatable. Refused at startup together with --allow-usb.
        /// The firewall stays the real boundary: Host/Origin checks do not stop non-browser clients.
        #[arg(long = "allow-host", value_name = "HOST:PORT")]
        allow_host: Vec<String>,
        /// Optional path to camwatch's `camwatch.jsonl` log to include camera verdicts in `/api/live`.
        #[arg(long = "camwatch-log", value_name = "PATH")]
        camwatch_log: Option<PathBuf>,
        /// Optional MJPEG camera stream URL (e.g. http://127.0.0.1:8770/stream) for native pure-Rust
        /// beam/light detection in `/api/live` (no Python required).
        #[arg(long = "cam-url", value_name = "URL")]
        cam_url: Option<String>,
        /// Optional DMX receiver protocol (`artnet` or `sacn`, off by default). Never arms.
        #[arg(long = "dmx", value_enum)]
        dmx: Option<dmx::DmxProtocol>,
        /// DMX universe (default: 0 for Art-Net, 1 for sACN).
        #[arg(long = "dmx-universe")]
        dmx_universe: Option<u16>,
        /// 1-based DMX start address for the 16-channel profile (1..=497).
        #[arg(long = "dmx-address", default_value_t = 1)]
        dmx_address: u16,
        /// Local IPv4 interface to bind for DMX receive (default 0.0.0.0).
        #[arg(long = "dmx-bind", default_value = "0.0.0.0")]
        dmx_bind: std::net::Ipv4Addr,
        /// Optional MIDI input port name (or substring) for v1.5 MIDI learn and clock (off by default).
        #[arg(long = "midi-port", value_name = "NAME")]
        midi_port: Option<String>,
        /// Enable v1.5 audio-reactive input via cpal (off by default; can only dim, never arms).
        #[arg(long = "audio", default_value_t = false)]
        audio: bool,
        /// Optional audio input device name (or substring) for `--audio` and `--timecode ltc`.
        #[arg(long = "audio-device", value_name = "NAME")]
        audio_device: Option<String>,
        /// T156: disable USB auto-reconnect for this session (overrides T47 default-on).
        #[arg(long = "no-usb-auto-reconnect", default_value_t = false)]
        no_usb_auto_reconnect: bool,
        /// Enable v2.0 multi-DAC routing through DacRouter (off by default).
        #[arg(long = "multi-dac", default_value_t = false)]
        multi_dac: bool,
        /// Optional v2.0 timecode input mode (`mtc`, `osc` or `ltc`, off by default). Never arms.
        /// `ltc` listens on `--audio-device`, or on the default audio input.
        #[arg(long = "timecode", value_enum)]
        timecode_mode: Option<timecode::TimecodeMode>,
        /// MIDI input port name (or substring) for `--timecode mtc` (defaults to `--midi-port`).
        #[arg(long = "timecode-port", value_name = "NAME")]
        timecode_port: Option<String>,
        /// LTC channel, from 1, or `auto` for the first one that carries LTC.
        #[arg(long = "ltc-channel", value_name = "N|auto", default_value = "auto", value_parser = ltc::parse_channel)]
        ltc_channel: ltc::ChannelChoice,
        /// LTC frame rate: `auto`, `24`, `25`, `29.97df` or `30`.
        #[arg(long = "ltc-fps", value_name = "RATE", default_value = "auto", value_parser = ltc::parse_fps)]
        ltc_fps: ltc::FpsChoice,
        /// MTC and LTC: fire cues this many frames early (negative: late).
        #[arg(long = "tc-offset-frames", value_name = "N", default_value_t = 0, allow_negative_numbers = true,
              value_parser = clap::value_parser!(i32).range(-250..=250))]
        tc_offset_frames: i32,
        /// MTC and LTC: keep running this long through a dropout.
        #[arg(long = "tc-freewheel-ms", value_name = "MS", default_value_t = 500, value_parser = clap::value_parser!(u64).range(0..=2000))]
        tc_freewheel_ms: u64,
        /// MTC and LTC: frames in a row needed before cues follow.
        #[arg(long = "tc-lock-frames", value_name = "N", default_value_t = 5, value_parser = clap::value_parser!(u32).range(2..=25))]
        tc_lock_frames: u32,
        /// MTC: a locate while the source is stopped also picks the cue. Off unless given.
        #[arg(long = "tc-chase-on-locate", default_value_t = false)]
        tc_chase_on_locate: bool,
        /// Fire the Blank pad when timecode has been lost this many seconds. Off unless given.
        #[arg(long = "tc-blank-after-s", value_name = "S", value_parser = clap::value_parser!(u64).range(1..=3600))]
        tc_blank_after_s: Option<u64>,
        /// Run the server as a child of a small supervisor (T165, opt-in). If the server stops
        /// heartbeating for 1 s, or crashes, the supervisor kills it and (with --allow-usb) sends
        /// SET_OUTPUT(0), clears the ring and checks 0x81 on Interface 0. If it cannot verify the
        /// cube is off it prints PRESS E-STOP and exits 99. Never restarts the server.
        #[arg(long, default_value_t = false)]
        supervised: bool,
        /// Folder holding the hardware lock file PAUSE.json (default: $LASERCUBE_LOCK_DIR, else the
        /// nearest PAUSE.json above the working directory or this program, else the repo root).
        /// With --allow-usb a missing or unreadable PAUSE.json counts as locked.
        #[arg(long = "lock-dir", value_name = "DIR")]
        lock_dir: Option<PathBuf>,
        /// Folder for the converted video clip library (default: $LASERCUBE_MEDIA_DIR, else the
        /// per-user app data folder). Import never arms and never writes PAUSE.json.
        #[arg(long = "media-dir", value_name = "DIR")]
        media_dir: Option<PathBuf>,
        /// Internal: added by --supervised to the server it starts. Not for operators.
        #[arg(long = "supervisor-child", hide = true, default_value_t = false)]
        supervisor_child: bool,
        /// Test hook (simulator only, refused with --allow-usb): the safety loop stops after N ms.
        #[arg(long = "test-hang-safety-loop-after-ms", hide = true, value_name = "MS")]
        test_hang_safety_loop_after_ms: Option<u64>,
        /// Folder for saved bug reports (default: $LASERCUBE_REPORT_DIR, else the per-user app data dir).
        #[arg(long = "report-dir", value_name = "DIR")]
        report_dir: Option<PathBuf>,
        /// Privacy-safe host alias used in report IDs (default: $LASERCUBE_HOST_ALIAS, else a generated alias).
        #[arg(long = "host-alias", value_name = "ALIAS")]
        host_alias: Option<String>,
        /// Disable the flight recorder sampler and event capture (simulator measurement only).
        #[arg(long = "no-flight", default_value_t = false)]
        no_flight: bool,
    },
    /// Hardware lock: set, clear or show PAUSE.json, the one switch that stops every path to
    /// real laser light (the simulator is never locked). Commit and push PAUSE.json to share it.
    Pause {
        /// set (lock), clear (unlock) or status
        #[arg(value_parser = ["set", "clear", "status"])]
        action: String,
        /// Who is locking or unlocking (required for set and clear), e.g. DAVE
        #[arg(long)]
        by: Option<String>,
        /// Optional one-line reason for set (max 120 chars). PAUSE.json is public: keep it generic
        #[arg(long)]
        why: Option<String>,
        /// Lock folder (default: same resolution as `serve`: $LASERCUBE_LOCK_DIR, else the nearest
        /// PAUSE.json above the working directory or this program, else the repo root)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// For status: skip the origin/main check (no git fetch)
        #[arg(long, default_value_t = false)]
        local: bool,
    },
    /// Guided operator walkthroughs from step files (DRY RUN unless --live; see tools/walkthrough/)
    Walkthrough {
        #[command(subcommand)]
        cmd: walkthrough::WalkCmd,
    },
    /// Measure the blanking/colour shift with a webcam and a running engine. Suggests a value,
    /// never changes a setting, never arms: you press ARM and LASER ON in the console
    CalibrateShift(calibrate_shift::CliArgs),
    /// Create a virtual MIDI output port sending 140 BPM clock + CC 7 sweeps (for stress testing)
    StressMidi {
        /// Virtual MIDI output port name (match with `serve --midi-port`)
        #[arg(long, default_value = "LaserCube Stress MIDI")]
        port_name: String,
        /// Duration in seconds to keep sending
        #[arg(long, default_value_t = 65)]
        seconds: u64,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let cli = Cli::parse();

    match cli.command {
        Command::ProbeInfo => probe::run_probe_info(),
        Command::Serve {
            port,
            osc_port,
            allow_usb,
            osc_feedback,
            allow_host,
            camwatch_log,
            cam_url,
            dmx,
            dmx_universe,
            dmx_address,
            dmx_bind,
            midi_port,
            audio,
            audio_device,
            no_usb_auto_reconnect,
            multi_dac,
            timecode_mode,
            timecode_port,
            ltc_channel,
            ltc_fps,
            tc_offset_frames,
            tc_freewheel_ms,
            tc_lock_frames,
            tc_chase_on_locate,
            tc_blank_after_s,
            supervised,
            lock_dir,
            media_dir,
            supervisor_child,
            test_hang_safety_loop_after_ms,
            report_dir,
            host_alias,
            no_flight,
        } => {
            if no_flight {
                std::env::set_var("LASERCUBE_NO_FLIGHT", "1");
            }
            if supervised {
                if supervisor_child {
                    eprintln!("--supervised and --supervisor-child cannot be combined");
                    std::process::exit(2);
                }
                std::process::exit(supervisor::run_supervised(allow_usb));
            }
            let dmx_cfg = match dmx {
                Some(protocol) => {
                    let default_uni = match protocol {
                        dmx::DmxProtocol::Artnet => 0,
                        dmx::DmxProtocol::Sacn => 1,
                    };
                    Some(
                        dmx::DmxConfig {
                            protocol,
                            universe: dmx_universe.unwrap_or(default_uni),
                            start_address: dmx_address,
                            bind_ip: dmx_bind,
                        }
                        .validated()?,
                    )
                }
                None => None,
            };
            let timecode_flags = timecode::TimecodeFlags {
                chase: chase::ChaseOptions {
                    lock_frames: tc_lock_frames,
                    freewheel_ms: tc_freewheel_ms,
                    offset_frames: tc_offset_frames,
                    chase_on_locate: tc_chase_on_locate,
                    blank_after_ms: tc_blank_after_s.map(|s| s * 1_000),
                },
                ltc_channel: ltc_channel.0,
                ltc_fps: ltc_fps.0,
            };
            server::run_server(
                port,
                allow_usb,
                inputs::InputFlags { osc_port, osc_feedback, dmx: dmx_cfg, midi_port, timecode: timecode_flags },
                &allow_host,
                camwatch_log,
                cam_url,
                audio,
                audio_device,
                !no_usb_auto_reconnect,
                multi_dac,
                timecode_mode,
                timecode_port,
                supervisor::ChildOptions {
                    supervised: supervisor_child,
                    hang_safety_loop_after: test_hang_safety_loop_after_ms.map(std::time::Duration::from_millis),
                },
                lock_dir,
                media_dir,
                report_dir,
                host_alias,
            )
        }
        Command::Walkthrough { cmd } => std::process::exit(walkthrough::run_cli(cmd)),
        Command::CalibrateShift(args) => std::process::exit(calibrate_shift::run_cli(args)),
        Command::StressMidi { port_name, seconds } => {
            if let Err(e) = midi::run_virtual_midi_stress(&port_name, seconds) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Pause { action, by, why, dir, local } => {
            let dir = pause::resolve_dir(dir.as_deref());
            match pause::cli(&dir, &action, by.as_deref(), why.as_deref(), !local) {
                Ok(msg) => {
                    println!("{msg}");
                    Ok(())
                }
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
    }
}
