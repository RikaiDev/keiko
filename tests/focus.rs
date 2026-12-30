use serde_json::{Value, json};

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
