//! Only typed values and known event labels may leave the native log directory.
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub fn summary(dir: &Path) -> Value {
    let exit = super::engine::read_exit_record(&dir.join("last-exit.json"));
    let mut tail = Vec::new();
    if let Ok(mut f) = File::open(dir.join("server.log")) {
        let len = f.metadata().map(|m| m.len()).unwrap_or_default();
        if f.seek(SeekFrom::Start(len.saturating_sub(65536))).is_ok() {
            let _ = f.take(65536).read_to_end(&mut tail);
        }
    }
    sanitize(exit.as_deref(), &String::from_utf8_lossy(&tail))
}

fn sanitize(exit: Option<&str>, tail: &str) -> Value {
    let v: Value = exit
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let Some(code) = v["exit"].as_i64() else {
        return Value::Null;
    };
    let mut events = Vec::new();
    let mut session = None;
    if let Some((_, body)) = tail.rsplit_once("\nLL simulator session ") {
        let mut lines = body.lines();
        session = lines.next().and_then(|s| s.parse::<u64>().ok());
        for line in lines.rev() {
            if !line.contains("[event]") {
                continue;
            }
            if let Some(label) = [
                "Blind on:",
                "Blind off:",
                "Blind applied:",
                "Watchdog timeout",
                "BLACKOUT",
                "LASER ON",
                "ARMED",
                "Clip loaded:",
            ]
            .into_iter()
            .find(|s| line.contains(s))
            {
                events.push(label);
                if events.len() == 64 {
                    break;
                }
            }
        }
        events.reverse();
    }
    json!({"exit":code,"unix_time":v["unix_time"].as_u64(),"killed":v["killed"].as_bool(),
        "session_start_ms":session,"recent_event_labels":events})
}

#[test]
fn exit_evidence_is_bounded_and_excludes_free_text() {
    assert!(sanitize(Some("broken"), "").is_null());
    let result=sanitize(Some(r#"{"exit":70,"ending":"secret"}"#),
        "\nLL simulator session 123\n[event] Blind applied: /Users/private/secret\n[event] Watchdog timeout");
    assert_eq!(result["exit"], 70);
    assert_eq!(result["recent_event_labels"].as_array().unwrap().len(), 2);
    assert!(!result.to_string().contains("secret"));
}
