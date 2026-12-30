use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn recovery_joins_only_matching_native_events_and_respects_redirection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let log = root.join(".local/state/keiko/hook-events.jsonl");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "").unwrap();
    let cli = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_keiko"));
        c.current_dir(root)
            .env("HOME", root)
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_CONFIG_DIR");
        c
    };
    let hook = |mut e: Value| {
        e["session_id"] = json!("local");
        e["cwd"] = json!(root);
        let mut child = cli()
            .arg("codex-hook")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(e.to_string().as_bytes())
            .unwrap();
        let r = child.wait_with_output().unwrap();
        assert!(r.status.success());
        serde_json::from_slice::<Value>(&r.stdout).unwrap()
    };
    for s in [
        "start task: #31 private-marker",
        "start task: #32 make quality",
        "close current task",
    ] {
        hook(json!({"hook_event_name":"UserPromptSubmit","prompt":s}));
    }
    hook(json!({"hook_event_name":"PostCompact"}));
    let result = hook(json!({"hook_event_name":"SessionStart","source":"compact"}));
    let context = &result["hookSpecificOutput"]["additionalContext"];
    let raw = fs::read_to_string(&log).unwrap();
    assert!(!raw.contains("private-marker") && !raw.contains("Active #"));
    let mut hooks: Vec<Value> = raw
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let t = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).timestamp_millis()
        - 400_000;
    for (i, h) in hooks.iter_mut().enumerate() {
        h["at_ms"] = json!(t + i as i64);
    }
    let mut rows = Vec::new();
    let mut add = |offset: i64, kind: &str, p: Value| {
        let stamp = chrono::DateTime::from_timestamp_millis(t + offset)
            .unwrap()
            .to_rfc3339();
        rows.push(json!({"timestamp":stamp,"type":kind,"payload":p}).to_string());
    };
    let tool = json!({"type":"function_call","call_id":"c","name":"exec_command","arguments":r#"{"cmd":"gh issue view 32"}"#});
    let msg =
        |role: &str, text: Value| json!({"type":"message","role":role,"content":[{"text":text}]});
    let q = msg("assistant", json!("private-marker?"));
    add(-100, "session_meta", json!({"id":"local"}));
    add(-50, "response_item", q.clone());
    add(-10, "response_item", tool.clone());
    add(0, "compacted", json!({}));
    add(10, "response_item", msg("developer", context.clone()));
    add(20, "response_item", tool.clone());
    add(21, "response_item", q);
    let count = json!({"type":"token_count","info":{"total_token_usage":{"total_tokens":12},"last_token_usage":{"input_tokens":10,"cached_input_tokens":4,"output_tokens":2}}});
    add(22, "event_msg", count.clone());
    add(23, "event_msg", count);
    add(24, "response_item", msg("user", json!("redirect")));
    add(25, "response_item", tool);
    add(200_000, "compacted", json!({}));
    let sessions = root.join(".codex/sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::write(sessions.join("rollout-test.jsonl"), rows.join("\n")).unwrap();
    let run = |events: &[Value]| {
        fs::write(
            &log,
            String::from("\n")
                + &events
                    .iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join("\n"),
        )
        .unwrap();
        let out = cli()
            .args(["usage", "--hours", "1", "--json"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(!v.to_string().contains("private-marker"));
        assert_eq!(v["recovery"]["hook_log"], "read");
        v["recovery"]["episodes"].clone()
    };
    let episodes = run(&hooks);
    let e = &episodes[0];
    assert_eq!(e["compact_pair_verified"], true);
    assert_eq!(e["context_observed_before_first_response"], true);
    assert_eq!(e["closed"], true);
    assert_eq!(e["pending_checks"], true);
    assert_eq!(e["first_tool_relation"], "active_issue_read");
    assert_eq!(e["first_tool_ms"], 20);
    assert_eq!(e["exact_repeated_calls"], 1);
    assert_eq!(e["exact_repeated_questions"], 1);
    assert_eq!(e["after"]["uncached_input"], 6);
    assert_eq!(e["after"]["calls"], 1);
    assert_eq!(e["full_windows"], false);
    assert_eq!(episodes[1]["post_observed"], false);
    let file = sessions.join("rollout-test.jsonl");
    fs::write(
        &file,
        rows.join("\n").replace("issue view 32", "issue view 31"),
    )
    .unwrap();
    assert_eq!(run(&hooks)[0]["first_tool_relation"], "closed_issue_read");
    fs::write(&file, rows.join("\n").replace("Active #32", "Active #99")).unwrap();
    assert!(run(&hooks)[0]["context_observed_before_first_response"].is_null());
    let mut isolated = hooks.clone();
    isolated.last_mut().unwrap()["session"] = json!("other");
    assert_eq!(run(&isolated)[0]["session_start_observed"], false);
    for source in [json!("resume"), Value::Null] {
        hooks.last_mut().unwrap()["recovery"]["source"] = source;
        let e = &run(&hooks)[0];
        assert_eq!(e["compact_pair_verified"], false);
        assert!(e["context_emitted"].is_null());
        assert_eq!(e["first_tool_relation"], "unknown");
    }
}
