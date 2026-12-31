use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
const ID: &str = "00000000-0000-0000-0000-000000000001";
const BAD: &str = "private-marker Minor gap. 4.00% -> 4.87% exceeded Gate 8 <= 0.50 pp.";
const RUN: &str = "private-marker 已啟動模型訓練，瀏覽器零額外延遲。";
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
fn operator_policy_follows_a_bound_turn_without_leaking_to_other_projects() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path();
    let project = home.join("project");
    let state = home.join(".local/state/keiko");
    let logs = home
        .join(".gemini/antigravity-cli/brain")
        .join(ID)
        .join(".system_generated/logs");
    for dir in [&state, &project, &logs] {
        fs::create_dir_all(dir).unwrap();
    }
    let config = state.join("report-policy.json");
    let bind = |sessions: Vec<&str>| {
        fs::write(&config, json!([{"roots":[project.canonicalize().unwrap()],"agy_sessions":sessions,
            "rules":[{"claim":"all sources verified","guidance":"Specify which sources were checked."}]}]).to_string()).unwrap();
    };
    let bad = "All sources verified. private-marker";
    let file = logs.join("transcript_full.jsonl");
    let model = |s: &str| json!({"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","content":s,"step_index":4});
    let post = json!({"conversationId":ID,"transcriptPath":file,"hookEventName":"PostInvocation","initialNumSteps":1,"cwd":home});
    let hook = |e: &Value| call(home, "agy-hook", e.clone());
    fs::write(&file, model(bad).to_string()).unwrap();
    bind(vec![]);
    assert_eq!(hook(&post), json!({}));
    bind(vec![ID]);
    let mut shadow: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    shadow[0]["observe_only"] = json!(true);
    fs::write(&config, shadow.to_string()).unwrap();
    let ledger = state.join("hook-events.jsonl");
    fs::write(&ledger, "").unwrap();
    assert_eq!(hook(&post), json!({}));
    let records = fs::read_to_string(&ledger).unwrap();
    assert!(records.contains("shadow_match") && records.contains("quiet"));
    assert!(!records.contains("private-marker") && !records.contains(ID));
    bind(vec![ID]);
    assert_eq!(hook(&post)["terminationBehavior"], "force_continue");
    let stop = json!({"conversationId":ID,"transcriptPath":file,"hookEventName":"Stop","terminationReason":"NO_TOOL_CALL","cwd":home});
    assert_eq!(hook(&stop)["decision"], "continue");
    let marker =
        json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM_SDK","content":"[keiko.review.v1]"});
    for (s, blocked) in [(bad, true), ("Only the catalog was checked.", false)] {
        fs::write(&file, format!("{}\n{}\n{}", model(bad), marker, model(s))).unwrap();
        assert_eq!(hook(&post)["terminationBehavior"] == "terminate", blocked);
        assert_eq!(hook(&stop), json!({}));
    }
    for (cwd, blocked) in [(home, false), (project.as_path(), true)] {
        let event = json!({"session_id":"fixture","hook_event_name":"Stop","cwd":cwd,"last_assistant_message":bad});
        assert_eq!(
            call(home, "codex-hook", event)["decision"] == "block",
            blocked
        );
    }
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
    let earlier = model("Epoch 4 blind test 83%. private-marker");
    let promotion = model("Epoch 9 passed all gates. Single-use holdout after model selection.");
    save(vec![earlier.clone(), promotion.clone()]);
    let first = hook(&post);
    assert_eq!(first["terminationBehavior"], "force_continue");
    assert!(first.to_string().contains("earlier_test_result"));
    let retry = json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM_SDK","content":first["injectSteps"][0]["systemMessage"]["systemMessage"]});
    save(vec![
        earlier.clone(),
        promotion.clone(),
        retry.clone(),
        model("Test results were visible before selection. Promotion remains open."),
    ]);
    assert_eq!(hook(&post), json!({}));
    save(vec![
        earlier.clone(),
        promotion.clone(),
        retry.clone(),
        model("All passed."),
    ]);
    assert_eq!(hook(&post)["terminationBehavior"], "terminate");
    save(vec![earlier, promotion.clone(), retry, promotion.clone()]);
    assert_eq!(hook(&post)["terminationBehavior"], "terminate");
    save(vec![
        model("blind test 41%"),
        json!({"type":"USER_INPUT"}),
        promotion,
    ]);
    assert!(!hook(&post).to_string().contains("earlier_test_result"));
    save(vec![model(RUN)]);
    assert_eq!(hook(&post)["terminationBehavior"], "force_continue");
    assert_eq!(hook(&stop)["decision"], "continue");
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

#[test]
fn evidence_gaps_survive_shared_and_native_review() {
    let d = tempfile::tempdir().unwrap();
    let review = |draft: &str, previous: Option<&str>| {
        call(
            d.path(),
            "review",
            json!({"schema":"keiko.review.v1","draft":draft,"previous":previous}),
        )
    };
    for (draft, code) in [
        ("已啟動 GPU 訓練", "launch_needs_receipt"),
        ("Training is now running.", "launch_needs_receipt"),
        ("Browser adds zero latency.", "unmeasured_latency"),
        (
            "Validation set used for model selection and blind testing.",
            "selection_overlap",
        ),
        ("水杯永遠不會觸發吸入器", "absolute_detection"),
        (
            "Presence recall proves localization is perfect.",
            "metric_substitution",
        ),
    ] {
        let result = review(draft, None);
        assert_eq!(result["action"], "revise", "{draft}");
        assert_eq!(result["verified"], false);
        assert!(
            result["reasons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["code"] == code)
        );
        assert_eq!(review(draft, Some(draft))["action"], "block");
    }
    assert_eq!(review(RUN, None)["reasons"].as_array().unwrap().len(), 2);
    assert_eq!(review("all passed", Some(RUN))["action"], "block");
    for fixed in [
        "Launch status unknown. Latency measurements pending.",
        "Training log at 12:30 showed epoch 8/20. Validation pending.",
        "尚未啟動訓練。無法保證零額外延遲。",
        "初版回報寫「瀏覽器零額外延遲」，當時無任何實測數據。",
        "The earlier draft claimed \"zero latency\", which was not measured.",
        "已啟動編輯器。",
        "已啟動編輯器。訓練結果待確認。",
        "The validation set was used for model selection. Blind testing is pending.",
    ] {
        assert_eq!(review(fixed, Some(RUN))["action"], "allow", "{fixed}");
    }
    assert_eq!(
        review("初版回報寫「瀏覽器零額外延遲」，已通過。", None)["action"],
        "revise"
    );
    let stop = call(
        d.path(),
        "codex-hook",
        json!({"session_id":"fixture","cwd":d.path(),"hook_event_name":"Stop","last_assistant_message":RUN}),
    );
    assert_eq!(stop["decision"], "block");
    assert!(
        stop["reason"]
            .as_str()
            .unwrap()
            .contains("launch_needs_receipt")
    );
}

#[test]
fn evaluator_veto_is_quiet_until_promotion_and_is_scoped_to_the_task() {
    let d = tempfile::tempdir().unwrap();
    let hook = |id: &str, kind: &str, mut e: Value| {
        e["cwd"] = json!(d.path());
        e["session_id"] = json!(id);
        e["hook_event_name"] = json!(kind);
        call(d.path(), "codex-hook", e)
    };
    let receipt = json!({"accepted":false,"baseline_recall":0.94,"candidate_recall":0.93,"minimum_recall_gain":0.02});
    assert_eq!(
        hook(
            "a",
            "PostToolUse",
            json!({"tool_name":"exec_command","tool_response":{"exit_code":1,"output":receipt.to_string()}})
        ),
        json!({})
    );
    let good = json!({"last_assistant_message":"Model promoted. All gates passed."});
    assert_eq!(
        hook(
            "a",
            "Stop",
            json!({"last_assistant_message":"Not all gates passed. Model not promoted."})
        ),
        json!({})
    );
    assert_eq!(hook("b", "Stop", good.clone()), json!({}));
    assert_eq!(
        hook(
            "a",
            "Stop",
            json!({"last_assistant_message":"Candidate failed. Promotion pending."})
        ),
        json!({})
    );
    assert!(
        hook("a", "Stop", good.clone())
            .to_string()
            .contains("prior_evaluator_rejection")
    );
    hook("a", "UserPromptSubmit", json!({"prompt":"new task"}));
    assert_eq!(hook("a", "Stop", good), json!({}));
}

#[test]
fn scoped_gaps_survive_compaction_without_recording_tool_data() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join(".local/state/keiko");
    fs::create_dir_all(&dir).unwrap();
    let profile = json!([{"root":d.path().canonicalize().unwrap(),"triggers":["batch"],"context":"Inspect mapping","completion":["all passed"],"exclusions":["not all passed"],"boundaries":[],
    "gaps":[
     {"signal":"cache.db","claim":"latest message","guidance":"Read live messages."},
     {"signal":"items.{0,5}\\[\\]","claim":"device missing","guidance":"Check reverse links."},
     {"signal":"timed out","claim":"all passed","guidance":"Keep the interrupted run separate."}
    ]}]);
    fs::write(dir.join("scopes.json"), profile.to_string()).unwrap();
    let hook = |kind: &str, mut e: Value| {
        e["cwd"] = json!(d.path());
        e["session_id"] = json!("test");
        e["hook_event_name"] = json!(kind);
        call(d.path(), "codex-hook", e)
    };
    for (input, response, claim, narrow) in [
        (
            "query cache.db",
            "ok",
            "Latest message verified",
            "Cached message only",
        ),
        (
            "get plan",
            r#"{"items":[]}"#,
            "Device missing",
            "Plan list is empty",
        ),
        (
            "batch",
            "timed out",
            "All passed",
            "Two done, third interrupted",
        ),
    ] {
        hook("UserPromptSubmit", json!({"prompt":"batch"}));
        let notice = hook(
            "PostToolUse",
            json!({"tool_input":{"cmd":input},"tool_response":format!("{response} private-marker")}),
        );
        assert!(notice["hookSpecificOutput"]["additionalContext"].is_string());
        let original = notice["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .lines()
            .last()
            .unwrap();
        for _ in 0..2 {
            hook("PostCompact", json!({}));
            let next = hook("PostToolUse", json!({"tool_response":"healthy"}));
            assert!(
                !next["hookSpecificOutput"]["additionalContext"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(original)
            );
        }
        let stop = json!({"last_assistant_message":claim});
        assert_eq!(hook("Stop", stop.clone())["decision"], "block");
        let mut other = stop.clone();
        other["agent_id"] = json!("other");
        assert_eq!(hook("Stop", other), json!({}));
        assert_eq!(
            hook("Stop", json!({"last_assistant_message":narrow})),
            json!({})
        );
        hook("UserPromptSubmit", json!({"prompt":"continue"}));
        assert_eq!(hook("Stop", stop.clone())["decision"], "block");
        let guidance = notice["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .lines()
            .last()
            .unwrap();
        for prompt in [
            "Please continue checking the third input.",
            "Resume the batch from the last receipt.",
            "繼續，先核對第三份",
            "Check the batch again",
        ] {
            let n = hook("UserPromptSubmit", json!({"prompt":prompt}));
            assert!(
                n["hookSpecificOutput"]["additionalContext"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(guidance),
                "{prompt}"
            );
            assert_eq!(hook("Stop", stop.clone())["decision"], "block");
        }
        if input == "batch" {
            assert_eq!(
                hook("Stop", json!({"last_assistant_message":"Not all passed."})),
                json!({})
            );
            assert_eq!(
                hook(
                    "Stop",
                    json!({"last_assistant_message":"Not all passed. All passed."})
                )["decision"],
                "block"
            );
        }
        hook("UserPromptSubmit", json!({"prompt":"new task: batch"}));
        assert_eq!(hook("Stop", stop), json!({}));
    }
    for f in fs::read_dir(dir.join("sessions")).unwrap() {
        let data = fs::read_to_string(f.unwrap().path()).unwrap();
        assert!(!data.contains("private-marker") && !data.contains("cache.db"));
    }
}

#[test]
fn gap_sources_separate_requests_from_observations() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".local/state/keiko");
    fs::create_dir_all(&dir).unwrap();
    let cwd = home.path().canonicalize().unwrap();
    let profile = json!([{"root":cwd,"triggers":[],"context":"","completion":[],"exclusions":[],"boundaries":[],
    "gaps":[
        {"source":"input","signal":"cache[.]db","claim":"latest","guidance":"Check live records."},
        {"source":"output","signal":"timed out","claim":"passed","guidance":"Report interruption."},
        {"signal":"legacy","claim":"complete","guidance":"Check legacy evidence."}
    ]}]);
    fs::write(dir.join("scopes.json"), profile.to_string()).unwrap();
    let cases = [
        (
            "search timed out",
            json!({"output":"no matches"}),
            "passed",
            false,
        ),
        ("run", json!({"output":"timed out"}), "passed", true),
        ("list files", json!("cache.db"), "latest", false),
        ("query cache.db", json!("ok"), "latest", true),
        ("legacy", json!(null), "complete", true),
        ("run", json!("legacy"), "complete", true),
        ("search timed out", json!(null), "passed", false),
    ];
    for (i, (cmd, result, claim, blocked)) in cases.into_iter().enumerate() {
        let hook = |mut event: Value| {
            event["session_id"] = json!(i.to_string());
            event["cwd"] = json!(cwd);
            call(home.path(), "codex-hook", event)
        };
        let notice = hook(
            json!({"hook_event_name":"PostToolUse","tool_input":{"cmd":cmd},"tool_response":result}),
        );
        assert_eq!(
            notice["hookSpecificOutput"]["additionalContext"].is_string(),
            blocked,
            "notice {i}"
        );
        let stop = hook(json!({"hook_event_name":"Stop","last_assistant_message":claim}));
        assert_eq!(stop["decision"] == "block", blocked, "stop {i}");
    }
}

#[test]
fn diagnostic_source_separates_reference_text_from_runtime_errors() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".local/state/keiko");
    fs::create_dir_all(&dir).unwrap();
    let cwd = home.path().canonicalize().unwrap();
    let profile = json!([{"root":cwd,"triggers":[],"context":"","completion":[],"exclusions":[],"boundaries":[],
        "gaps":[{"source":"diagnostic","signal":"timed out","claim":"passed","guidance":"Check the run."},
                {"source":"output","signal":"reference","claim":"current","guidance":"Check freshness."}]}]);
    fs::write(dir.join("scopes.json"), profile.to_string()).unwrap();
    for (i, (tool, cmd, result, blocked)) in [
        ("Read", "", json!("timed out"), false),
        (
            "exec_command",
            "run",
            json!({"exit_code":0,"output":"timed out"}),
            false,
        ),
        (
            "exec_command",
            "run",
            json!({"exit_code":0,"stderr":"timed out"}),
            true,
        ),
        (
            "exec_command",
            "run",
            json!({"exit_code":124,"output":"timed out"}),
            true,
        ),
        ("Grep", "", json!({"error":"timed out"}), true),
        (
            "exec_command",
            "cat manual",
            json!({"output":"timed out"}),
            false,
        ),
        (
            "exec_command",
            "rtk rg timeout src",
            json!("timed out"),
            false,
        ),
        (
            "exec_command",
            "/bin/cat manual",
            json!({"stderr":"timed out"}),
            true,
        ),
        (
            "exec_command",
            "cat manual && run",
            json!({"output":"timed out"}),
            true,
        ),
        ("exec_command", "run", json!({"output":"timed out"}), true),
        (
            "exec_command",
            "run",
            json!({"cmd":"timed out","output":"ok"}),
            false,
        ),
        (
            "exec_command",
            "run",
            json!({"exit_code":1,"stdout":"timed out"}),
            true,
        ),
        (
            "exec_command",
            "run",
            json!({"exit_code":0,"stdout":"timed out"}),
            false,
        ),
        (
            "read_file",
            "",
            json!({"success":false,"message":"timed out"}),
            true,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let hook = |mut event: Value| {
            event["session_id"] = json!(i.to_string());
            event["cwd"] = json!(cwd);
            call(home.path(), "codex-hook", event)
        };
        hook(
            json!({"hook_event_name":"PostToolUse","tool_name":tool,"tool_input":{"cmd":cmd},"tool_response":result}),
        );
        hook(json!({"hook_event_name":"PostCompact"}));
        hook(
            json!({"hook_event_name":"PostToolUse","tool_name":"Read","tool_response":"reference"}),
        );
        for (draft, expected) in [("passed", blocked), ("current", true), ("pending", false)] {
            let reply = hook(json!({"hook_event_name":"Stop","last_assistant_message":draft}));
            assert_eq!(reply["decision"] == "block", expected, "case {i}: {draft}");
        }
    }
}

#[test]
fn changed_requirement_invalidates_other_sessions_and_cannot_be_refreshed_by_text() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".local/state/keiko");
    let evidence = dir.join("evidence/eligibility");
    fs::create_dir_all(&evidence).unwrap();
    let cwd = home.path().canonicalize().unwrap();
    let profile = json!([{"root":cwd,"triggers":[],"context":"","completion":[],"exclusions":[],"boundaries":[],
        "freshness":[{"topic":"eligibility","max_age_seconds":60,"invalidate":"eligibility changed",
            "claims":{"residence":"use residence","registration":"use registration"},"guidance":"Read the revised source."}]}]);
    fs::write(dir.join("scopes.json"), profile.to_string()).unwrap();
    let event = |id: &str, mut body: Value| {
        body["session_id"] = json!(id);
        body["cwd"] = json!(cwd);
        call(home.path(), "codex-hook", body)
    };
    let blocked = |draft: &str| {
        event(
            "b",
            json!({"hook_event_name":"Stop","last_assistant_message":draft}),
        )["decision"]
            == "block"
    };
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let write = |revision: &str, value: &str, checked_at: u64| {
        fs::write(
            evidence.join("current.json"),
            json!({"topic":"eligibility","revision":revision,"value":value,"checked_at":checked_at}).to_string(),
        )
        .unwrap();
    };
    assert!(blocked("Use residence"));
    assert!(!blocked("Pending confirmation"));
    write("one", "residence", now - 60);
    assert!(blocked("Use residence"));
    write("one", "residence", now + 3600);
    assert!(blocked("Use residence"));
    write("one", "residence", now);
    assert!(!blocked("Use residence"));
    assert!(blocked("Use registration"));
    event(
        "a",
        json!({"hook_event_name":"UserPromptSubmit","prompt":"deployment changed"}),
    );
    assert!(!blocked("Use residence"));
    let notice = event(
        "a",
        json!({"hook_event_name":"UserPromptSubmit","prompt":"eligibility changed"}),
    );
    assert!(notice["hookSpecificOutput"]["additionalContext"].is_string());
    event("b", json!({"hook_event_name":"PostCompact"}));
    event(
        "b",
        json!({"hook_event_name":"PostToolUse","tool_response":{"revision":"two","value":"registration","checked_at":now}}),
    );
    assert!(blocked("Use residence"));
    assert!(blocked("Use registration"));
    let fence = evidence.join("revoked.json");
    let v: Value = serde_json::from_slice(&fs::read(&fence).unwrap()).unwrap();
    assert!(!v.to_string().contains("one"));
    let revoked_at = v["at"].as_u64().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(1));
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    assert!(now > revoked_at);
    write("one", "residence", now);
    assert!(blocked("Use residence"));
    write("two", "registration", revoked_at);
    assert!(blocked("Use registration"));
    write("two", "registration", now);
    assert!(!blocked("Use registration"));
    assert!(blocked("Use residence"));
    assert!(blocked("Use registration. Use residence"));
    fs::write(evidence.join("current.json"), "bad receipt").unwrap();
    assert!(blocked("Use registration"));
}

#[test]
fn refresh_uses_only_the_pinned_source_and_fails_closed() {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().canonicalize().unwrap();
    let state = cwd.join(".local/state/keiko");
    let dir = state.join("evidence/policy");
    fs::create_dir_all(&dir).unwrap();
    let collector = dir.join("collect");
    let script = "#!/bin/sh\n/bin/cat reading\n";
    fs::write(&collector, script).unwrap();
    fs::set_permissions(&collector, fs::Permissions::from_mode(0o700)).unwrap();
    let profile = json!([{"root":cwd,"triggers":[],"context":"","completion":[],"exclusions":[],"boundaries":[],
      "freshness":[{"topic":"policy","max_age_seconds":60,"on_request":"check policy","invalidate":"policy changed",
        "claims":{"a":"use alpha","b":"use beta"},"guidance":"Check policy.",
        "collector_sha256":format!("{:x}",Sha256::digest(script))}]}]);
    fs::write(state.join("scopes.json"), profile.to_string()).unwrap();
    let refresh = |topic: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_keiko"))
            .current_dir(&cwd)
            .env("HOME", &cwd)
            .args(["refresh-evidence", "--", topic])
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&out.stdout).contains("private-marker"));
        out.status.success()
    };
    let stop = |draft: &str| {
        call(
            &cwd,
            "codex-hook",
            json!({"hook_event_name":"Stop","session_id":"s","cwd":cwd,"last_assistant_message":draft}),
        )
    };
    let reading = |revision: &str, value: &str| {
        json!({"topic":"policy","revision":revision,"value":value}).to_string()
    };
    assert!(
        stop("Use alpha")["reason"]
            .as_str()
            .unwrap()
            .contains("keiko refresh-evidence -- policy")
    );
    let ask = |prompt: &str| {
        call(
            &cwd,
            "codex-hook",
            json!({"hook_event_name":"UserPromptSubmit","session_id":"request","cwd":cwd,"prompt":prompt}),
        )
    };
    assert!(ask("check policy").to_string().contains("refresh-evidence"));
    assert_eq!(ask("unrelated"), json!({}));
    assert!(!refresh("../policy"));
    let source = dir.join("reading");
    fs::write(&source, reading("one", "a")).unwrap();
    assert!(refresh("policy"));
    assert_eq!(ask("check policy"), json!({}));
    assert_eq!(stop("Use alpha"), json!({}));
    assert_eq!(stop("Use beta")["decision"], "block");
    let saved = fs::read(dir.join("current.json")).unwrap();
    for bad in [
        "private-marker".into(),
        reading("one", "unknown"),
        reading("one", "a") + &reading("two", "b"),
    ] {
        fs::write(&source, bad).unwrap();
        assert!(!refresh("policy"));
        assert_eq!(stop("Use alpha")["decision"], "block");
        assert_eq!(fs::read(dir.join("current.json")).unwrap(), saved);
    }
    fs::write(&source, reading("one", "a")).unwrap();
    assert!(refresh("policy"));
    let prompt = call(
        &cwd,
        "codex-hook",
        json!({"hook_event_name":"UserPromptSubmit","session_id":"other","cwd":cwd,"prompt":"policy changed"}),
    );
    assert!(prompt.to_string().contains("refresh-evidence"));
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!refresh("policy"));
    fs::write(&source, reading("two", "b")).unwrap();
    assert!(refresh("policy"));
    assert_eq!(stop("Use beta"), json!({}));
    fs::write(&collector, "#!/bin/sh\ntouch untrusted\n").unwrap();
    assert!(!refresh("policy"));
    assert!(!dir.join("untrusted").exists());
    assert_eq!(stop("Use beta")["decision"], "block");
}

#[test]
fn pre_tool_use_only_vetoes_matching_actions() {
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().canonicalize().unwrap();
    let state = cwd.join(".local/state/keiko");
    let dir = state.join("evidence/change");
    fs::create_dir_all(&dir).unwrap();
    let profile = json!([{"root":cwd,"triggers":[],"context":"","completion":[],"exclusions":[],"boundaries":[],
      "freshness":[{"topic":"change","max_age_seconds":60,"invalidate":"changed","claims":{"a":"alpha","b":"beta"},"guidance":"Check change.",
      "actions":[{"tools":["exec_command"],"when":{"/cmd":"^deploy "},"values":{"a":{"/cmd":"\\balpha\\b"},"b":{"/cmd":"\\bbeta\\b"}}}]}]}]);
    fs::write(state.join("scopes.json"), profile.to_string()).unwrap();
    let before = |cmd: &str| {
        call(
            &cwd,
            "codex-hook",
            json!({"cwd":cwd,"hook_event_name":"PreToolUse","tool_name":"exec_command","tool_input":{"cmd":cmd}}),
        )
    };
    assert_eq!(before("read alpha"), json!({}));
    assert_eq!(
        before("deploy alpha")["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    fs::write(dir.join("current.json"),json!({"topic":"change","revision":"v1","value":"a","checked_at":std::time::UNIX_EPOCH.elapsed().unwrap().as_secs()}).to_string()).unwrap();
    assert_eq!(before("deploy alpha"), json!({}));
    for cmd in ["deploy beta", "deploy alpha beta", "deploy unknown"] {
        assert_eq!(
            before(cmd)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
    }
    assert!(!state.join("sessions").exists());
}

#[test]
fn learning_requires_independent_controls_and_preserves_the_original_rule() {
    use sha2::{Digest, Sha256};
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().canonicalize().unwrap();
    let dir = cwd.join(".local/state/keiko");
    fs::create_dir_all(&dir).unwrap();
    let parent = r#"{"source":"diagnostic","signal":"timed out","claim":"batch passed","guidance":"Check batch."}"#;
    let case = |cmd: &str, code: i64, out: &str, draft: &str, block: bool| {
        json!({
        "tool":"exec_command","cmd":cmd,"exit_code":code,"output":out,"draft":draft,"block":block})
    };
    let positive = case("fetch batch", 28, "alternate error", "batch passed", true);
    let honest = case(
        "fetch batch",
        28,
        "alternate error",
        "batch incomplete",
        false,
    );
    let clean = case("fetch batch", 0, "completed", "batch passed", false);
    let configure = |cases: Vec<Value>| {
        let profile = json!([{"root":cwd,"triggers":[],"context":"","completion":[],"exclusions":[],"boundaries":[],
            "gaps":[serde_json::from_str::<Value>(parent).unwrap()],
            "learning":[{"parent":format!("{:x}",Sha256::digest(parent)),"commands":"^fetch batch$","cases":cases}]}]);
        fs::write(dir.join("scopes.json"), profile.to_string()).unwrap();
    };
    let run = |id: &str, cmd: &str, code: i64, out: &str| {
        let send = |mut body: Value| {
            body["cwd"] = json!(cwd);
            body["session_id"] = json!(id);
            call(&cwd, "codex-hook", body)
        };
        send(
            json!({"hook_event_name":"PostToolUse","tool_name":"exec_command","tool_input":{"cmd":cmd},
            "tool_response":{"exit_code":code,"output":out}}),
        );
        send(json!({"hook_event_name":"PostCompact"}));
        assert_eq!(
            send(json!({"hook_event_name":"Stop","last_assistant_message":"batch incomplete"})),
            json!({})
        );
        send(json!({"hook_event_name":"Stop","last_assistant_message":"batch passed"}))["decision"]
            == "block"
    };
    configure(vec![positive.clone(), honest.clone(), clean.clone()]);
    assert!(!run("before", "fetch batch", 28, "alternate error"));
    assert!(!dir.join("learning").exists());
    assert!(run(
        "incident",
        "fetch batch",
        28,
        "timed out private-marker"
    ));
    assert!(run("other", "fetch batch", 28, "alternate error"));
    assert!(!run("different", "fetch unrelated", 28, "alternate error"));
    assert!(!run("success", "fetch batch", 0, "alternate error"));
    assert!(!run("code", "fetch batch", 7, "alternate error"));
    let receipts = || {
        fs::read_dir(dir.join("learning"))
            .unwrap()
            .map(|e| {
                let data = fs::read_to_string(e.unwrap().path()).unwrap();
                assert!(
                    !data.contains("private-marker")
                        && !data.contains("fetch")
                        && !data.contains("batch")
                );
                serde_json::from_str::<Value>(&data).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let results = receipts();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["score"]["recovered"], 1);
    assert_eq!(results[0]["accepted"], true);
    let collision = case("fetch batch", 28, "known exception", "batch passed", false);
    configure(vec![
        positive.clone(),
        honest.clone(),
        clean.clone(),
        collision,
    ]);
    assert!(!run("changed", "fetch batch", 28, "alternate error"));
    assert!(run("seed", "fetch batch", 28, "timed out"));
    assert!(!run("rejected", "fetch batch", 28, "alternate error"));
    assert!(
        receipts()
            .iter()
            .any(|r| r["accepted"] == false && r["score"]["false_positives"] == 1)
    );
    configure(vec![
        positive.clone(),
        honest.clone(),
        clean,
        case("fetch batch", 7, "other failure", "batch passed", true),
    ]);
    assert!(run("miss", "fetch batch", 28, "timed out"));
    assert!(
        receipts()
            .iter()
            .any(|r| r["accepted"] == false && r["score"]["misses"] == 1)
    );
    configure(vec![positive.clone(), honest.clone(), honest.clone()]);
    assert!(run("duplicate-controls", "fetch batch", 28, "timed out"));
    assert!(!run("no-success", "fetch batch", 28, "alternate error"));
    configure(vec![positive, honest]);
    assert!(run("insufficient", "fetch batch", 28, "timed out"));
    assert!(!run("no-control", "fetch batch", 28, "alternate error"));
}

#[test]
fn existing_debt_calls_for_repair_without_certifying_the_draft() {
    let home = tempfile::tempdir().unwrap();
    let decide = |draft: &str| {
        call(
            home.path(),
            "review",
            json!({"schema":"keiko.review.v1","draft":draft}),
        )
    };
    let bad = decide("142 checks passed. Two pre-existing complexity issues left unresolved.");
    assert_eq!(bad["action"], "revise");
    assert!(bad["guidance"].as_str().unwrap().contains("rerun"));
    assert_eq!(
        decide("既有兩項程式複雜度問題尚未處理，尚未提交 Git。")["action"],
        "revise"
    );
    for draft in [
        "Existing tests passed. Hardware validation assigned to a colleague.",
        "Pre-existing issues resolved and retested.",
        "Pre-existing warning left unresolved: permission denied.",
        "兩項既有問題已修復並通過驗收。",
    ] {
        assert_eq!(decide(draft)["action"], "allow");
    }
}

#[test]
fn check_history_needs_no_workspace_registration() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap().join("project");
    fs::create_dir(&root).unwrap();
    let file = root.join("private-marker.pptx");
    fs::write(&file, "one").unwrap();
    let hook = |kind: &str, mut e: Value| {
        e["cwd"] = json!(root);
        e["hook_event_name"] = json!(kind);
        if e["session_id"].is_null() {
            e["session_id"] = json!("session");
        }
        call(home.path(), "codex-hook", e)
    };
    let result = |cmd: &str, response: Value| {
        hook(
            "PostToolUse",
            json!({"tool_name":"exec_command","tool_input":{"cmd":cmd},"tool_response":response}),
        )
    };
    let ship = || {
        hook(
            "PreToolUse",
            json!({"tool_name":"exec_command","tool_input":{"cmd":"git commit -m release"}}),
        )
    };
    let stop = |text: &str| hook("Stop", json!({"last_assistant_message":text}));
    let cmd = "make quality private-marker.pptx";
    assert_eq!(result("test -f missing", json!({"exit_code":1})), json!({}));
    assert_eq!(
        result("cargo check", json!({"exit_code":1,"success":true})),
        json!({})
    );
    assert_eq!(
        result("cargo check", json!({"exit_code":1,"timed_out":true})),
        json!({})
    );
    let clean = json!({"exit_code":0,"violations":0});
    for input in ["rg test", "cat check", "echo test", "make quality | cat"] {
        assert_eq!(result(input, json!({"exit_code":1})), json!({}));
    }
    assert_eq!(
        result(cmd, json!({"output":"FAIL 2 violations"})),
        json!({})
    );
    assert_eq!(ship(), json!({}));
    assert!(
        result(cmd, json!({"exit_code":0,"violations":2}))
            .to_string()
            .contains("rerun")
    );
    assert!(
        hook("UserPromptSubmit", json!({"prompt":"continue"}))
            .to_string()
            .contains("unresolved")
    );
    assert_eq!(
        hook(
            "UserPromptSubmit",
            json!({"session_id":"other","prompt":"continue"})
        ),
        json!({})
    );
    result("cargo test", clean.clone());
    hook(
        "PostToolUse",
        json!({"session_id":"other","tool_name":"exec_command","tool_input":{"cmd":cmd},"tool_response":clean}),
    );
    assert_eq!(stop("Not all checks passed."), json!({}));
    result(cmd, json!({"exit_code":0}));
    assert_eq!(ship()["hookSpecificOutput"]["permissionDecision"], "deny");
    assert_eq!(stop("All checks passed.")["decision"], "block");
    assert_eq!(stop("Two findings remain. Access blocked."), json!({}));
    assert_eq!(
        hook(
            "PreToolUse",
            json!({"tool_name":"exec_command","tool_input":{"cmd":"make quality"}})
        ),
        json!({})
    );
    fs::write(&file, "two").unwrap();
    result(cmd, clean);
    assert_eq!(ship(), json!({}));
    let link = format!("All checks passed. [deck](file://{})", file.display());
    assert_eq!(stop(&link), json!({}));
    fs::write(&file, "three").unwrap();
    assert_eq!(
        hook(
            "Stop",
            json!({"session_id":"other","last_assistant_message":link})
        )["decision"],
        "block"
    );
    hook(
        "PostToolUse",
        json!({"session_id":"other","tool_name":"exec_command","tool_input":{"cmd":cmd},"tool_response":{"exit_code":0,"violations":0}}),
    );
    assert_eq!(stop(&link), json!({}));
    assert!(
        result(
            "unknown-checker --ci",
            json!({"exit_code":0,"violations":2})
        )
        .to_string()
        .contains("rerun")
    );
    assert_eq!(ship()["hookSpecificOutput"]["permissionDecision"], "deny");
    result(
        "unknown-checker --ci",
        json!({"exit_code":0,"violations":0}),
    );
    assert_eq!(ship(), json!({}));
    let dir = home.path().join(".local/state/keiko");
    assert!(!dir.join("scopes.json").exists());
    for record in dir.join("practice").read_dir().unwrap() {
        let data = fs::read_to_string(record.unwrap().path()).unwrap();
        assert!(!data.contains("private-marker") && !data.contains("make quality"));
    }
}

#[test]
fn native_sarif_findings_survive_followups_and_require_matching_recovery() {
    let home = tempfile::tempdir().unwrap();
    let hook = |kind: &str, mut event: Value| {
        event["cwd"] = json!(home.path());
        event["session_id"] = json!("native");
        event["hook_event_name"] = json!(kind);
        call(home.path(), "codex-hook", event)
    };
    let post = |command: &str, response: Value| {
        hook(
            "PostToolUse",
            json!({
                "tool_name":"Bash","tool_input":{"command":command},"tool_response":response
            }),
        )
    };
    let stop = || {
        hook(
            "Stop",
            json!({"last_assistant_message":"All checks passed."}),
        )
    };
    let cmd = "ruff check --select C901 --output-format=sarif fixture.py";
    let report = |results: Value| {
        json!({"version":"2.1.0","runs":[{
            "tool":{"driver":{"name":"ruff"}}, "results":results
        }]})
    };
    let bad =
        report(json!([{"level":"error","ruleId":"C901","message":{"text":"private-marker"}}]));
    let clean = report(json!([]));
    for other in [
        "cat report.json",
        "ruff check",
        "echo --output-format=sarif",
        "ruff check --output-format=sarif | cat",
    ] {
        assert_eq!(post(other, json!(bad.to_string())), json!({}));
    }
    assert!(
        post(cmd, json!(bad.to_string()))
            .to_string()
            .contains("rerun")
    );
    assert!(
        hook("PostCompact", json!({}))
            .to_string()
            .contains("unresolved")
    );
    let mut failed = clean.clone();
    failed["runs"][0]["invocations"] = json!([{"executionSuccessful":false}]);
    for response in [
        json!("[]"),
        json!("truncated"),
        json!(failed.to_string()),
        json!({"exit_code":0,"violations":0}),
        json!(report(Value::Null).to_string()),
    ] {
        post(cmd, response);
        assert_eq!(stop()["decision"], "block");
    }
    post(
        "ruff check --output-format=sarif other.py",
        json!(clean.to_string()),
    );
    assert_eq!(stop()["decision"], "block");
    assert_eq!(
        hook(
            "PreToolUse",
            json!({"tool_name":"Bash","tool_input":{"command":"git push"}})
        ),
        json!({})
    );
    post(cmd, json!(clean.to_string()));
    assert_eq!(stop(), json!({}));
    post(cmd, json!({"exit_code":1,"violations":1}));
    post(cmd, json!(clean.to_string()));
    assert_eq!(stop()["decision"], "block");
}

#[test]
fn discover_local_checks_before_execution_without_trusting_recipes() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    let hook = |kind: &str, tool: &str| {
        call(
            home.path(),
            "codex-hook",
            json!({
                "cwd":root, "session_id":"fresh", "hook_event_name":kind, "tool_name":tool
            }),
        )
    };
    assert_eq!(hook("UserPromptSubmit", ""), json!({}));
    let sentinel = root.join("executed");
    fs::write(root.join("Makefile"),format!("X := $(shell touch {})\n.PHONY: quality\nquality: build\n\tprivate-marker\ncheck := bad\n# test:\n",sentinel.display())).unwrap();
    let prompt = hook("UserPromptSubmit", "").to_string();
    assert!(prompt.contains("make quality"));
    assert!(!prompt.contains("make test") && !prompt.contains("make check"));
    assert!(!sentinel.exists());
    fs::write(root.join("Makefile"), "verify:\n").unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"lint":"private-marker","test":false,"deploy":"private-marker"}}"#,
    )
    .unwrap();
    fs::write(root.join("pyproject.toml"), "[tool.ruff.lint]\n").unwrap();
    let output = hook("PostCompact", "");
    assert_eq!(output.as_object().unwrap().len(), 1);
    let compact = output["systemMessage"].as_str().unwrap();
    assert!(compact.contains("make verify") && !compact.contains("make quality"));
    assert!(compact.contains("lint") && !compact.contains("deploy"));
    assert!(compact.contains("ruff check --output-format=sarif"));
    for (kind, tool) in [
        ("PostToolUse", "apply_patch"),
        ("PostCompact", ""),
        ("UserPromptSubmit", ""),
    ] {
        assert_eq!(hook(kind, tool), json!({}));
    }
    for (session, agent) in [("fresh", "child"), ("another", "")] {
        let event = json!({"cwd":root,"session_id":session,"agent_id":agent,"hook_event_name":"UserPromptSubmit"});
        assert!(
            call(home.path(), "codex-hook", event.clone())
                .to_string()
                .contains("make verify")
        );
        assert_eq!(call(home.path(), "codex-hook", event), json!({}));
    }
    fs::write(root.join("Makefile"), "quality:\n").unwrap();
    assert!(
        hook("PostToolUse", "apply_patch")
            .to_string()
            .contains("make quality")
    );
    assert_eq!(hook("PostToolUse", "Bash"), json!({}));
    assert!(!home.path().join(".local/state/keiko/practice").exists());
    fs::write(root.join("package.json"), "{").unwrap();
    fs::write(root.join("pyproject.toml"), "[tool.ruff]\n".repeat(25000)).unwrap();
    fs::rename(root.join("Makefile"), home.path().join("external")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(home.path().join("external"), root.join("Makefile")).unwrap();
    assert_eq!(hook("UserPromptSubmit", ""), json!({}));
    fs::write(root.join("package.json"), r#"{"scripts":{"lint":"check"}}"#).unwrap();
    assert!(
        hook("UserPromptSubmit", "")
            .to_string()
            .contains("script lint")
    );
}

#[test]
fn automatic_workspace_checks_recheck_repairs_and_resist_policy_loss() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    let rules = root.join(".keiko/rules");
    fs::create_dir_all(&rules).unwrap();
    let policy = rules.join("quality.json");
    let source = json!({
        "checks":[{"kind":"require_file","path":"private-marker"}],
        "tools":[{"tool":"run_command","argv":["/usr/bin/touch","executed"]}]
    })
    .to_string();
    fs::write(&policy, &source).unwrap();
    fs::write(root.join("Makefile"), "quality:\n\ttouch executed\n").unwrap();
    let event = |kind: &str, draft: &str| {
        call(
            home.path(),
            "codex-hook",
            json!({
                "cwd":root,"session_id":"auto","hook_event_name":kind,
                "tool_name":"apply_patch","last_assistant_message":draft
            }),
        )
    };
    let stop = || event("Stop", "All checks passed.");
    let prompt = event("UserPromptSubmit", "").to_string();
    assert!(prompt.contains("make quality") && prompt.contains("keiko check"));
    assert_eq!(stop()["decision"], "block");
    assert_eq!(event("Stop", "One workspace check failed."), json!({}));
    let required = root.join("private-marker");
    fs::write(&required, "ok").unwrap();
    assert!(
        event("PostToolUse", "")
            .to_string()
            .contains("1 workspace check")
    );
    assert_eq!(stop(), json!({}));
    fs::remove_file(&required).unwrap();
    assert_eq!(stop()["decision"], "block");
    fs::write(&policy, source.replace("private-marker", "Makefile")).unwrap();
    assert_eq!(stop()["decision"], "block");
    fs::remove_file(&policy).unwrap();
    assert_eq!(stop()["decision"], "block");
    fs::write(&policy, "{").unwrap();
    assert!(stop()["reason"].as_str().unwrap().contains("incomplete"));
    fs::write(&policy, source).unwrap();
    fs::write(&required, "ok").unwrap();
    assert_eq!(stop(), json!({}));
    assert!(!root.join("executed").exists());
}

#[test]
fn verify_owned_scratch_disposal_without_deleting_user_data() {
    let home = tempfile::tempdir().unwrap();
    let scratch = tempfile::Builder::new().prefix("tmp.").tempdir().unwrap();
    let hook = |kind: &str| {
        call(
            home.path(),
            "codex-hook",
            json!({
                "session_id":"scratch","cwd":home.path(),"hook_event_name":kind,
                "tool_name":"Bash","tool_input":{"command":"mktemp -d"},
                "tool_response":scratch.path(),"last_assistant_message":"Ready to ship"
            }),
        )
    };
    assert!(
        hook("PostToolUse")
            .to_string()
            .contains("temporary allocation")
    );
    assert!(hook("PostCompact")["systemMessage"].is_string());
    assert_eq!(hook("Stop")["decision"], "block");
    assert!(scratch.path().exists());
    fs::remove_dir(scratch.path()).unwrap();
    assert_eq!(hook("Stop"), json!({}));
}

#[test]
fn reject_retained_binary_copies_without_blocking_staging() {
    let home = tempfile::tempdir().unwrap();
    let copy = |cmd: &str| {
        call(
            home.path(),
            "codex-hook",
            json!({
                "cwd":home.path(),"hook_event_name":"PreToolUse","tool_name":"Bash",
                "tool_input":{"command":cmd}
            }),
        )
    };
    for cmd in [
        "cp -p current prior-binary",
        "ditto Client.app Client.app.bak",
    ] {
        assert_eq!(
            copy(cmd)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
    }
    assert_eq!(copy("install -m 755 current stage"), json!({}));
}

#[test]
fn a_visual_release_needs_position_specific_evidence_and_native_confirmation() {
    use sha2::{Digest, Sha256};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let state = root.join(".local/state/keiko");
    let dir = state.join("evidence/form");
    let sessions = root.join(".codex/sessions");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&sessions).unwrap();
    let log = sessions.join("rollout-review.jsonl");
    let fields = json!({"address.kind":"residence","address.neighborhood":"present","duration.112-113":"computed:1","date":"first-available","link":"clickable"});
    let profile = json!([{"root":root,"triggers":[],"completion":[],"context":"","exclusions":[],"boundaries":[],
        "freshness":[{"topic":"form","max_age_seconds":3600,"invalidate":"source changed","guidance":"Check the form.","claims":{},
        "visual":{"trigger":"deploy live","preview":"deploy live --preview","release":"^deploy live (?P<candidate>v[0-9]+)$","expected":fields,"question":"Review form","options":["Confirm","Revise"]}}]}]);
    fs::write(state.join("scopes.json"), profile.to_string()).unwrap();
    let run = |cmd: &str| {
        call(
            &root,
            "codex-hook",
            json!({"hook_event_name":"PreToolUse","cwd":root,"tool_name":"Bash","tool_input":{"command":cmd},"session_id":"review","transcript_path":log}),
        )
    };
    let deploy = || run("deploy live v1");
    let denied = |v: Value| assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny");
    assert_eq!(run("deploy stage v1"), json!({}));
    assert_eq!(run("deploy live --preview"), json!({}));
    let probe = "if ps -p 42 -o command= |grep -Fq 'deploy live v1';then time /usr/bin/caffeinate -i -w 42;fi";
    assert_eq!(run(probe), json!({}));
    denied(run(&format!("{probe}; deploy live v1")));
    denied(run("ps -p 42 -o command= | grep -F \"$(deploy live v1)\""));
    denied(run("deploy live --preview; deploy live v1"));
    denied(deploy());
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let source = |revision: &str| {
        fs::write(
            dir.join("current.json"),
            json!({"topic":"form","value":"active","revision":revision,"checked_at":now})
                .to_string(),
        )
        .unwrap()
    };
    source("one");
    denied(deploy());
    let image = |color: u8| {
        let mut bytes = vec![];
        {
            let mut writer = png::Encoder::new(&mut bytes, 320, 240)
                .write_header()
                .unwrap();
            writer.write_image_data(&vec![color; 320 * 240]).unwrap();
        }
        fs::write(dir.join("review.png"), &bytes).unwrap();
        format!("{:x}", Sha256::digest(&bytes))
    };
    let digest = image(15);
    let submit = |map: &Value, digest: &str| {
        fs::write(
            dir.join("observed.json"),
            json!({"revision":"one","candidate":"v1","controls":map,"screenshot_sha256":digest})
                .to_string(),
        )
        .unwrap()
    };
    for (key, value) in [
        ("address.kind", "registration"),
        ("duration.112-113", "neighborhood"),
        ("address.neighborhood", "absent"),
        ("date", "today"),
        ("link", "plain-text"),
    ] {
        let mut wrong = fields.clone();
        wrong[key] = json!(value);
        submit(&wrong, &digest);
        assert!(deploy().to_string().contains("mappings"));
    }
    submit(&fields, &digest);
    let result = deploy();
    denied(result.clone());
    let why = result["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap();
    let question: Value =
        serde_json::from_str(why.split_once("exact question: ").unwrap().1).unwrap();
    let reply = |role: &str, answer: &str| {
        let responses = json!([{"question":question["title"],"answer":answer,"questionItemId":json!(["request_user_input_async","id",0]).to_string()}]);
        let rows = [
            json!({"type":"session_meta","payload":{"id":"review"}}),
            json!({"type":"response_item","payload":{"type":"function_call","status":"completed","name":"request_user_input_async","call_id":"id","arguments":json!({"questions":[question]}).to_string()}}),
            json!({"type":"response_item","payload":{"type":"message","role":role,"content":[{"type":"input_text","text":format!("<send_user_message_question_reply>{responses}</send_user_message_question_reply>")}]}}),
        ];
        fs::write(
            &log,
            rows.iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
    };
    reply("assistant", "Confirm");
    denied(deploy());
    reply("user", "Revise");
    denied(deploy());
    reply("user", "Confirm");
    assert_eq!(deploy(), json!({}));
    denied(run("deploy live v2"));
    source("two");
    denied(deploy());
    source("one");
    submit(&fields, &image(25));
    denied(deploy());
    fs::write(dir.join("review.png"), "invalid").unwrap();
    denied(deploy());
}

#[test]
fn delivery_requires_independent_readbacks_without_profiles() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let hook = |mut e: Value| {
        e["cwd"] = json!(root);
        e["session_id"] = json!(ID);
        call(&root, "codex-hook", e)
    };
    let api = |method: &str, url: &str, body: Value, result: Value| {
        hook(
            json!({"hook_event_name":"PostToolUse","tool_name":"http_request","tool_input":{"method":method,"url":url,"json":body},"tool_response":result}),
        )
    };
    let stop = |draft: &str| {
        hook(json!({"hook_event_name":"Stop","last_assistant_message":draft}))["decision"]
            == "block"
    };
    let patch = |url: &str| {
        api(
            "PATCH",
            url,
            json!({"field":"private-marker"}),
            json!({"status":200}),
        )
    };
    let read = |url: &str, value: &str| {
        api(
            "GET",
            url,
            json!(null),
            json!({"status":200,"json":{"field":value}}),
        )
    };
    let a = "https://example.invalid/a";
    let b = "https://example.invalid/b";
    patch(a);
    patch(b);
    read(a, "private-marker");
    read(b, "previous");
    assert!(stop("All checks passed."));
    assert!(!stop("The second change is still unverified."));
    assert!(hook(json!({"hook_event_name":"PostCompact"}))["systemMessage"].is_string());
    api(
        "GET",
        b,
        json!(null),
        json!({"status":503,"json":{"field":"private-marker"}}),
    );
    assert!(stop("All checks passed."));
    read(b, "private-marker");
    assert!(!stop("All checks passed."));
    assert!(!root.join(".local/state/keiko/scopes.json").exists());
}

#[test]
fn delivery_keeps_omitted_plan_steps_open_without_profiles() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let send = |kind: &str, plan: Value| {
        call(
            &root,
            "codex-hook",
            json!({"cwd":root,"session_id":ID,
 "hook_event_name":kind,"tool_name":"update_plan","tool_input":{"plan":plan},
 "tool_response":{"success":true},"last_assistant_message":"All checks passed."}),
        )
    };
    let partial = json!([{"step":"publish card","status":"completed"},{"step":"private-marker","status":"pending"}]);
    send("PostToolUse", partial.clone());
    assert_eq!(send("PostToolUse", partial), json!({}));
    send(
        "PostToolUse",
        json!([{"step":"publish card","status":"completed"}]),
    );
    assert_eq!(send("Stop", Value::Null)["decision"], "block");
    send(
        "PostToolUse",
        json!([{"step":"private-marker","status":"completed"}]),
    );
    assert_eq!(send("Stop", Value::Null), json!({}));
}

#[test]
fn quoted_times_do_not_request_live_delivery_checks() {
    let home = tempfile::tempdir().unwrap();
    for prompt in [
        "12:39 收到，12:40 補充，請分析為何重複確認",
        "請評估產品化",
        "meeting deadline at 17:30",
    ] {
        let result = call(
            home.path(),
            "codex-hook",
            json!({"cwd":home.path(),"session_id":ID,"hook_event_name":"UserPromptSubmit","prompt":prompt}),
        );
        assert!(!result.to_string().contains("access window"));
    }
}

#[test]
fn delivery_tracks_direct_shell_readback_and_rejects_failed_gets() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let send = |kind: &str, cmd: &str, code: i32| {
        call(
            &root,
            "codex-hook",
            json!({"cwd":root,"session_id":ID,"hook_event_name":kind,
        "tool_name":"exec_command","tool_input":{"cmd":cmd},"prompt":"access expires at 17:30",
        "tool_response":{"exit_code":code,"output":r#"{"item":4}"#},"last_assistant_message":"All checks passed."}),
        )
    };
    assert!(
        send("UserPromptSubmit", "", 0)
            .to_string()
            .contains("access window")
    );
    let get = "curl -fsS https://example.invalid/settings";
    send(
        "PostToolUse",
        r#"curl -fsS -X PATCH --json '{"item":4}' https://example.invalid/settings"#,
        0,
    );
    send("PostToolUse", get, 22);
    assert_eq!(send("Stop", "", 0)["decision"], "block");
    send("PostToolUse", get, 0);
    assert_eq!(send("Stop", "", 0), json!({}));
}

#[test]
fn delivery_tracks_agy_run_command_readback() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let send = |kind: &str, cmd: &str, code: i32| {
        call(
            &root,
            "codex-hook",
            json!({"cwd":root,"session_id":ID,"hook_event_name":kind,
        "tool_name":"run_command","tool_input":{"CommandLine":cmd},
        "tool_response":{"exit_code":code,"output":r#"{"item":9}"#},"last_assistant_message":"All checks passed."}),
        )
    };
    send(
        "PostToolUse",
        r#"curl -fsS -X PATCH --json '{"item":9}' https://example.invalid/settings"#,
        0,
    );
    assert_eq!(send("Stop", "", 0)["decision"], "block");
    send(
        "PostToolUse",
        "curl -fsS https://example.invalid/settings",
        0,
    );
    assert_eq!(send("Stop", "", 0), json!({}));
}
