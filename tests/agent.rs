use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};
use tempfile::{TempDir, tempdir};

const BIN: &str = env!("CARGO_BIN_EXE_keiko");
struct Fixture {
    base: TempDir,
    pin: String,
}
impl Fixture {
    fn new() -> Self {
        let base = tempdir().unwrap();
        let root = base.path().join("work");
        fs::create_dir_all(root.join(".keiko/rules")).unwrap();
        fs::write(root.join("answer"), "bad").unwrap();
        fs::write(root.join("expected"), "good").unwrap();
        fs::write(
            root.join(".keiko/rules/agent.json"),
            json!({
              "checks":[{"kind":"require_file","path":"expected"}],
              "tools":[{"tool":"read_file","path":"answer"},{"tool":"write_file","path":"answer"},
              {"tool":"run_command","argv":["/usr/bin/cmp","answer","expected"]},
              {"tool":"run_command","argv":["/usr/bin/touch","changed"]}]
            })
            .to_string(),
        )
        .unwrap();
        let out = Command::new(BIN)
            .current_dir(root)
            .args(["check", "--json"])
            .output()
            .unwrap();
        let pin = serde_json::from_slice::<Value>(&out.stdout).unwrap()["policy_digest"]
            .as_str()
            .unwrap()
            .to_string();
        Self { base, pin }
    }
    fn command(&self, extra: &[&str]) -> Command {
        let mut cmd = Command::new(BIN);
        cmd.current_dir(self.base.path().join("work"))
            .args([
                "session",
                "--task",
                "Repair the answer",
                "--expect-policy",
                &self.pin,
                "--trace-dir",
                "../logs",
            ])
            .args(extra);
        if !extra.contains(&"--verify") {
            cmd.args(["--verify", "/usr/bin/cmp", "answer", "expected"]);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
        cmd
    }
    fn run(&self, args: &[&str], input: &str, code: i32) -> Value {
        let mut child = self.command(args).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        let result: Value = serde_json::from_slice(
            out.stdout
                .split(|b| *b == b'\n')
                .rfind(|s| !s.is_empty())
                .unwrap(),
        )
        .unwrap();
        assert_ne!(result["state"], "completed");
        result
    }
}

#[test]
fn provider_can_correct_only_after_receiving_the_failed_verification() {
    let f = Fixture::new();
    let mut child = f.command(&[]).spawn().unwrap();
    let mut writer = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(next()["turn"], 1);
    let finish = json!({"action":"finish"});
    writeln!(writer, "{finish}").unwrap();
    let failure = next();
    assert_eq!(failure["observation"]["action"], "verify");
    assert_eq!(failure["observation"]["result"]["exit_code"], 1);
    let read = json!({"action":"tool","request":{"tool":"read_file","path":"answer"}});
    writeln!(writer, "{read}").unwrap();
    let content = next();
    let observed = &content["observation"]["result"];
    assert_eq!(observed["content"], "bad");
    let edit = json!({"action":"tool","request":{"tool":"write_file","path":"answer","content":"good","previous_sha256":observed["sha256"]}});
    writeln!(writer, "{edit}").unwrap();
    assert_eq!(next()["observation"]["result"]["state"], "executed");
    writeln!(writer, "{finish}").unwrap();
    let result = next();
    assert_eq!(result["state"], "completed", "{result}");
    assert_eq!(result["verified"], true);
    assert_eq!(result["calls"], 4);
    assert_ne!(result["initial_digest"], result["final_digest"]);
    assert!(child.wait().unwrap().success());
    let trace: Value =
        serde_json::from_slice(&fs::read(f.base.path().join("logs/session.json")).unwrap())
            .unwrap();
    assert_eq!(trace["result"], result);
    assert_eq!(trace["events"].as_array().unwrap().len(), 4);
}

#[test]
fn stop_before_an_extra_call_or_turn() {
    for flag in ["--max-turns", "--max-calls"] {
        let f = Fixture::new();
        let result = f.run(
            &[flag, "1"],
            "{\"action\":\"finish\"}\n{\"action\":\"finish\"}\n",
            1,
        );
        assert_eq!(result["calls"], 1);
        assert!(result["reason"].as_str().unwrap().contains("budget"));
        assert!(!f.base.path().join("logs/call-002.jsonl").exists());
    }
}

#[test]
fn refuse_false_completion_and_provider_overrides() {
    let f = Fixture::new();
    let result = f.run(&[], r#"{"action":"finish","verify":["/usr/bin/true"]}"#, 1);
    assert_eq!(result["calls"], 0);
    let f = Fixture::new();
    let result = f.run(
        &[],
        r#"{"action":"tool","request":{"tool":"read_file","path":"expected"}}"#,
        2,
    );
    assert_eq!(result["state"], "blocked");
    let f = Fixture::new();
    let result = f.run(
        &["--verify", "/usr/bin/touch", "changed"],
        r#"{"action":"finish"}"#,
        1,
    );
    assert!(
        result["reason"]
            .as_str()
            .unwrap()
            .contains("changed during verification")
    );
}

#[test]
fn missing_or_silent_provider_cannot_complete() {
    let f = Fixture::new();
    let result = f.run(&[], "", 1);
    assert_eq!(result["calls"], 0);
    let f = Fixture::new();
    let mut child = f.command(&["--seconds", "1"]).spawn().unwrap();
    let _open = child.stdin.take().unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("deadline"));
}

#[test]
fn historical_trace_edits_invalidate_verified_completion() {
    let f = Fixture::new();
    fs::write(f.base.path().join("work/answer"), "good").unwrap();
    let mut child = f.command(&[]).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    lines.next().unwrap().unwrap();
    let read = json!({"action":"tool","request":{"tool":"read_file","path":"answer"}});
    writeln!(input, "{read}").unwrap();
    lines.next().unwrap().unwrap();
    fs::write(f.base.path().join("logs/call-001.jsonl"), "edited").unwrap();
    writeln!(input, "{}", json!({"action":"finish"})).unwrap();
    assert!(
        lines
            .next()
            .unwrap()
            .unwrap()
            .contains("Tool trace changed")
    );
    assert_eq!(child.wait().unwrap().code(), Some(1));
}
