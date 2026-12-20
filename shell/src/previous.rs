//! Export only typed values and known labels. Never read raw server logs.
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub fn summary(dir: &Path) -> Value {
    let exit = super::engine::read_exit_record(&dir.join("last-exit.json"));
    let v: Value = exit
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let Some(code) = v["exit"].as_i64() else {
        return Value::Null;
    };
    let session = v["session_start_ms"].as_u64();
    let mut tail = Vec::new();
    if let Some(id) = session {
        if let Ok(mut f) = File::open(dir.join("verification").join(format!("sim-{id}.jsonl"))) {
            let len = f.metadata().map(|m| m.len()).unwrap_or_default();
            if f.seek(SeekFrom::Start(len.saturating_sub(65536))).is_ok() {
                let _ = f.take(65536).read_to_end(&mut tail);
            }
        }
    }
    let revision = v["revision"]
        .as_str()
        .filter(|s| s.len() <= 40 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    json!({"exit":code,"unix_time":v["unix_time"].as_u64(),"killed":v["killed"].as_bool(),
        "revision":revision,"session_start_ms":session,"receipt_available":!tail.is_empty(),
        "recent_event_labels":sanitize(&String::from_utf8_lossy(&tail))})
}

fn sanitize(tail: &str) -> Vec<Value> {
    let mut events: Vec<_> = tail
        .lines()
        .rev()
        .filter_map(|line| {
            let row: Value = serde_json::from_str(line).ok()?;
            let action = row["action"].as_str()?;
            let source = row["source"].as_str()?;
            if ![
                "ui", "osc", "dmx", "midi", "audio", "timecode", "engine", "watchdog",
            ]
            .contains(&source)
                || ![
                    "laser_on", "arm", "refused", "blackout", "blind", "apply", "discard",
                    "watchdog", "clip", "cue",
                ]
                .contains(&action)
            {
                return None;
            }
            Some(json!({"ms":row["ms"].as_u64()?,"source":source,"action":action}))
        })
        .take(64)
        .collect();
    events.reverse();
    events
}

#[test]
fn exit_evidence_is_bounded_and_excludes_free_text() {
    let row = r#"{"action":"apply","source":"ui","ms":123,"file":"/Users/private/secret"}"#;
    let events = sanitize(&format!(
        "{}\nbroken\n{}",
        (row.to_owned() + "\n").repeat(80),
        row.replace("apply", "secret")
    ));
    assert_eq!(events.len(), 64);
    assert!(!json!(events).to_string().contains("secret"));
}
