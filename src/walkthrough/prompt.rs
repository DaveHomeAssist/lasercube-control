//! How a prompt reaches the operator: Windows pop-up, terminal, or automatic.
//!
//! Every prompter is non-blocking (`begin` then `poll`) so the runner can keep
//! the UI heartbeat alive and enforce the answer timeout while it waits.

use super::view::PromptView;
use std::io::BufRead;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// The operator's answer to one prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// YES (or OK on an OK-only prompt).
    Yes,
    /// NO / BLACKOUT: the run stops.
    No,
    /// "I DON'T SEE ANYTHING": only offered by `find_light` prompts (`PromptView::third`).
    Unseen,
}

/// What a prompter may want to know before the first prompt.
#[derive(Clone, Debug, serde::Serialize)]
pub struct RunInfo {
    pub title: String,
    pub live: bool,
    /// The engine's HTTP port (a window's BLACKOUT posts `/api/blackout` there directly);
    /// 0 for a `--port 0` run until `Prompter::engine_port` passes the real one.
    pub engine_port: u16,
    /// Stage names in order with how many prompts each has.
    pub stages: Vec<(String, usize)>,
}

pub trait Prompter {
    fn setup(&mut self, _info: &RunInfo) {}
    /// The engine's HTTP port once its server is starting. A `--port 0` run
    /// only learns it then (`RunInfo::engine_port` is 0 until this call).
    fn engine_port(&mut self, _port: u16) {}
    /// True once the operator pressed BLACKOUT outside a prompt (the run must stop).
    fn aborted(&self) -> bool {
        false
    }
    /// The run is over (`why` is the final reason).
    fn end(&mut self, _why: &str, _passed: bool) {}
    /// Show a prompt. The view carries both the structured status (for a rich
    /// window) and the rendered plain-text body (for pop-ups and terminals).
    fn begin(&mut self, view: &PromptView) -> Result<(), String>;
    /// The answer once given, `None` while waiting. `Unseen` only when the view offered `third`.
    fn poll(&mut self) -> Option<Answer>;
    /// Close a prompt that timed out.
    fn cancel(&mut self);
    /// Play a cue outside a prompt (blackout, watchdog beat).
    fn play(&mut self, cue: &str);
    fn label(&self) -> &'static str;
}

/// Dry runs only: answers Yes after `delay`, No at one chosen prompt, and
/// "I don't see anything" at chosen prompts that offer it.
pub struct AutoPrompter {
    pub delay: Duration,
    pub no_at: Option<usize>,
    pub unseen_at: Vec<usize>,
    started: Option<(Instant, usize, bool)>,
}

impl AutoPrompter {
    pub fn new(delay: Duration, no_at: Option<usize>, unseen_at: Vec<usize>) -> Self {
        AutoPrompter { delay, no_at, unseen_at, started: None }
    }
}

impl Prompter for AutoPrompter {
    fn begin(&mut self, view: &PromptView) -> Result<(), String> {
        self.started = Some((Instant::now(), view.popup_no, view.third.is_some()));
        Ok(())
    }
    fn poll(&mut self) -> Option<Answer> {
        let (t, n, third) = self.started?;
        if t.elapsed() < self.delay {
            return None;
        }
        self.started = None;
        Some(if self.no_at == Some(n) {
            Answer::No
        } else if third && self.unseen_at.contains(&n) {
            Answer::Unseen
        } else {
            Answer::Yes
        })
    }
    fn cancel(&mut self) {
        self.started = None;
    }
    fn play(&mut self, _: &str) {}
    fn label(&self) -> &'static str {
        "auto-confirm"
    }
}

/// Prompts in the terminal; type y / n (Enter alone means No).
pub struct TerminalPrompter {
    rx: Receiver<String>,
    ok_only: bool,
    third: bool,
    mute: bool,
}

impl TerminalPrompter {
    pub fn new(mute: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        TerminalPrompter { rx, ok_only: false, third: false, mute }
    }
}

impl Prompter for TerminalPrompter {
    fn begin(&mut self, view: &PromptView) -> Result<(), String> {
        while self.rx.try_recv().is_ok() {} // drop type-ahead: every answer must be fresh
        self.ok_only = view.ok_only;
        self.third = view.third.is_some();
        self.play(&view.cue);
        println!("\n==== {} ====\n{}", view.title, view.body);
        println!(
            "{}",
            if view.ok_only {
                "[press Enter for OK]"
            } else if self.third {
                "[y = YES, u = I DON'T SEE ANYTHING, anything else = NO / STOP]"
            } else {
                "[y = YES, anything else = NO / STOP]"
            }
        );
        Ok(())
    }
    fn poll(&mut self) -> Option<Answer> {
        let line = self.rx.try_recv().ok()?;
        let a = line.trim().to_ascii_lowercase();
        Some(if self.ok_only || a == "y" || a == "yes" {
            Answer::Yes
        } else if self.third && a == "u" {
            Answer::Unseen
        } else {
            Answer::No
        })
    }
    fn cancel(&mut self) {
        println!("(no answer in time: treated as NO)");
    }
    fn play(&mut self, cue: &str) {
        if !self.mute && cue != "none" {
            print!("\x07");
        }
    }
    fn label(&self) -> &'static str {
        "terminal"
    }
}

/// Top-most Windows pop-ups through `ask.ps1` (PowerShell + WinForms), with SFX.
pub struct PopupPrompter {
    pub asker: PathBuf,
    pub sfx_dir: Option<PathBuf>,
    pub work_dir: PathBuf,
    pub mute: bool,
    child: Option<Child>,
    ans: PathBuf,
}

impl PopupPrompter {
    pub fn new(asker: PathBuf, sfx_dir: Option<PathBuf>, work_dir: PathBuf, mute: bool) -> Self {
        let ans = work_dir.join("ask-ans.txt");
        PopupPrompter { asker, sfx_dir, work_dir, mute, child: None, ans }
    }

    fn base_cmd(&self, cue: &str) -> Command {
        let mut c = Command::new("powershell.exe");
        // Hidden from the start so no console window flashes; ask.ps1 spends the
        // hidden flag on its own console, then shows its form normally.
        c.args(["-NoProfile", "-STA", "-WindowStyle", "Hidden", "-ExecutionPolicy", "Bypass", "-File"]);
        c.arg(&self.asker);
        c.arg("-Cue").arg(if self.mute { "none" } else { cue });
        if let Some(d) = &self.sfx_dir {
            c.arg("-SfxDir").arg(d);
        }
        c
    }
}

impl Prompter for PopupPrompter {
    fn begin(&mut self, view: &PromptView) -> Result<(), String> {
        let msg = self.work_dir.join("ask-msg.txt");
        let _ = std::fs::remove_file(&self.ans);
        // The structured view sits next to the text, for a richer window to read.
        let _ = std::fs::write(self.work_dir.join("ask-view.json"), serde_json::to_vec_pretty(view).unwrap_or_default());
        // UTF-8 with BOM so Windows PowerShell 5 reads the header symbols correctly.
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(view.body.replace('\n', "\r\n").as_bytes());
        std::fs::write(&msg, bytes).map_err(|e| format!("write {}: {e}", msg.display()))?;
        let mut c = self.base_cmd(&view.cue);
        c.arg("-MsgFile").arg(&msg).arg("-AnsFile").arg(&self.ans).arg("-Title").arg(&view.title);
        if view.ok_only {
            c.arg("-OkOnly");
        }
        if let Some(t) = &view.third {
            c.arg("-ThirdLabel").arg(t);
        }
        self.child = Some(c.spawn().map_err(|e| format!("could not start the pop-up ({}): {e}", self.asker.display()))?);
        Ok(())
    }
    fn poll(&mut self) -> Option<Answer> {
        let text = std::fs::read_to_string(&self.ans).ok()?;
        let a = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if a.is_empty() {
            return None; // file created but not written yet
        }
        if let Some(mut c) = self.child.take() {
            let _ = c.wait();
        }
        Some(match a {
            "Yes" | "OK" => Answer::Yes,
            "Unseen" => Answer::Unseen,
            _ => Answer::No,
        })
    }
    fn cancel(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    fn play(&mut self, cue: &str) {
        if self.mute || cue == "none" {
            return;
        }
        let mut c = self.base_cmd(cue);
        c.arg("-PlayOnly");
        let _ = c.spawn(); // fire and forget: never delays a blackout
    }
    fn label(&self) -> &'static str {
        "pop-up"
    }
}

impl Drop for PopupPrompter {
    fn drop(&mut self) {
        self.cancel();
    }
}
