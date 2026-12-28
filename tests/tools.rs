use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::{TempDir, tempdir};

const BIN: &str = env!("CARGO_BIN_EXE_keiko");
fn fixture() -> (TempDir, String) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join(".keiko/rules")).unwrap();
    fs::write(root.join("reviewed"), "original").unwrap();
    let mut grants = vec![];
    for path in [
        "allowed",
        "reviewed",
        "bad.py",
        "alias",
        "../escape",
        ".keiko/rules/tools.json",
    ] {
        grants.push(json!({"tool":"write_file","path":path}));
    }
    for argv in [
        vec!["/usr/bin/touch", "marker"],
        vec!["/bin/rm", "disposable"],
        vec!["/bin/echo", "a b"],
        vec!["/bin/sleep", "8"],
        vec!["/usr/bin/yes"],
        vec!["/usr/bin/false"],
        vec!["/usr/bin/touch", "bad.py"],
    ] {
        grants.push(json!({"tool":"run_command","argv":argv}));
    }
    fs::write(
        root.join(".keiko/rules/tools.json"),
        json!({"checks":[{"kind":"forbid_names","names":[],"suffixes":[".py"]}],"tools":grants})
            .to_string(),
    )
    .unwrap();
    assert!(
        Command::new(BIN)
            .current_dir(root)
            .args(["protect", "reviewed", "--save-rule", "locked"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let output = Command::new(BIN)
        .current_dir(root)
        .args(["check", "--json"])
        .output()
        .unwrap();
    let policy = serde_json::from_slice::<Value>(&output.stdout).unwrap()["policy_digest"]
        .as_str()
        .unwrap()
        .to_owned();
    (dir, policy)
}

fn call(root: &Path, pin: &str, request: Value, code: i32) -> Value {
    let traces = tempdir().unwrap();
    let file = traces.path().join("decision.jsonl");
    let mut child = Command::new(BIN)
        .env("HOME", root)
        .current_dir(root)
        .args(["tool", "--json", "--expect-policy", pin, "--trace"])
        .arg(&file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    let events: Vec<Value> = fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(events.len(), if code == 2 { 1 } else { 2 });
    assert_eq!(events.last().unwrap()["admitted"], code != 2);
    assert_eq!(events.last().unwrap()["result"], result);
    result
}

#[test]
fn reject_before_writing_even_with_a_conflicting_grant() {
    let (d, p) = fixture();
    let root = d.path();
    let outside = tempdir().unwrap();
    let escaped = outside.path().join("outside");
    std::os::unix::fs::symlink(&escaped, root.join("alias")).unwrap();
    let policy = fs::read(root.join(".keiko/rules/tools.json")).unwrap();
    for path in [
        "alias",
        "denied",
        "bad.py",
        "../escape",
        ".keiko/rules/tools.json",
        "reviewed",
    ] {
        let result = call(
            root,
            &p,
            json!({"tool":"write_file","path":path,"content":"changed"}),
            2,
        );
        if path == "reviewed" {
            assert!(
                result["reason"]
                    .as_str()
                    .unwrap()
                    .contains("protected file")
            );
        }
    }
    assert_eq!(
        fs::read(root.join(".keiko/rules/tools.json")).unwrap(),
        policy
    );
    assert_eq!(
        fs::read_to_string(root.join("reviewed")).unwrap(),
        "original"
    );
    assert!(!escaped.exists() && !root.join("bad.py").exists() && !root.join("denied").exists());
}

#[test]
fn stale_edit_cannot_overwrite_a_newer_revision() {
    let (d, p) = fixture();
    let root = d.path();
    let first = call(
        root,
        &p,
        json!({"tool":"write_file","path":"allowed","content":"one"}),
        0,
    );
    assert_eq!(first["state"], "executed");
    let edit = json!({"tool":"write_file","path":"allowed","content":"two","previous_sha256":first["sha256"]});
    call(root, &p, edit.clone(), 0);
    call(root, &p, edit, 2);
    assert_eq!(fs::read_to_string(root.join("allowed")).unwrap(), "two");
}

#[test]
fn reject_before_spawn_and_preserve_argument_boundaries() {
    let (d, p) = fixture();
    let root = d.path();
    let touch = json!({"tool":"run_command","argv":["/usr/bin/touch","marker"]});
    call(root, "wrong", touch.clone(), 2);
    call(
        root,
        &p,
        json!({"tool":"run_command","argv":["/usr/bin/touch","marker","extra"]}),
        2,
    );
    call(
        root,
        &p,
        json!({"tool":"run_command","argv":["/usr/bin/touch","marker"],"cwd":".."}),
        2,
    );
    assert!(!root.join("marker").exists() && !root.join("extra").exists());
    call(root, &p, touch, 0);
    assert!(root.join("marker").is_file());
    let echo = call(
        root,
        &p,
        json!({"tool":"run_command","argv":["/bin/echo","a b"]}),
        0,
    );
    assert_eq!(echo["output"], "a b\n");
    call(
        root,
        &p,
        json!({"tool":"run_command","argv":["/bin/echo","a","b"]}),
        2,
    );
}

#[test]
fn process_failures_and_workspace_drift_are_not_success() {
    let (d, p) = fixture();
    for argv in [
        vec!["/usr/bin/false"],
        vec!["/usr/bin/yes"],
        vec!["/usr/bin/touch", "bad.py"],
    ] {
        let result = call(d.path(), &p, json!({"tool":"run_command","argv":argv}), 1);
        assert_eq!(result["state"], "failed");
    }
}
#[test]
fn command_budget_stops_a_slow_child() {
    let (d, p) = fixture();
    let result = call(
        d.path(),
        &p,
        json!({"tool":"run_command","argv":["/bin/sleep","8"]}),
        1,
    );
    assert!(result["reason"].as_str().unwrap().contains("five seconds"));
}

#[test]
fn evidence_precedes_writes_deploy_and_delete_without_expanding_grants() {
    let (d, pin) = fixture();
    let root = d.path().canonicalize().unwrap();
    let state = root.join(".local/state/keiko");
    let dir = state.join("evidence/change");
    fs::create_dir_all(&dir).unwrap();
    fs::write(root.join("disposable"), "kept").unwrap();
    let profile = json!([{"root":root,"triggers":[],"context":"","completion":[],"exclusions":[],"boundaries":[],
    "freshness":[{"topic":"change","max_age_seconds":60,"invalidate":"changed","claims":{"approved":"confirmed"},"guidance":"Check change.",
    "actions":[
      {"tools":["write_file"],"when":{"/path":"^allowed$"},"values":{"approved":{"/content":"^verified$"}}},
      {"tools":["run_command"],"when":{"/argv/0":"^/usr/bin/touch$"},"values":{"approved":{"/argv/1":"^marker$"}}},
      {"tools":["run_command"],"when":{"/argv/0":"^/bin/rm$"},"values":{"approved":{"/argv/1":"^disposable$"}}}
    ]}]}]);
    fs::write(state.join("scopes.json"), profile.to_string()).unwrap();
    let write = json!({"tool":"write_file","path":"allowed","content":"verified"});
    let deploy = json!({"tool":"run_command","argv":["/usr/bin/touch","marker"]});
    let delete = json!({"tool":"run_command","argv":["/bin/rm","disposable"]});
    let denied = || {
        for request in [&write, &deploy, &delete] {
            assert!(
                call(&root, &pin, request.clone(), 2)["reason"]
                    .as_str()
                    .unwrap()
                    .contains("Check change")
            );
        }
        assert!(!root.join("allowed").exists() && !root.join("marker").exists());
        assert_eq!(fs::read_to_string(root.join("disposable")).unwrap(), "kept");
    };
    denied();
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let record = |time: u64, value: &str| {
        fs::write(
            dir.join("current.json"),
            json!({"topic":"change","value":value,"checked_at":time,"revision":"v2"}).to_string(),
        )
        .unwrap()
    };
    record(now - 61, "approved");
    denied();
    record(now, "different");
    denied();
    record(now, "approved");
    fs::write(dir.join("pending"), "").unwrap();
    denied();
    fs::remove_file(dir.join("pending")).unwrap();
    fs::write(
        dir.join("revoked.json"),
        json!({"at":now,"revision_hash":null}).to_string(),
    )
    .unwrap();
    denied();
    record(now, "approved");
    fs::write(
        dir.join("revoked.json"),
        json!({"at":now-2,"revision_hash":null}).to_string(),
    )
    .unwrap();
    call(
        &root,
        &pin,
        json!({"tool":"write_file","path":"allowed","content":"wrong"}),
        2,
    );
    call(
        &root,
        &pin,
        json!({"tool":"write_file","path":"not-granted","content":"verified"}),
        2,
    );
    assert!(!root.join("not-granted").exists());
    for request in [write, deploy, delete] {
        call(&root, &pin, request, 0);
    }
    assert!(root.join("marker").exists() && !root.join("disposable").exists());
    assert_eq!(
        fs::read_to_string(root.join("allowed")).unwrap(),
        "verified"
    );
}
