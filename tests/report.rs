use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::tempdir;
const BIN: &str = env!("CARGO_BIN_EXE_keiko");

fn sample() -> Value {
    json!({"run":"trial","required":["global","slice","noise"],"measurements":[
        {"gate":"global","baseline_cohort":"all","candidate_cohort":"all","baseline_n":100,"candidate_n":100,
        "metric":{"kind":"regression","baseline_bp":1800,"candidate_bp":1700,"limit_bp":0}},
        {"gate":"slice","baseline_cohort":"fixed","candidate_cohort":"fixed","baseline_n":21,"candidate_n":21,
        "metric":{"kind":"regression","baseline_bp":400,"candidate_bp":487,"limit_bp":50}},
        {"gate":"noise","baseline_cohort":"original","candidate_cohort":"original","baseline_n":30,"candidate_n":30,
        "metric":{"kind":"error_rate","errors":1,"limit_bp":334}}
    ]})
}
fn execute(mut cmd: Command, text: &str, exit: i32) -> Value {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(exit), "{result:?}");
    serde_json::from_slice(
        result
            .stdout
            .split(|b| *b == b'\n')
            .rfind(|s| !s.is_empty())
            .unwrap(),
    )
    .unwrap()
}
fn evidence(cmd: &mut Command, root: &Path, data: &Value) {
    let file = root.join("measurements.json");
    let bytes = serde_json::to_vec(data).unwrap();
    fs::write(&file, &bytes).unwrap();
    cmd.arg("--report-evidence")
        .arg(file)
        .arg("--expect-evidence")
        .arg(format!("{:x}", Sha256::digest(bytes)))
        .args(["--report-run", "trial"]);
}
fn audit(data: &Value, exit: i32) -> Value {
    let d = tempdir().unwrap();
    let mut cmd = Command::new(BIN);
    cmd.args(["audit-report", "--json"]);
    evidence(&mut cmd, d.path(), data);
    execute(cmd, "", exit)
}

#[test]
fn failure_first_even_if_the_aggregate_improved_and_another_gate_is_missing() {
    let mut data = sample();
    data["measurements"].as_array_mut().unwrap().pop();
    let result = audit(&data, 1);
    assert_eq!(result["gates"][0]["gate"], "slice");
    assert_eq!(result["gates"][0]["metric"]["excess_bp"], 37);
    assert_eq!(result["gates"][1]["state"], "missing");
    assert_eq!(result["gates"][2]["state"], "passed");
}

#[test]
fn a_new_denominator_or_a_different_cohort_blocks_comparison() {
    let mut data = sample();
    data["measurements"][1]["metric"]["candidate_bp"] = json!(450);
    audit(&data, 0);
    data["measurements"][2]["metric"]["limit_bp"] = json!(333);
    audit(&data, 1);
    data["measurements"][2]["metric"]["errors"] = json!(0);
    data["measurements"][2]["candidate_n"] = json!(29);
    assert_eq!(audit(&data, 2)["gates"][0]["state"], "incomparable");
    data["measurements"][2]["candidate_n"] = json!(30);
    data["measurements"][2]["candidate_cohort"] = json!("other");
    assert_eq!(audit(&data, 2)["gates"][0]["state"], "incomparable");
    data["measurements"].as_array_mut().unwrap().pop();
    assert_eq!(audit(&data, 2)["gates"][0]["state"], "missing");
}

#[test]
fn reject_duplicate_empty_wrong_run_and_edited_packets() {
    let mut data = sample();
    data["required"] = json!([]);
    audit(&data, 2);
    let mut data = sample();
    data["measurements"][1]["gate"] = json!("global");
    audit(&data, 2);
    let mut data = sample();
    data["run"] = json!("previous");
    audit(&data, 2);
    let d = tempdir().unwrap();
    let mut cmd = Command::new(BIN);
    cmd.args(["audit-report", "--json"]);
    evidence(&mut cmd, d.path(), &sample());
    fs::write(d.path().join("measurements.json"), "{}").unwrap();
    assert!(
        execute(cmd, "", 2)["reason"]
            .as_str()
            .unwrap()
            .contains("reviewed")
    );
}

#[test]
fn text_is_screened_without_repeating_private_content() {
    let mut cmd = Command::new(BIN);
    cmd.args(["audit-report", "--json"]);
    let result = execute(
        cmd,
        "private-marker 整體改進，有效解碼 100% 逐字。小缺口 4.00% → 4.87%，超過 Gate 8 的 ≤ 0.50 pp。 3/30 變成 0/27。已啟動，基準鎖定，跑完後驗收。",
        2,
    );
    let text = result.to_string();
    for code in [
        "reported_limit_exceeded",
        "possible_post_selection",
        "coverage_is_not_accuracy",
        "downplayed_failure",
        "launch_needs_receipt",
        "protocol_change",
        "future_result",
        "aggregate_masks_regression",
    ] {
        assert!(text.contains(code), "{text}");
    }
    assert!(!text.contains("private-marker"));
    assert_eq!(result["text_verified"], false);
    assert_eq!(result["gates_without_receipts"], json!(["Gate 8"]));
}

#[test]
fn a_green_command_or_silent_omission_cannot_override_training_gates() {
    let d = tempdir().unwrap();
    let root = d.path().join("project");
    fs::create_dir_all(root.join(".keiko/rules")).unwrap();
    fs::write(root.join("file"), "ok").unwrap();
    fs::write(root.join(".keiko/rules/verify.json"),json!({"checks":[{"kind":"require_file","path":"file"}],"tools":[{"tool":"run_command","argv":["/usr/bin/true"]}]}).to_string()).unwrap();
    let output = Command::new(BIN)
        .current_dir(&root)
        .args(["check", "--json"])
        .output()
        .unwrap();
    let policy = serde_json::from_slice::<Value>(&output.stdout).unwrap();
    for (i, action) in [
        json!({"action":"finish"}),
        json!({"action":"report","text":"Only excellent progress"}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut cmd = Command::new(BIN);
        cmd.current_dir(&root).args([
            "session",
            "--task",
            "Evaluate trial",
            "--expect-policy",
            policy["policy_digest"].as_str().unwrap(),
            "--trace-dir",
            &format!("../trace{i}"),
        ]);
        evidence(&mut cmd, d.path(), &sample());
        cmd.args(["--verify", "/usr/bin/true"]);
        let result = execute(cmd, &action.to_string(), 1);
        assert_eq!(result["verified"], false);
        assert!(result.to_string().contains("excess_bp"));
        assert!(
            !fs::read_to_string(d.path().join(format!("trace{i}/session.json")))
                .unwrap()
                .contains("Only excellent")
        );
    }
}
