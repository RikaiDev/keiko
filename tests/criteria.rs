use serde_json::{Value, json};

#[test]
fn plan_completion_cannot_erase_user_criteria() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    fs::write(r.join("Cargo.toml"), "[package]\nname='probe'").unwrap();
    let name = "verify within 15 minutes, use cargo test, do not run make lint";
    start(r, &format!("start task: {name}"));
    let plan = || {
        run(
            r,
            Some(
                json!({"hook_event_name":"PostToolUse","tool_name":"update_plan","tool_input":{"plan":[{"step":name,"status":"completed"}]},"tool_response":{"success":true}}),
            ),
        )
    };
    plan();
    start(r, "urgent: fix outage");
    plan();
    start(r, "resume previous task");
    let s = run(r, None);
    assert_eq!(s["discovered"]["project_candidates"], json!(["cargo test"]));
    assert_eq!(
        s["discovered"]["user"]["required_commands"],
        json!({"cargo test":"unobserved"})
    );
    assert_eq!(s["discovered"]["user"]["within_minutes"], 15);
}
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn run(root: &Path, event: Option<Value>) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_keiko"));
    command
        .current_dir(root)
        .env("HOME", root)
        .env("CODEX_THREAD_ID", "local");
    let out = if let Some(mut e) = event {
        e["cwd"] = json!(root);
        e["session_id"] = json!("local");
        let mut child = command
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
        child.wait_with_output().unwrap()
    } else {
        command.arg("focus").output().unwrap()
    };
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

fn start(root: &Path, prompt: &str) {
    run(
        root,
        Some(json!({"hook_event_name":"UserPromptSubmit","prompt":prompt})),
    );
}
fn tool(root: &Path, cmd: &str, output: Value, exit: i32) -> Value {
    run(
        root,
        Some(
            json!({"hook_event_name":"PostToolUse","tool_name":"exec_command","tool_input":{"cmd":cmd},"tool_response":{"exit_code":exit,"output":output.to_string()}}),
        ),
    )
}
#[test]
fn preserve_the_user_goal_across_conflicting_issue_reads() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    start(
        r,
        "請開始部署 #21，15 分鐘內升級至 v1.2.3，需通過 make quality",
    );
    let status = || run(r, None)["discovered"].clone();
    let view = "gh issue view 21 --json number,body";
    let issue = json!({"number":21,"body":"- [x] within 45 minutes use v1.2.1\n- [x] make lint\n- [ ] private-marker"});
    tool(r, view, issue.clone(), 1);
    tool(r, "gh issue view 1 --json number,body", issue.clone(), 0);
    tool(r, view, json!({"number":2,"body":"wrong"}), 0);
    assert!(status()["first_issue_candidates"].is_null());
    assert!(
        tool(r, view, issue.clone(), 0)
            .to_string()
            .contains("reconcile sources")
    );
    assert_eq!(tool(r, view, issue, 0), json!({}));
    let s = status();
    assert_eq!(s["review_sources"], true);
    assert_eq!(s["user"]["within_minutes"], 15);
    assert_eq!(s["user"]["target_version"], "v1.2.3");
    assert_eq!(s["first_issue_candidates"]["checklist"], 3);
    assert_eq!(s["first_issue_candidates"]["checks"], json!(["make lint"]));
    assert_eq!(s["user"]["required_commands"]["make quality"], "unobserved");
    assert!(!s.to_string().contains("private-marker"));
    tool(r, view, json!({"number":21,"body":"- [x] all complete"}), 0);
    assert_eq!(status()["first_issue_candidates"]["changed"], true);
    assert_eq!(status()["first_issue_candidates"]["minutes"], 45);
    assert_eq!(status()["user"], s["user"]);
}

#[test]
fn checks_are_not_grants_and_subsets_cannot_replace_full_runs() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    fs::write(r.join("Makefile"), "quality:\n\ttouch execution-marker\n").unwrap();
    start(r, "start task: #7 verify with make quality");
    let status = || run(r, None)["discovered"].clone();
    assert_eq!(status()["project_candidates"], json!(["make quality"]));
    tool(
        r,
        "glab issue view 7 --output json",
        json!({"iid":7,"description":"- [x] make quality"}),
        0,
    );
    assert_eq!(status()["first_issue_candidates"]["checklist"], 1);
    tool(r, "make test", json!("passed"), 0);
    assert_eq!(
        status()["user"]["required_commands"]["make quality"],
        "unobserved"
    );
    tool(r, "make quality", Value::Null, 0);
    assert_eq!(
        status()["user"]["required_commands"]["make quality"],
        "exit_zero"
    );
    run(
        r,
        Some(
            json!({"hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"path":"other.rs"},"tool_response":{"success":true}}),
        ),
    );
    assert_eq!(
        status()["user"]["required_commands"]["make quality"],
        "stale"
    );
    fs::write(r.join("Makefile"), "quality:\n\ttrue\n").unwrap();
    tool(r, "make quality", Value::Null, 0);
    assert_eq!(
        status()["user"]["required_commands"]["make quality"],
        "definition_changed"
    );
    assert!(!r.join("execution-marker").exists());
}
