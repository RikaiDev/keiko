use serde_json::{Value, json};
use std::{fs, net::TcpListener, path::Path, process::Command};

const BIN: &str = env!("CARGO_BIN_EXE_keiko");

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
