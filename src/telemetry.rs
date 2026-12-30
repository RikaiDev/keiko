//! Optional metadata only. Logging must never change a native decision.
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::Write,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub fn handle(agy: bool) -> Result<Value> {
    let start = Instant::now();
    let event = if agy {
        super::read_event()
    } else {
        crate::native_event::read(std::io::stdin().lock())
    };
    let mut session = None;
    let mut kind = "unknown".to_owned();
    let result = event.and_then(|v: Value| {
        session = v[if agy { "conversationId" } else { "session_id" }]
            .as_str()
            .map(|s| crate::trace::digest(s.as_bytes()));
        if let Some(
            name @ ("Stop" | "PostInvocation" | "UserPromptSubmit" | "PreToolUse" | "PostToolUse"
            | "PostCompact" | "SessionStart"),
        ) = v[if agy {
            "hookEventName"
        } else {
            "hook_event_name"
        }]
        .as_str()
        {
            kind = name.into();
        }
        if agy {
            crate::agy_hook::handle(v)
        } else {
            crate::codex::handle(v)
        }
    });
    let (action, bytes) = match &result {
        Err(_) => ("fault", 0),
        Ok(v) if v == &json!({}) => ("quiet", 0),
        Ok(v) => {
            let action = if v["terminationBehavior"] == "terminate"
                || v["hookSpecificOutput"]["permissionDecision"] == "deny"
            {
                "deny"
            } else if v["decision"] == "block"
                || v["decision"] == "continue"
                || v["terminationBehavior"] == "force_continue"
            {
                "revise"
            } else {
                "notice"
            };
            (action, v.to_string().len())
        }
    };
    let _ = append(
        json!({"host":if agy {"agy"} else {"codex"},"session":session,"event":kind,"action":action,"elapsed_us":start.elapsed().as_micros(),"reply_bytes":bytes}),
    );
    result
}

pub fn append(mut row: Value) -> Result<()> {
    let path = crate::scope::home()?.join("hook-events.jsonl");
    let meta = path.symlink_metadata()?;
    if meta.is_file() && meta.len() < 4 * 1024 * 1024 {
        row["at_ms"] = json!(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis());
        let mut line = serde_json::to_vec(&row)?;
        line.push(b'\n');
        OpenOptions::new()
            .append(true)
            .open(path)?
            .write_all(&line)?;
    }
    Ok(())
}
