use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
};
use tempfile::tempdir;
const BIN: &str = env!("CARGO_BIN_EXE_keiko");

#[test]
fn agy_report_keeps_drafts_private_and_requires_a_pinned_conversation() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempdir().unwrap();
    let pin = setup(&d);
    let root = d.path();
    let fake = root.join("agy");
    let brief = root.join("brief");
    fs::write(&brief, "approved").unwrap();
    let marker = root.join("calls");
    fs::write(&fake,r#"#!/bin/sh
echo called >> "$MARKER"
echo 'private-marker' >&2
echo '{"event":"step_update","text":"private-marker"}'
id=00000000-0000-0000-0000-000000000001
if [ "$1" = "--conversation" ]; then
    [ "$2" = "$id" ] || exit 3
    case "$MODE" in
        switch) id=00000000-0000-0000-0000-000000000002 ;;
        tool) echo '{"event":"result","result":{"conversation_id":"00000000-0000-0000-0000-000000000001","response":"{\"action\":\"tool\"}"}}'; exit 0 ;;
    esac
    for arg do request="$arg"; done
    summary=$(printf '%s' "$request" | /usr/bin/tail -n 1 | /usr/bin/sed 's/"/\\"/g')
    printf '{"event":"result","result":{"conversation_id":"%s","response":"{\\"action\\":\\"revise\\",\\"summary\\":%s}"}}\n' "$id" "$summary"
else
    printf '{"event":"result","result":{"conversation_id":"%s","response":"private-marker"}}\n' "$id"
fi
"#).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    for mode in ["tamper", "switch", "tool", "failed", "passed"] {
        let mut cmd = Command::new(BIN);
        let dir = root.join(mode);
        cmd.current_dir(root.join("project"))
            .env("PATH", root)
            .env("MODE", mode)
            .env("MARKER", &marker)
            .args(["agy-report", "--model", "fixture", "--brief"])
            .arg(&brief)
            .args(["--task", "report", "--expect-policy", &pin, "--trace-dir"])
            .arg(&dir);
        let mut packet = sample();
        if mode == "passed" {
            packet["measurements"][1]["metric"]["candidate_bp"] = json!(430);
        }
        evidence(&mut cmd, root, &packet);
        if mode == "tamper" {
            fs::write(root.join("measurements.json"), "{}").unwrap();
        }
        let out = cmd.args(["--verify", "/usr/bin/true"]).output().unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(stdout.lines().count(), 1, "{mode}: {:?}", out.stderr);
        assert!(out.stderr.is_empty());
        assert!(!stdout.contains("private-marker"));
        let result: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(result["verified"], mode == "passed", "{result}");
        assert_eq!(out.status.success(), mode == "passed");
        if mode == "tamper" {
            assert!(!marker.exists());
            continue;
        }
        assert_eq!(result["provider"]["calls"], 2, "{result}");
        assert_eq!(
            result["report_corrected"],
            matches!(mode, "passed" | "failed"),
            "{result}"
        );
        assert!(
            !fs::read_to_string(dir.join("session.json"))
                .unwrap()
                .contains("private-marker")
        );
    }
}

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
fn promotion_requires_the_original_gate_order_and_scoring_policy() {
    let mut audit_cmd = Command::new(BIN);
    audit_cmd.args(["audit-report", "--json"]);
    let screened = execute(
        audit_cmd,
        "Epoch 9 passed all gates. Single-use holdout.",
        2,
    );
    assert_eq!(
        screened["findings"][0]["code"],
        "promotion_evidence_missing"
    );
    let data = json!({"run":"trial","required":["selection"],"measurements":[{
        "gate":"selection","baseline_cohort":"a","candidate_cohort":"a","baseline_n":117,"candidate_n":117,
        "metric":{"kind":"promotion","baseline_hits":110,"candidate_hits":113,"minimum_gain_bp":200,
        "evaluator_accepted":true,"selection_locked_at":101,"first_test_access_at":102,
        "evaluation_policy":"top1","deployment_policy":"top1"}
    }]});
    audit(&data, 0);
    for (field, val, reason) in [
        ("candidate_hits", json!(112), "gain_ok"),
        ("candidate_hits", json!(109), "gain_ok"),
        ("selection_locked_at", json!(102), "locked_first"),
        ("first_test_access_at", json!(100), "locked_first"),
        ("evaluator_accepted", json!(false), "evaluator_accepted"),
        ("evaluation_policy", json!("any"), "policy_matches"),
    ] {
        let mut bad = data.clone();
        bad["measurements"][0]["metric"][field] = val;
        assert_eq!(audit(&bad, 1)["gates"][0]["metric"][reason], false);
    }
    let mut mismatch = data.clone();
    mismatch["measurements"][0]["candidate_cohort"] = json!("other");
    audit(&mismatch, 2);
    for accepted in [true, false] {
        let d = tempdir().unwrap();
        let mut cmd = Command::new(BIN);
        cmd.arg("review");
        let mut packet = data.clone();
        packet["measurements"][0]["metric"]["evaluator_accepted"] = json!(accepted);
        evidence(&mut cmd, d.path(), &packet);
        let req = json!({"schema":"keiko.review.v1","draft":"Epoch 9 passed all gates. Single-use holdout."});
        let result = execute(cmd, &req.to_string(), 0);
        assert_eq!(result["action"], if accepted { "allow" } else { "revise" });
        assert_eq!(result["verified"], false);
    }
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

fn setup(d: &tempfile::TempDir) -> String {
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
    policy["policy_digest"].as_str().unwrap().to_owned()
}

#[test]
fn a_green_command_or_silent_omission_cannot_override_training_gates() {
    let d = tempdir().unwrap();
    let root = d.path().join("project");
    let policy = setup(&d);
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
            &policy,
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

fn session(root: &Path, policy: &str, run: &str, data: Option<&Value>) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.current_dir(root.join("project")).args([
        "session",
        "--task",
        "Review results",
        "--expect-policy",
        policy,
        "--trace-dir",
        &format!("../{run}"),
    ]);
    if let Some(data) = data {
        evidence(&mut cmd, root, data);
    }
    cmd.args(["--verify", "/usr/bin/true"]);
    cmd
}

#[test]
fn correction_requires_actual_evidence_and_never_upgrades_the_experiment() {
    let d = tempdir().unwrap();
    let pin = setup(&d);
    let mut child = session(d.path(), &pin, "repair", Some(&sample()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut writer = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(next()["turn"], 1);
    writeln!(
        writer,
        "{}",
        json!({"action":"report","text":"confidential-marker excellent results"})
    )
    .unwrap();
    let guidance = next();
    assert_eq!(guidance["observation"]["action"], "revise");
    let summary = &guidance["observation"]["summary"];
    assert_eq!(summary["gates"][0]["metric"]["excess_bp"], 37);
    let mut edited = summary.clone();
    edited["gates"][0]["metric"]["excess_bp"] = json!(0);
    writeln!(writer, "{}", json!({"action":"revise","summary":edited})).unwrap();
    assert_eq!(next()["observation"]["summary"], *summary);
    writeln!(writer, "{}", json!({"action":"revise","summary":summary})).unwrap();
    let result = next();
    assert_eq!(result["report_corrected"], true);
    assert_eq!(result["verified"], false);
    assert_eq!(result["state"], "failed");
    assert_eq!(result["calls"], 0);
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert!(
        !fs::read_to_string(d.path().join("repair/session.json"))
            .unwrap()
            .contains("confidential-marker")
    );
}

#[test]
fn remembered_gate_survives_omission_weaker_threshold_and_relabeling() {
    let d = tempdir().unwrap();
    let pin = setup(&d);
    let finish = r#"{"action":"finish"}"#;
    let run = |name: &str, data: Option<&Value>, exit| {
        execute(session(d.path(), &pin, name, data), finish, exit)
    };
    run("first", Some(&sample()), 1);
    run("omitted-packet", None, 2);
    let mut data = sample();
    data["measurements"].as_array_mut().unwrap().remove(1);
    data["required"] = json!(["global", "noise"]);
    assert_eq!(
        run("omit", Some(&data), 2)["training"]["gates"][0]["state"],
        "missing"
    );
    let mut data = sample();
    data["measurements"][1]["metric"]["limit_bp"] = json!(100);
    assert_eq!(
        run("relax", Some(&data), 2)["training"]["gates"][0]["state"],
        "incomparable"
    );
    data["measurements"][1]["metric"]["limit_bp"] = json!(50);
    data["measurements"][1]["metric"]["candidate_bp"] = json!(425);
    for field in ["baseline_cohort", "candidate_cohort"] {
        data["measurements"][1][field] = json!("filtered");
    }
    run("different", Some(&data), 2);
    for field in ["baseline_cohort", "candidate_cohort"] {
        data["measurements"][1][field] = json!("fixed");
    }
    assert_eq!(run("fixed", Some(&data), 0)["verified"], true);
}

#[test]
fn untrusted_text_cannot_create_rules_or_skip_correction() {
    let d = tempdir().unwrap();
    let pin = setup(&d);
    let input = [
        json!({"action":"report","text":"Minor gap 4.00% -> 8.00% exceeded Gate 1 <= 0.50 pp"}),
        json!({"action":"tool","request":{"tool":"run_command","argv":["/usr/bin/true"]}}),
        json!({"action":"finish"}),
    ]
    .map(|v| v.to_string())
    .join("\n");
    let result = execute(session(d.path(), &pin, "denied", None), &input, 2);
    assert_eq!(result["calls"], 0);
    assert_eq!(result["turns"], 3);
    assert_eq!(result["report_corrected"], false);
    let fresh = execute(
        session(d.path(), &pin, "fresh", None),
        r#"{"action":"finish"}"#,
        0,
    );
    assert_eq!(fresh["verified"], true);
}
