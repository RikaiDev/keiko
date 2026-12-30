use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn run(root: &Path, arg: &str, mut e: Value) -> Value {
    let mut c = Command::new(env!("CARGO_BIN_EXE_keiko"));
    c.arg(arg)
        .env("HOME", root)
        .env("CODEX_THREAD_ID", "session")
        .current_dir(root);
    e["session_id"] = json!("session");
    e["cwd"] = json!(root);
    let mut p = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin
        .take()
        .unwrap()
        .write_all(e.to_string().as_bytes())
        .unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn urgent_interrupt_and_question_preserve_the_original_clock() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let ask = |s: &str| {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"UserPromptSubmit","prompt":s}),
        )
    };
    let status = || run(root, "focus", json!({}));
    assert_eq!(status()["observed"], false);
    ask("start task: private-marker");
    let mut start = status()["queue"]["active"].clone();
    assert_eq!(start["query_seen"], false);
    start["query_seen"] = json!(true);
    assert!(ask("status?").to_string().contains("Answer the question"));
    assert_eq!(ask("status?"), json!({}));
    assert_eq!(status()["queue"]["active"], start);
    assert!(
        ask("urgent: restore access")
            .to_string()
            .contains("urgent task")
    );
    assert_eq!(ask("urgent: restore access"), json!({}));
    ask("start task: later");
    assert_eq!(status()["queue"]["waiting"][0], start);
    assert!(ask("resume previous task").to_string().contains("Resume"));
    assert_eq!(status()["queue"]["active"], start);
    assert!(status()["mean_confirmed_resume_ms"].is_null());
    ask("start task: private-marker");
    assert!(status()["mean_confirmed_resume_ms"].is_number());
    assert_eq!(status()["queue"]["interruptions"], 1);
    assert!(!status().to_string().contains("private-marker"));
    ask("close current task");
    assert_eq!(status()["queue"]["waiting"], json!([]));
    ask("close current task");
    assert!(status()["queue"]["active"].is_null());
}

#[test]
fn failed_and_repeated_plan_updates_do_not_switch_focus() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let status = || run(root, "focus", json!({}));
    let plan = |name: &str, state: &str, ok: bool| {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"PostToolUse","tool_name":"update_plan","tool_input":{"plan":[{"step":name,"status":state}]},"tool_response":{"success":ok}}),
        )
    };
    plan("primary", "in_progress", true);
    let first = status()["queue"]["active"].clone();
    plan("[urgent] incident", "in_progress", false);
    assert_eq!(status()["queue"]["active"], first);
    plan("[urgent] incident", "in_progress", true);
    plan("[urgent] incident", "in_progress", true);
    assert_eq!(status()["queue"]["interruptions"], 1);
    let back = plan("[urgent] incident", "completed", true);
    assert!(back.to_string().contains("Resume"));
    assert_eq!(status()["queue"]["active"], first);
    assert_eq!(status()["queue"]["returns"], 1);
    plan("[urgent] incident", "completed", true);
    assert_eq!(status()["queue"]["returns"], 1);
    let compact = run(root, "codex-hook", json!({"hook_event_name":"PostCompact"}));
    assert!(
        compact["systemMessage"]
            .as_str()
            .unwrap()
            .contains("Resume")
    );
}
