use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn recover_scope_without_storing_messages_or_exporting_project_context() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".local/state/keiko");
    let project = home.path().join("project");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir(&project).unwrap();
    let profile = json!([{"root":project.canonicalize().unwrap(),"triggers":["import"],"context":"preview -> plan -> readback","completion":["all done"],"exclusions":["not all done"],"boundaries":[{"name":"plan","terms":["plan"]},{"name":"readback","terms":["readback"]}]}]);
    fs::write(dir.join("scopes.json"), profile.to_string()).unwrap();
    let call = |kind: &str, mut e: Value| {
        e["hook_event_name"] = json!(kind);
        if e["cwd"].is_null() {
            e["cwd"] = json!(project);
        }
        if e["session_id"].is_null() {
            e["session_id"] = json!("a");
        }
        let mut c = Command::new(env!("CARGO_BIN_EXE_keiko"))
            .arg("codex-hook")
            .env("HOME", home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all(e.to_string().as_bytes())
            .unwrap();
        let out = c.wait_with_output().unwrap();
        assert!(out.status.success());
        let s = String::from_utf8(out.stdout).unwrap();
        assert!(!s.contains("secret-marker"));
        serde_json::from_str::<Value>(&s).unwrap()
    };
    let answer = |text: &str| {
        let rows = json!([{"answer":text,"question":"Pause import before access expires?"}]);
        call(
            "UserPromptSubmit",
            json!({"prompt":format!("<send_user_message_question_reply>\n{rows}\n</send_user_message_question_reply>")}),
        )
    };
    assert_eq!(answer("Stage first"), json!({}));
    let start = call("UserPromptSubmit", json!({"prompt":"import secret-marker"}));
    assert_eq!(answer("import"), start);
    assert_eq!(answer("Stage first"), json!({}));
    assert_eq!(
        call("Stop", json!({"last_assistant_message":"Preview all done"}))["decision"],
        "block"
    );
    assert_eq!(
        start["hookSpecificOutput"]["additionalContext"],
        "preview -> plan -> readback"
    );
    assert_eq!(call("PostCompact", json!({})), json!({}));
    assert_eq!(call("PostToolUse", json!({"session_id":"b"})), json!({}));
    assert_eq!(
        call("PostToolUse", json!({"tool_response":"secret-marker"}))["hookSpecificOutput"]["hookEventName"],
        "PostToolUse"
    );
    assert_eq!(call("PostToolUse", json!({})), json!({}));
    let incidental = |kind: &str, mut data: Value| {
        data["session_id"] = json!("incidental");
        call(kind, data)
    };
    assert_eq!(
        incidental(
            "PostToolUse",
            json!({"tool_input":{"cmd":"ps | grep import-worker"}})
        ),
        json!({})
    );
    assert_eq!(incidental("PostCompact", json!({})), json!({}));
    assert_eq!(
        incidental("PostToolUse", json!({"tool_input":{"cmd":"git status"}})),
        json!({})
    );
    assert_eq!(
        incidental("UserPromptSubmit", json!({"prompt":"continue"})),
        json!({})
    );
    assert_eq!(
        incidental("Stop", json!({"last_assistant_message":"Preview all done"}))["decision"],
        "block"
    );
    assert_eq!(
        incidental("UserPromptSubmit", json!({"prompt":"import"})),
        start
    );
    incidental("UserPromptSubmit", json!({"prompt":"Different project"}));
    for text in [
        "Not all done. Preview all done.",
        "Not all done, but preview all done.",
        "Not all done，preview all done.",
        "Not all done; preview all done.",
        "Plan and readback are pending. Preview all done.",
        "Not all done。Preview all done。",
    ] {
        assert_eq!(
            call("Stop", json!({"last_assistant_message":text}))["decision"],
            "block",
            "{text}"
        );
    }
    let draft = "Preview all done";
    let blocked = call("Stop", json!({"last_assistant_message":draft}));
    assert_eq!(blocked["decision"], "block");
    assert!(
        blocked["reason"]
            .as_str()
            .unwrap()
            .contains("plan, readback")
    );
    assert_eq!(
        call(
            "Stop",
            json!({"last_assistant_message":draft,"stop_hook_active":true})
        )["decision"],
        Value::Null
    );
    assert_eq!(
        call(
            "Stop",
            json!({"last_assistant_message":"Not all done. Preview only."})
        ),
        json!({})
    );
    assert_eq!(
        call(
            "Stop",
            json!({"last_assistant_message":"Plan and readback all done."})
        ),
        json!({})
    );
    assert_eq!(
        call("UserPromptSubmit", json!({"prompt":"continue"})),
        start
    );
    assert_eq!(
        call(
            "UserPromptSubmit",
            json!({"prompt":"import","cwd":home.path()})
        ),
        json!({})
    );
    assert_eq!(
        call("UserPromptSubmit", json!({"prompt":"Different project"})),
        json!({})
    );
    assert_eq!(
        call("Stop", json!({"last_assistant_message":draft})),
        json!({})
    );
    assert_eq!(
        call(
            "PostToolUse",
            json!({"tool_input":{"path":"src/import"},"session_id":"b"})
        )["hookSpecificOutput"]["hookEventName"],
        "PostToolUse"
    );
    assert_eq!(
        call(
            "Stop",
            json!({"last_assistant_message":"Minor gap. 4.00% -> 4.87% exceeded Gate 8 <= 0.50 pp."})
        )["decision"],
        "block"
    );
    for item in dir.join("sessions").read_dir().unwrap() {
        let data: Value = serde_json::from_slice(&fs::read(item.unwrap().path()).unwrap()).unwrap();
        assert_eq!(data.as_object().unwrap().len(), 2);
        assert!(data["active"].is_boolean() && data["pending"].is_boolean());
    }
}
