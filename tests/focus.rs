use serde_json::{Value, json};

#[test]
fn recovery_separates_retired_work_and_resumes_only_the_active_goal() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let hook = |e| run(root, "codex-hook", e);
    let ask = |s: &str| hook(json!({"hook_event_name":"UserPromptSubmit","prompt":s}));
    let start = |source: &str| hook(json!({"hook_event_name":"SessionStart","source":source}));
    let read =
        || hook(json!({"hook_event_name":"PostToolUse","tool_name":"Read","tool_response":"ok"}));
    assert_eq!(start("compact"), json!({}));
    ask("start task: #71 v1.2.3 private-marker");
    ask("start task: #72 v1.2.4 make quality");
    ask("close current task");
    hook(json!({"hook_event_name":"PostCompact"}));
    let report = start("compact");
    let h = &report["hookSpecificOutput"];
    assert_eq!(h["hookEventName"], "SessionStart");
    let text = h["additionalContext"].as_str().unwrap();
    assert!(
        text.contains("Active #72 v1.2.4")
            && text.contains("Closed in schedule: #71 v1.2.3 (user)")
    );
    assert!(text.contains("outstanding required commands") && !text.contains("private-marker"));
    assert_eq!(read(), json!({}));
    assert_eq!(start("startup"), json!({}));
    assert_eq!(start("fork"), json!({}));
    assert_eq!(start("resume"), report);
    hook(json!({"hook_event_name":"PostCompact"}));
    assert!(read().to_string().contains("Active #72"));
    assert_eq!(read(), json!({}));
    ask("close current task");
    assert!(!start("resume").to_string().contains("Active #"));
    ask("start task: #71 v1.2.3 private-marker");
    let state = run(root, "focus", json!({}));
    assert_eq!(
        state["queue"]["recovery"]["closed"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(state["discovered"]["issue_number"], 71);
    assert!(!state.to_string().contains("private-marker"));
}

#[test]
fn stale_plan_update_does_not_reopen_a_completed_step() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let plan = |state: &str| {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"PostToolUse","tool_name":"update_plan",
        "tool_input":{"plan":[{"step":"closed-marker","status":state}]},"tool_response":{"success":true}}),
        )
    };
    plan("in_progress");
    plan("completed");
    plan("in_progress");
    let s = run(root, "focus", json!({}));
    assert!(s["queue"]["active"].is_null());
    assert_eq!(s["queue"]["recovery"]["closed"][0]["by_plan"], true);
    assert_eq!(s["delivery"]["pending_record"], false);
    run(
        root,
        "codex-hook",
        json!({"hook_event_name":"UserPromptSubmit","prompt":"start task: closed-marker"}),
    );
    plan("in_progress");
    assert_eq!(run(root, "focus", json!({}))["delivery"]["open_steps"], 1);
    assert!(!s.to_string().contains("closed-marker"));
}

#[test]
fn process_recovery_is_scoped_and_never_confers_acceptance() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    run(
        root,
        "codex-hook",
        json!({"hook_event_name":"UserPromptSubmit","prompt":"start task: publish"}),
    );
    let observe = |id: &str, cmd: &str, code: i32| {
        run(
            root,
            "codex-hook",
            json!({
        "hook_event_name":"PostToolUse","tool_name":"exec_command","tool_use_id":id,
        "tool_input":{"cmd":cmd},"tool_response":{"exit_code":code}}),
        )
    };
    observe("a", "cargo test", 1);
    observe("a", "cargo test", 1);
    observe("b", "cargo test", 1);
    observe("c", "cargo test || true", 0);
    observe("d", "cargo test other", 0);
    let metrics = || run(root, "focus", json!({}));
    assert_eq!(metrics()["check_commands"]["recoveries"], 0);
    observe("e", "cargo test", 0);
    observe("f", "cargo test", 1);
    let r = metrics();
    assert_eq!(r["check_commands"]["recoveries"], 1);
    assert_eq!(r["check_commands"]["repeated_failures"], 1);
    assert_eq!(r["check_commands"]["regressions"], 1);
    assert_eq!(r["check_commands"]["last_failed_commands"], 1);
    assert_eq!(r["acceptance"]["configured"], false);
}

#[test]
fn scoped_acceptance_tracks_recovery_regression_and_ambiguity() {
    use sha2::{Digest, Sha256};
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let dir = root.join(".local/state/keiko");
    std::fs::create_dir_all(&dir).unwrap();
    let cmd = "probe active";
    let hash = format!("{:x}", Sha256::digest(cmd.as_bytes()));
    let configure = |expected: &str| {
        let config = json!([{"root":root.canonicalize().unwrap(),"task":"publish","checks":{
            "version":{"commands":[hash],"capture":"version=(v[0-9]+)","expected":expected,"ttl_seconds":600},
            "health":{"commands":[hash],"capture":"health=(ok|bad)","expected":"ok","ttl_seconds":600}}}]);
        std::fs::write(dir.join("focus-checks.json"), config.to_string()).unwrap();
    };
    configure("v2");
    let ask = |s: &str| {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"UserPromptSubmit","prompt":s}),
        )
    };
    let read = || run(root, "focus", json!({}))["acceptance"]["criteria"].clone();
    let observe = |id: &str, cmd: &str, out: &str, exit: i32| {
        run(
            root,
            "codex-hook",
            json!({
        "hook_event_name":"PostToolUse","tool_name":"exec_command","tool_use_id":id,
        "tool_input":{"cmd":cmd},"tool_response":{"exit_code":exit,"output":out}}),
        )
    };
    ask("start task: publish");
    observe("a", "probe other", "version=v2", 0);
    assert_eq!(read()["version"]["state"], "unobserved");
    let old = "version=v1 health=ok private-marker";
    observe("b", cmd, old, 0);
    observe("b", cmd, old, 0);
    observe("c", cmd, "version=v1 health=ok clock=1234", 0);
    let r = read();
    assert_eq!(r["version"]["state"], "blocked");
    assert_eq!(r["version"]["unchanged"], 1);
    assert_eq!(r["health"]["state"], "met");
    ask("urgent: interruption");
    observe("d", cmd, "version=v2", 0);
    assert!(read().is_null());
    ask("resume previous task");
    assert_eq!(read(), r);
    observe("e", cmd, "version=v2", 1);
    assert_eq!(read()["version"]["state"], "unknown");
    observe("f", cmd, "version=v2 version=v1", 0);
    assert_eq!(read()["version"]["unreadable"], 2);
    observe("g", cmd, "version=v2 health=ok", 0);
    assert_eq!(read()["version"]["recoveries"], 1);
    observe("h", cmd, old, 0);
    assert_eq!(read()["version"]["regressions"], 1);
    run(
        root,
        "codex-hook",
        json!({"hook_event_name":"PostToolUse","tool_name":"exec_command",
        "tool_input":{"cmd":cmd},"tool_response":{"output":"version=v2","exit_code":0,"truncated":true}}),
    );
    assert_eq!(read()["version"]["state"], "unknown");
    observe("i", cmd, "version=v2", 0);
    let state = dir
        .join("focus")
        .read_dir()
        .unwrap()
        .flatten()
        .find(|e| e.file_name() != "update.lock")
        .unwrap()
        .path();
    let mut stored: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    stored["active"]["progress"]["checks"]["version"]["at"] = json!(0);
    std::fs::write(&state, stored.to_string()).unwrap();
    assert_eq!(read()["version"]["state"], "expired");
    configure("v3");
    assert_eq!(read()["version"]["state"], "unobserved");
    for entry in dir.join("focus").read_dir().unwrap() {
        let data = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!data.contains("private-marker") && !data.contains(cmd));
    }
}

#[test]
fn focus_uses_native_pending_readback_without_a_profile() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    run(
        root,
        "codex-hook",
        json!({"hook_event_name":"UserPromptSubmit","prompt":"start task: publish"}),
    );
    let call = |method: &str, version: u32| {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"PostToolUse","tool_name":"http_request",
        "tool_input":{"url":"https://example.invalid/settings","method":method,"json":{"version":version}},
        "tool_response":{"status":200,"json":{"version":version}}}),
        )
    };
    let status = || run(root, "focus", json!({}))["delivery"].clone();
    call("PATCH", 2);
    call("GET", 1);
    assert_eq!(status()["fields_awaiting_readback"], 1);
    call("GET", 2);
    assert_eq!(status()["pending_record"], false);
}

#[test]
fn unlinked_runs_are_reviewable_but_never_force_a_detour() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    run(
        root,
        "codex-hook",
        json!({"hook_event_name":"UserPromptSubmit","prompt":"start task: release"}),
    );
    for (id, paths) in [
        "release.rs\n*** Update File: /Users/gloomcheng/Workspace/RikaiDev/keiko/settings.rs",
        "settings.rs",
        "policy.rs",
        "policy.rs",
        "policy.rs",
        "release.rs",
    ]
    .iter()
    .enumerate()
    {
        let reply = run(
            root,
            "codex-hook",
            json!({"hook_event_name":"PostToolUse","tool_name":"apply_patch","tool_use_id":id.to_string(),"tool_input":{"patch":format!("*** Update File: /Users/gloomcheng/Workspace/RikaiDev/keiko/{paths}")},"tool_response":{"success":true}}),
        );
        assert!(!reply.to_string().contains("Two edits"));
    }
    let data = run(root, "focus", json!({}));
    let writes = &data["writes"];
    assert_eq!(writes["unknown"], 5);
    assert_eq!(writes["primary"], 1);
    assert_eq!(writes["unknown_breakdown"]["partial_primary"], 1);
    assert_eq!(writes["unknown_breakdown"]["prior_coedit_only"], 1);
    assert_eq!(writes["recurrent_unknown_runs"], 1);
    assert_eq!(writes["notices"], 0);
}

#[test]
fn local_aliases_link_topics_to_file_names_without_storing_text() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let dir = root.join(".local/state/keiko");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("focus-terms.json"),
        r#"{"部署":["release","deploy"],"統計":["statistics"]}"#,
    )
    .unwrap();
    for prompt in ["請開始部署", "這版有將統計功能上線了嗎？"] {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"UserPromptSubmit","prompt":prompt}),
        );
    }
    for name in [
        "ops_release.go",
        "statistics/view.ts",
        "statistics/state.ts",
    ] {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"path":name},"tool_response":{"success":true}}),
        );
    }
    let report = run(root, "focus", json!({}));
    assert_eq!(report["writes"]["primary"], 1);
    assert_eq!(report["writes"]["secondary"], 2);
    assert_eq!(report["writes"]["notices"], 1);
    assert!(!report.to_string().contains("statistics"));
}

#[test]
fn separate_confirmed_secondary_writes_from_reads_failures_and_ambiguous_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let status = || run(root, "focus", json!({}));
    let ask = |s: &str| {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"UserPromptSubmit","prompt":s}),
        )
    };
    let edit = |id: &str, path: &str, ok: bool| {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"PostToolUse","tool_name":"Edit","tool_use_id":id,"tool_input":{"file_path":path},"tool_response":{"success":ok}}),
        )
    };
    ask("start task: release");
    ask("dashboard status?");
    edit("a", "dashboard.rs", false);
    run(
        root,
        "codex-hook",
        json!({"hook_event_name":"PostToolUse","tool_name":"Read","tool_input":{"file_path":"dashboard.rs"},"tool_response":{"success":true}}),
    );
    assert!(status()["writes"]["coverage"].is_null());
    edit("b", "release/dashboard.rs", true);
    edit("c", "helpers.rs", true);
    assert_eq!(edit("d", "dashboard.rs", true), json!({}));
    assert_eq!(edit("d", "dashboard.rs", true), json!({}));
    assert!(
        edit("e", "dashboard.rs", true)
            .to_string()
            .contains("Two edits")
    );
    assert_eq!(edit("f", "dashboard.rs", true), json!({}));
    edit("g", "release.rs", true);
    let data = status();
    let v = &data["writes"];
    assert_eq!(v["unknown"], 2);
    assert_eq!(v["secondary"], 3);
    assert_eq!(v["primary"], 1);
    assert_eq!(v["secondary_share"], 0.75);
    assert_eq!(v["notices"], 1);
    assert_eq!(v["returns_after_notice"], 1);
    assert!(!data.to_string().contains("dashboard"));
    ask("Please implement the dashboard.");
    edit("h", "dashboard.rs", true);
    edit("i", "dashboard.rs", true);
    assert_eq!(status()["writes"]["secondary"], 3);
}

#[test]
fn patch_bodies_are_data_and_interruptions_change_the_active_subject() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let ask = |s: &str| {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"UserPromptSubmit","prompt":s}),
        )
    };
    let patch = |path: &str| {
        run(
            root,
            "codex-hook",
            json!({"hook_event_name":"PostToolUse","tool_name":"apply_patch","tool_input":{"patch":format!("*** Begin Patch\n*** Add File: {path}\n+release\n*** End Patch")},"tool_response":"Success. Updated the following files:\nA example"}),
        )
    };
    ask("start task: release");
    ask("start task: dashboard");
    patch("dashboard/view.ts");
    assert!(
        patch("dashboard/graph.ts")
            .to_string()
            .contains("Two edits")
    );
    ask("urgent: dashboard");
    patch("dashboard/urgent.ts");
    let data = run(root, "focus", json!({}));
    assert_eq!(data["writes"]["primary"], 1);
    assert_eq!(data["writes"]["secondary"], 2);
    assert_eq!(data["queue"]["interruptions"], 1);
}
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
        .stdin(if arg == "codex-hook" {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    if arg == "codex-hook" {
        p.stdin
            .take()
            .unwrap()
            .write_all(e.to_string().as_bytes())
            .unwrap();
    }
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
