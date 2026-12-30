use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

fn hook(v: Value) -> Output {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = Command::new(env!("CARGO_BIN_EXE_keiko"))
        .arg("codex-hook")
        .env("HOME", tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&v).unwrap())
        .unwrap();
    p.wait_with_output().unwrap()
}

#[test]
fn media_results_keep_the_normal_text_and_admission_limits() {
    let image = format!("data:image/png;base64,{}", "A".repeat(1_100_000));
    let mut v = json!({"hook_event_name":"PostToolUse","tool_name":"view_image","tool_input":{"path":"private-marker.png"},"tool_response":{"image_url":image}});
    for tool in ["view_image", "mcp__image_gen__imagegen"] {
        v["tool_name"] = json!(tool);
        let result = hook(v.clone());
        assert!(result.status.success(), "{:?}", result.stderr);
        assert_eq!(result.stdout, b"{}\n");
        assert!(result.stderr.is_empty());
    }
    for (field, value) in [
        ("hook_event_name", json!("PreToolUse")),
        ("tool_name", json!("exec_command")),
        ("tool_input", json!({"path":image})),
        ("tool_response", json!({"output":"B".repeat(1_100_000)})),
    ] {
        let mut invalid = v.clone();
        invalid[field] = value;
        let result = hook(invalid);
        assert_eq!(result.status.code(), Some(2));
        assert!(
            String::from_utf8(result.stderr)
                .unwrap()
                .ends_with("text exceeds 1 MiB\n")
        );
    }
}
