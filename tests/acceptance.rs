use serde_json::{Value, json};
use std::{fs, net::TcpListener, path::Path, process::Command};

const BIN: &str = env!("CARGO_BIN_EXE_keiko");

#[test]
fn reviewed_files_and_policy_survive_new_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    contract(root, 200);
    cli(root, &["check"], 2);
    let protect = ["protect", "contract.json", "--save-rule", "expectations"];
    cli(root, &protect, 0);
    let first = cli(root, &["check", "--require-rule", "expectations"], 0);
    assert_eq!(first["checks"], 1);
    let pin = first["policy_digest"].as_str().unwrap();
    cli(root, &["check", "--expect-policy", pin], 0);
    contract(root, 503);
    cli(root, &protect, 2);
    let blocked = cli(root, &["check"], 2);
    assert!(
        blocked["reason"]
            .as_str()
            .unwrap()
            .contains("contract.json")
    );
    check(root, "no-server", None, false, 2);
    assert!(!root.join("no-server").exists());
    contract(root, 200);
    check(root, "fixed", None, true, 0);
    fs::rename(
        root.join(".keiko/rules/expectations.json"),
        root.join(".keiko/rules/renamed.json"),
    )
    .unwrap();
    cli(root, &["check", "--expect-policy", pin], 2);
    let changed = cli(
        root,
        &[
            "http-runtime",
            "--expect-policy",
            pin,
            "--contract",
            "contract.json",
            "--trace",
            "stale",
            "--command",
            BIN,
            "demo-server",
            "--healthy",
        ],
        2,
    );
    assert!(
        changed["reason"]
            .as_str()
            .unwrap()
            .contains("Rules changed")
    );
    assert!(!root.join("stale").exists());
    cli(root, &["check", "--require-rule", "expectations"], 2);
}

#[test]
fn native_policy_blocks_nested_files_in_both_entrypoints() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    contract(root, 200);
    for path in [".keiko/rules", "proof", "src/nested"] {
        fs::create_dir_all(root.join(path)).unwrap();
    }
    fs::write(
        root.join(".keiko/rules/native.json"),
        include_str!("../.keiko/rules/native.json"),
    )
    .unwrap();
    fs::write(
        root.join(".keiko/rules/health.json"),
        include_str!("../.keiko/rules/health.json"),
    )
    .unwrap();
    cli(root, &["check"], 2);
    for path in ["Cargo.toml", "proof/Completion.lean"] {
        fs::write(root.join(path), "fixture").unwrap();
    }
    cli(root, &["check"], 0);
    for path in [
        "src/nested/legacy.py",
        "stale.pyc",
        "uv.lock",
        "pyproject.toml",
    ] {
        fs::write(root.join(path), "").unwrap();
        let result = cli(root, &["check"], 2);
        assert!(result["reason"].as_str().unwrap().contains(path));
        check(root, "blocked", None, true, 2);
        assert!(!root.join("blocked").exists());
        fs::remove_file(root.join(path)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn refuse_escaped_paths_and_check_after_child_exits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    contract(root, 200);
    std::os::unix::fs::symlink("contract.json", root.join("alias")).unwrap();
    for path in ["../outside", "alias", "/etc/hosts"] {
        cli(root, &["protect", path, "--save-rule", "unsafe"], 2);
    }
    cli(
        root,
        &["protect", "contract.json", "--save-rule", "reviewed"],
        0,
    );
    for (name, script, reason) in [
        (
            "changed",
            "echo changed > contract.json; exec \"$1\" demo-server --healthy",
            "reviewed contents",
        ),
        (
            "deleted",
            "mv .keiko/rules/reviewed.json saved; exec \"$1\" demo-server --healthy",
            "Rules changed",
        ),
    ] {
        contract(root, 200);
        let result = cli(
            root,
            &[
                "http-runtime",
                "--contract",
                "contract.json",
                "--trace",
                name,
                "--command",
                "/bin/sh",
                "-c",
                script,
                "sh",
                BIN,
            ],
            2,
        );
        assert!(
            result["reason"].as_str().unwrap().contains(reason),
            "{result}"
        );
        assert!(fs::read(root.join(name)).unwrap().is_empty());
    }
}

#[test]
fn milestone_links_match_their_source_tables() {
    let readme = include_str!("../README.md");
    for (label, state, file) in [
        ("Implemented", "Implemented", "002-http-contract-runner.md"),
        ("Next", "Pending", "001-coding-session.md"),
    ] {
        let path = format!("docs/vertical-slices/{file}");
        let source = fs::read_to_string(&path).unwrap();
        let row = source
            .lines()
            .find(|line| line.contains(&format!("| {state} |")))
            .unwrap();
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        assert!(readme.contains(&format!("{label}: [{}]({path}) — {}", cells[1], cells[3])));
    }
}

#[test]
fn invalid_contracts_never_launch_a_child() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for path in [
        "//outside",
        "/bad\r\nHeader: x",
        "/bad#fragment",
        "https://outside",
    ] {
        fs::write(
            root.join("contract.json"),
            json!({"cases":[{"name":"bad","method":"GET","path":path,"status":200}]}).to_string(),
        )
        .unwrap();
        check(root, "denied", None, true, 2);
        assert!(!root.join("denied").exists());
    }
}

#[test]
fn broken_rules_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    contract(root, 200);
    fs::create_dir_all(root.join(".keiko/rules")).unwrap();
    fs::write(root.join(".keiko/rules/required.json"), "{").unwrap();
    check(root, "denied", None, true, 2);
    assert!(!root.join("denied").exists());
}

fn cli(dir: &Path, args: &[&str], exit: i32) -> Value {
    let out = Command::new(BIN)
        .current_dir(dir)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(exit), "{args:?} {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}
fn check(dir: &Path, name: &str, old: Option<&str>, healthy: bool, exit: i32) -> Value {
    let mut args = vec![
        "http-runtime",
        "--contract",
        "contract.json",
        "--trace",
        name,
    ];
    if let Some(source) = old {
        args.extend(["--require-fix", source]);
    }
    args.extend(["--command", BIN, "demo-server"]);
    if healthy {
        args.push("--healthy");
    }
    cli(dir, &args, exit)
}
fn contract(root: &Path, status: u16) {
    fs::write(
        root.join("contract.json"),
        json!({"cases":[
            {"name":"health","method":"GET","path":"/health","status":status},
            {"name":"missing","method":"GET","path":"/none","status":404},
            {"name":"wrong","method":"POST","path":"/health","status":405}
        ]})
        .to_string(),
    )
    .unwrap();
}

#[test]
fn correct_once_enforce_on_later_runs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    contract(root, 200);
    let failed = check(root, "before", None, false, 1);
    assert_eq!(failed["checks"][0]["actual"], 503);
    let bytes = fs::read(root.join("before")).unwrap();
    check(root, "before", Some("before"), true, 2);
    assert_eq!(bytes, fs::read(root.join("before")).unwrap());
    contract(root, 503);
    check(root, "weaker", Some("before"), false, 2);
    assert!(!root.join("weaker").exists());
    contract(root, 200);
    check(root, "still-broken", Some("before"), false, 1);
    check(root, "after", Some("before"), true, 0);
    check(root, "fresh", None, true, 0);
    cli(root, &["verify-fix", "before", "fresh"], 2);
    let save = ["verify-fix", "before", "after", "--save-rule", "health"];
    cli(root, &save, 0);
    cli(root, &save, 2);
    let rule = fs::read_to_string(root.join(".keiko/rules/health.json")).unwrap();
    assert_eq!(
        rule.trim(),
        include_str!("../.keiko/rules/health.json").trim()
    );
    contract(root, 503);
    let denied = check(root, "regression", None, false, 2);
    assert!(
        denied["reason"]
            .as_str()
            .unwrap()
            .contains("Restore required case")
    );
    assert!(!root.join("regression").exists());
    let mut edited: Value = serde_json::from_slice(&bytes).unwrap();
    edited["observed"][0] = json!(200);
    fs::write(root.join("before"), edited.to_string()).unwrap();
    let denied = cli(root, &["verify-fix", "before", "after"], 2);
    assert!(denied["reason"].as_str().unwrap().contains("Trace changed"));
    fs::write(root.join("before"), &bytes[..bytes.len() / 2]).unwrap();
    cli(root, &["verify-fix", "before", "after"], 2);
}

#[test]
fn keiko_rejects_removing_its_own_required_case() {
    let temp = tempfile::tempdir().unwrap();
    let contract = temp.path().join("missing.json");
    fs::write(
        &contract,
        r#"{"cases":[{"name":"other","method":"GET","path":"/none","status":404}]}"#,
    )
    .unwrap();
    let out = cli(
        Path::new(env!("CARGO_MANIFEST_DIR")),
        &[
            "http-runtime",
            "--contract",
            contract.to_str().unwrap(),
            "--trace",
            temp.path().join("denied").to_str().unwrap(),
            "--command",
            BIN,
            "demo-server",
        ],
        2,
    );
    assert!(
        out["reason"]
            .as_str()
            .unwrap()
            .contains("Restore required case health")
    );
    assert!(!temp.path().join("denied").exists());
}

#[test]
fn occupied_port_blocks_startup() {
    check_listener("127.0.0.1:0");
}

#[test]
fn wildcard_listener_cannot_supply_a_false_pass() {
    check_listener("0.0.0.0:0");
}

fn check_listener(bind: &str) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    contract(root, 200);
    let listener = TcpListener::bind(bind).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let out = cli(
        root,
        &[
            "http-runtime",
            "--contract",
            "contract.json",
            "--trace",
            "trace",
            "--port",
            &port,
            "--command",
            BIN,
            "demo-server",
        ],
        2,
    );
    assert!(out["reason"].as_str().unwrap().contains("free --port"));
    assert!(!root.join("trace").exists());
}
