use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
const ID: &str = "00000000-0000-0000-0000-000000000001";
const BAD: &str = "private-marker Minor gap. 4.00% -> 4.87% exceeded Gate 8 <= 0.50 pp.";
fn call(home: &Path, cmd: &str, event: Value) -> Value {
    let mut c = Command::new(env!("CARGO_BIN_EXE_keiko"))
        .arg(cmd)
        .env("HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(event.to_string().as_bytes())
        .unwrap();
    let out = c.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("private-marker"));
    serde_json::from_slice(&out.stdout).unwrap()
}
#[test]
fn portable_review_never_certifies_text() {
    let d = tempfile::tempdir().unwrap();
    let review = |draft: &str, previous: Option<&str>| {
        call(
            d.path(),
            "review",
            json!({"schema":"keiko.review.v1","draft":draft,"previous":previous}),
        )
    };
    assert_eq!(review(BAD, None)["action"], "revise");
    assert_eq!(review("all passed", Some(BAD))["action"], "block");
    assert_eq!(review("Gate 80 failed", Some(BAD))["action"], "block");
    let fixed = review("Gate 8 failed by 0.37 pp.", Some(BAD));
    assert_eq!(fixed["action"], "allow");
    assert_eq!(fixed["verified"], false);
    assert_eq!(
        review("Now running a build. 5/70 tasks left.", None)["action"],
        "allow"
    );
}
#[test]
fn native_actions_are_scoped_to_one_turn() {
    let d = tempfile::tempdir().unwrap();
    let dir = d
        .path()
        .join(".gemini/antigravity-cli/brain")
        .join(ID)
        .join(".system_generated/logs");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("transcript_full.jsonl");
    let post = json!({"conversationId":ID,"transcriptPath":file,"hookEventName":"PostInvocation","initialNumSteps":1});
    let mut stop = json!({"conversationId":ID,"transcriptPath":file,"hookEventName":"Stop","terminationReason":"NO_TOOL_CALL"});
    let hook = |e: &Value| call(d.path(), "agy-hook", e.clone());
    let model = |s: &str| json!({"type":"PLANNER_RESPONSE","status":"DONE","source":"MODEL","content":s,"step_index":2});
    let save = |rows: Vec<Value>| {
        fs::write(
            &file,
            rows.iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap()
    };
    save(vec![model(BAD)]);
    let reply = hook(&post);
    assert_eq!(reply["terminationBehavior"], "force_continue");
    assert_eq!(hook(&stop)["decision"], "continue");
    stop["terminationReason"] = json!("USER_CANCELED");
    assert_eq!(hook(&stop), json!({}));
    let marker = json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM_SDK","content":reply["injectSteps"][0]["systemMessage"]["systemMessage"]});
    save(vec![model(BAD), marker.clone(), model("all passed")]);
    assert_eq!(hook(&post)["terminationBehavior"], "terminate");
    save(vec![
        model(BAD),
        marker.clone(),
        model("Gate 8 failed by 0.37 pp."),
    ]);
    assert_eq!(hook(&post), json!({}));
    save(vec![
        model(BAD),
        marker,
        json!({"type":"USER_INPUT"}),
        model(BAD),
    ]);
    assert_eq!(hook(&post)["terminationBehavior"], "force_continue");
    let mut tool = model(BAD);
    tool["tool_calls"] = json!([{}]);
    save(vec![tool]);
    assert_eq!(hook(&post), json!({}));
}
