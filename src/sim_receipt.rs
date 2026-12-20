//! T168 simulator slice. Only the native simulator sets LL_SESSION and the
//! supervisor exit path. Never wait for storage on a live control thread.
use crate::events::EventSource;
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    sync::{mpsc, OnceLock},
    time::Duration,
};

type Flush = mpsc::Sender<()>;
static WRITER: OnceLock<mpsc::SyncSender<Result<Value, Flush>>> = OnceLock::new();
static DROPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn location() -> Option<(u64, PathBuf)> {
    let session = std::env::var("LL_SESSION").ok()?.parse::<u64>().ok()?;
    let exit = PathBuf::from(std::env::var_os("LASERCUBE_EXIT_RECORD")?);
    Some((
        session,
        exit.parent()?
            .join("verification")
            .join(format!("sim-{session}.jsonl")),
    ))
}

pub fn start(config: &crate::safety::SafetyConfig) {
    let Some((session, path)) = location() else {
        return;
    };
    let (tx, rx) = mpsc::sync_channel::<Result<Value, Flush>>(512);
    let header = json!({"session_start_ms":session,"revision":env!("LL_BUILD"),"mode":"simulator","safety":config});
    let worker = std::thread::Builder::new()
        .name("sim-receipt".into())
        .spawn(move || {
            if let Err(e) = write_receipt(path, header, rx) {
                log::warn!("Simulator receipt unavailable: {e}");
            }
        });
    if worker.is_ok() {
        let _ = WRITER.set(tx);
    }
}

fn write_receipt(
    path: PathBuf,
    header: Value,
    rx: mpsc::Receiver<Result<Value, Flush>>,
) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().expect("receipt directory"))?;
    let mut out = OpenOptions::new().create_new(true).write(true).open(path)?;
    writeln!(out, "{header}")?;
    for item in rx {
        match item {
            Ok(row) => writeln!(out, "{row}")?,
            Err(ack) => {
                let dropped = DROPPED.load(std::sync::atomic::Ordering::Relaxed);
                writeln!(out, "{}", json!({"dropped": dropped}))?;
                out.flush()?;
                let _ = ack.send(());
            }
        }
    }
    Ok(())
}

pub fn label(kind: &str, msg: &str) -> Option<&'static str> {
    match kind {
        "state" if msg == "LASER ON" => Some("laser_on"),
        "state" if msg.starts_with("ARMED (") || msg.starts_with("ARM pressed while ") => {
            Some("arm")
        }
        "state" if msg.starts_with("LASER ON refused") => Some("refused"),
        "blackout" if msg.starts_with("Blackout: Watchdog timeout") => Some("watchdog"),
        "blackout" => Some("blackout"),
        "blind" if msg.starts_with("Blind applied:") => Some("apply"),
        "blind" if msg.starts_with("Blind on:") => Some("blind"),
        "blind" if msg.starts_with("Blind off:") => Some("discard"),
        "clip" => Some("clip"),
        "cue" => Some("cue"),
        _ => None,
    }
}

pub fn event(source: EventSource, kind: &str, message: &str, ms: u64) {
    if let Some(tx) = WRITER.get() {
        if let Some(action) = label(kind, message) {
            if tx
                .try_send(Ok(json!({"ms":ms,"source":source,"action":action})))
                .is_err()
            {
                DROPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
}

pub fn flush() {
    if let Some(tx) = WRITER.get() {
        let (ack, rx) = mpsc::channel();
        if tx.try_send(Err(ack)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_millis(250));
        }
    }
}

pub fn finish(record: &mut Value) {
    if let Some((session, path)) = location() {
        record["session_start_ms"] = json!(session);
        record["revision"] = json!(env!("LL_BUILD"));
        if let Ok(mut f) = OpenOptions::new().append(true).open(path) {
            if let Err(e) = writeln!(f, "{}", json!({"end":record})) {
                log::warn!("Simulator receipt summary unavailable: {e}");
            }
        }
    }
}

#[test]
fn never_reports_an_activation_from_a_refusal_or_disarmed_message() {
    assert_eq!(label("engine", "Started · DISARMED"), None);
    assert_eq!(
        label("state", "LASER ON refused: output is DISARMED"),
        Some("refused")
    );
    assert_eq!(label("state", "LASER ON"), Some("laser_on"));
    assert_eq!(
        label("blackout", "Blackout · was LASER ON"),
        Some("blackout")
    );
}
