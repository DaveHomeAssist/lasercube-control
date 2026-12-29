//! Guided operator walkthroughs: data-driven step files run with built-in safety.
//!
//! See `tools/walkthrough/README.md` for the step file format and how to run one.

pub mod http;
pub mod pause;
pub mod prompt;
pub mod receipt;
pub mod report;
pub mod runner;
pub mod spec;
pub mod view;
pub mod window;

use clap::{Args, Subcommand, ValueEnum};
use prompt::{AutoPrompter, PopupPrompter, Prompter, TerminalPrompter};
use runner::{Outcome, Runner, Settings};
use spec::RunMode;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Subcommand)]
pub enum WalkCmd {
    /// Run a walkthrough (DRY RUN unless --live)
    Run(Box<RunArgs>),
    /// Print every prompt in order with its status header and the time estimate
    Plan(ModeArgs),
    /// Check a step file in every mode without running anything
    Validate {
        file: PathBuf,
    },
    /// Rebuild report.md in a run's evidence folder from its timeline.txt (prints it too)
    Report {
        dir: PathBuf,
    },
}

#[derive(Args, Clone)]
pub struct ModeArgs {
    /// Walkthrough step file (JSON). Not needed with --profile.
    #[arg(required_unless_present = "profile", conflicts_with = "profile")]
    pub file: Option<PathBuf>,
    /// Built-in first-light profile instead of a step file (T91):
    /// `solo` (4 pre-checks) or `venue` (6 pre-checks).
    #[arg(long, value_enum)]
    pub profile: Option<Profile>,
    /// LIVE run: keys may go ON and real laser light is possible. Needs --hardware.
    #[arg(long)]
    pub live: bool,
    /// Start the server with --allow-usb (the real cube). Default is the simulator.
    #[arg(long)]
    pub hardware: bool,
    /// DRY RUN only: answer Yes to every prompt with no pop-ups
    #[arg(long)]
    pub auto_confirm: bool,
    /// Override a parameter, e.g. --set ramp=0.10,0.15,0.20
    #[arg(long = "set", value_name = "NAME=VALUE")]
    pub sets: Vec<String>,
    /// Allow a step file whose limits go above 50% brightness (up to 100%)
    #[arg(long)]
    pub allow_full_power: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum Profile {
    /// One operator at home: 4 pre-checks
    Solo,
    /// Venue: 6 pre-checks (adds beam zone/audience and spotter)
    Venue,
}

impl Profile {
    /// The step file, compiled in so a profile runs without the tools folder.
    pub fn step_text(self) -> &'static str {
        match self {
            Profile::Solo => include_str!("../../tools/walkthrough/solo-first-light.json"),
            Profile::Venue => include_str!("../../tools/walkthrough/venue-first-light.json"),
        }
    }

    /// Where the matching step file normally lives (its folder holds ask.ps1
    /// and camera-check.ps1).
    pub fn file_name(self) -> &'static str {
        match self {
            Profile::Solo => "solo-first-light.json",
            Profile::Venue => "venue-first-light.json",
        }
    }
}

impl ModeArgs {
    /// The step file path: the given file, or `tools/walkthrough/<profile>` under the current directory.
    pub fn step_path(&self) -> PathBuf {
        match (&self.file, self.profile) {
            (Some(f), _) => f.clone(),
            (None, Some(p)) => PathBuf::from("tools").join("walkthrough").join(p.file_name()),
            (None, None) => PathBuf::from("."),
        }
    }

    fn step_text(&self) -> Result<String, String> {
        match (&self.file, self.profile) {
            (Some(f), _) => std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display())),
            (None, Some(p)) => Ok(p.step_text().to_string()),
            (None, None) => Err("give a step file or --profile solo|venue".into()),
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, ValueEnum)]
pub enum PromptKind {
    /// Windows top-most pop-ups with SFX (default on Windows)
    Popup,
    /// Questions in this terminal (default elsewhere)
    Terminal,
    /// Full-screen console window (local page, big YES and NO/BLACKOUT pads)
    Window,
}

#[derive(Args)]
pub struct RunArgs {
    #[command(flatten)]
    pub mode: ModeArgs,
    /// With --auto-confirm: answer No at this pop-up number (tests the stop path)
    #[arg(long)]
    pub auto_no_at: Option<usize>,
    /// With --auto-confirm: answer "I DON'T SEE ANYTHING" at these pop-up numbers (find_light only), e.g. 6,7
    #[arg(long, value_delimiter = ',')]
    pub auto_unseen_at: Vec<usize>,
    /// With --auto-confirm: how long each auto answer waits (heartbeats keep running)
    #[arg(long, default_value_t = 600)]
    pub auto_delay_ms: u64,
    /// No answer within this many seconds counts as No (blackout)
    #[arg(long, default_value_t = 180)]
    pub answer_timeout_sec: u64,
    /// HTTP port for the server this run starts (never the 8765 default; 0 = any free port)
    #[arg(long, default_value_t = 8766)]
    pub port: u16,
    /// OSC port for the server this run starts (0 = any free port)
    #[arg(long, default_value_t = 9001)]
    pub osc_port: u16,
    /// Evidence folder (default verification/<date>-<name>-<mode>-<time>Z)
    #[arg(long)]
    pub evidence: Option<PathBuf>,
    #[arg(long, value_enum)]
    pub prompter: Option<PromptKind>,
    /// Folder of the SFX WAV files (see ask.ps1 for names)
    #[arg(long)]
    pub sfx_dir: Option<PathBuf>,
    /// Webcam script (tools/webcam-check/Test-Webcam.ps1): `capture` steps save a frame with it into the evidence folder.
    /// `camera_check` / `camera_preview` steps use it too, defaulting to camera-check.ps1 next to the step file.
    #[arg(long)]
    pub camera_script: Option<PathBuf>,
    /// Fixed exposure for the camera frames, in ms (keeps laser lines from blowing out)
    #[arg(long)]
    pub camera_exposure_ms: Option<f64>,
    #[arg(long)]
    pub mute_sfx: bool,
    /// camwatch's camwatch.jsonl: passed to `serve --camwatch-log`, read back by expect_cam / relatch_check
    #[arg(long)]
    pub camwatch_log: Option<PathBuf>,
    /// MJPEG webcam stream for the server's native detector (`serve --cam-url`, no Python), e.g. http://127.0.0.1:8770/stream
    #[arg(long)]
    pub cam_url: Option<String>,
    /// LIVE run without a camera feed: camera checks are logged as skipped instead of stopping the run
    #[arg(long)]
    pub no_cam: bool,
    /// Folder of clips (.llvclip, .ild, .svg) that `import_clips` reads and `play_clips` plays, in name order
    #[arg(long)]
    pub clips: Option<PathBuf>,
    /// Port for the --prompter window page (0 = any free port)
    #[arg(long, default_value_t = 8768)]
    pub window_port: u16,
    /// With --prompter window: print the URL instead of opening a browser window
    #[arg(long)]
    pub no_open: bool,
}

fn overrides(sets: &[String]) -> Result<Vec<(String, serde_json::Value)>, String> {
    sets.iter().map(|s| spec::parse_override(s)).collect()
}

fn load(m: &ModeArgs) -> Result<(spec::Walkthrough, RunMode), String> {
    let text = m.step_text()?;
    let mode = RunMode { live: m.live, hardware: m.hardware, auto: m.auto_confirm, full_power: m.allow_full_power };
    Ok((spec::load(&text, &overrides(&m.sets)?, mode)?, mode))
}

/// Returns the process exit code: 0 passed, 2 stopped, 1 error.
pub fn run_cli(cmd: WalkCmd) -> i32 {
    match cmd {
        WalkCmd::Validate { file } => {
            let text = match std::fs::read_to_string(&file) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("{}: {e}", file.display());
                    return 1;
                }
            };
            let mut code = 0;
            for live in [false, true] {
                for hardware in [false, true] {
                    for auto in [false, true] {
                        if live && (!hardware || auto) {
                            continue; // never valid
                        }
                        let mut mode = RunMode { live, hardware, auto, full_power: false };
                        let mut r = spec::load(&text, &[], mode);
                        if matches!(&r, Err(e) if e.contains("--allow-full-power")) {
                            mode.full_power = true;
                            r = spec::load(&text, &[], mode);
                        }
                        match r {
                            Ok(wt) => println!("ok    {mode:?}: {} pop-ups, about {:.0} min", wt.prompt_count() + 1, (wt.est_total_sec() / 60.0).ceil()),
                            Err(e) if live && e.contains("keys-OFF") => println!("n/a   {mode:?}: {e}"),
                            Err(e) => {
                                println!("ERROR {mode:?}: {e}");
                                code = 1;
                            }
                        }
                    }
                }
            }
            code
        }
        WalkCmd::Plan(m) => match load(&m) {
            Ok((wt, mode)) => {
                print!("{}", runner::plan_text(&wt, mode));
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        WalkCmd::Run(a) => run(*a),
        WalkCmd::Report { dir } => match report::build(&dir) {
            Ok(r) => {
                print!("{r}");
                match std::fs::write(dir.join("report.md"), r) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("report.md: {e}");
                        1
                    }
                }
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
    }
}

fn run(a: RunArgs) -> i32 {
    let (wt, mode) = match load(&a.mode) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    if (a.auto_no_at.is_some() || !a.auto_unseen_at.is_empty()) && !mode.auto {
        eprintln!("--auto-no-at / --auto-unseen-at need --auto-confirm");
        return 1;
    }
    let has_find_light = wt.steps.iter().any(|s| matches!(s.op, spec::Op::FindLight { .. }));
    if has_find_light && !mode.auto && matches!(a.prompter, Some(PromptKind::Window)) {
        eprintln!("this walkthrough uses find_light (an \"I DON'T SEE ANYTHING\" answer), which the window prompter does not offer yet; use --prompter popup or terminal");
        return 1;
    }
    let uses_cam = wt.steps.iter().any(|s| matches!(s.op, spec::Op::ExpectCam { .. } | spec::Op::RelatchCheck { .. }));
    if mode.live && uses_cam && a.camwatch_log.is_none() && a.cam_url.is_none() && !a.no_cam {
        eprintln!("this LIVE walkthrough checks the camera: pass --cam-url <MJPEG stream> or --camwatch-log <camwatch.jsonl> (or --no-cam to log those checks as skipped)");
        return 1;
    }
    if let Some(dir) = &a.clips {
        if let Err(e) = runner::clip_files(dir) {
            eprintln!("{e}");
            return 1;
        }
    } else if mode.live && wt.steps.iter().any(|s| matches!(s.op, spec::Op::PlayClips { .. })) {
        eprintln!("this LIVE walkthrough plays converted clips: pass --clips <folder with the .llvclip files>");
        return 1;
    }
    let mut lock_dir: Option<PathBuf> = None;
    if mode.hardware || mode.live {
        let step_path = a.mode.step_path();
        let start = step_path.parent().filter(|p| !p.as_os_str().is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        // The lock folder: nearest PAUSE.json (or git checkout) above the step
        // file, else the engine's own resolution. Missing counts as locked (T195).
        let root = pause::find_root(&start).unwrap_or_else(|| crate::pause::resolve_dir(None));
        let c = pause::check(&root, true);
        println!("lock check: {}", c.checked.join(", "));
        for n in &c.notes {
            println!("lock check note: {n}");
        }
        if c.is_paused() {
            eprintln!("{}", c.message());
            return 1;
        }
        println!("lock check: unlocked");
        lock_dir = Some(root);
    }
    if a.port == 8765 {
        eprintln!("--port 8765 is the everyday engine port; walkthroughs run their own server on a spare port");
        return 1;
    }
    let server_bin = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cannot find this program's path: {e}");
            return 1;
        }
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let evidence = a.evidence.clone().unwrap_or_else(|| runner::default_evidence(&cwd, &wt.name, mode));
    let file_dir = a.mode.step_path().parent().map(PathBuf::from).unwrap_or_default();
    let mut gate_tool = None;
    let prompter: Box<dyn Prompter> = if mode.auto {
        Box::new(AutoPrompter::new(Duration::from_millis(a.auto_delay_ms), a.auto_no_at, a.auto_unseen_at.clone()))
    } else {
        let kind = a.prompter.unwrap_or(if cfg!(windows) { PromptKind::Popup } else { PromptKind::Terminal });
        match kind {
            PromptKind::Terminal => Box::new(TerminalPrompter::new(a.mute_sfx)),
            PromptKind::Window => {
                if (a.window_port != 0 && a.window_port == a.port) || a.window_port == 8765 {
                    eprintln!("--window-port must differ from the engine ports");
                    return 1;
                }
                match window::WindowPrompter::start(a.window_port, a.sfx_dir.clone(), a.mute_sfx) {
                    Ok(w) => {
                        println!("Walkthrough window: {}", w.url);
                        if !a.no_open {
                            w.open();
                        }
                        Box::new(w)
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                }
            }
            PromptKind::Popup => {
                if let Err(e) = std::fs::create_dir_all(&evidence) {
                    eprintln!("evidence folder: {e}");
                    return 1;
                }
                gate_tool = Some(file_dir.join("..").join("nick-pc").join("nick-gate.ps1"));
                Box::new(PopupPrompter::new(file_dir.join("ask.ps1"), a.sfx_dir.clone(), evidence.clone(), a.mute_sfx))
            }
        }
    };

    // Ctrl-C (or closing the console) blacks out and stops the server before exiting.
    let _ = ctrlc::set_handler(|| {
        runner::emergency_stop();
        eprintln!("\nInterrupted: blacked out and stopped the server. Turn BOTH keys OFF and press the E-stop in.");
        std::process::exit(130);
    });

    let settings = Settings {
        mode,
        port: a.port,
        osc_port: a.osc_port,
        server_bin,
        answer_timeout: Duration::from_secs(a.answer_timeout_sec),
        evidence,
        camera_script: a.camera_script.clone(),
        camera_exposure_ms: a.camera_exposure_ms,
        camera_tool: a.camera_script.clone().unwrap_or_else(|| file_dir.join("camera-check.ps1")),
        gate_tool,
        sfx_dir: a.sfx_dir.clone(),
        camwatch_log: a.camwatch_log.clone(),
        cam_url: a.cam_url.clone(),
        no_cam: a.no_cam,
        lock_dir,
        clips: a.clips.clone(),
    };
    let runner = match Runner::new(wt, settings, prompter) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    match runner.run() {
        Outcome::Passed => 0,
        Outcome::Stopped(_) => 2,
    }
}
