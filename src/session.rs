use crate::{
    agent::{self, Options, Proposal},
    trace::digest,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

const BROKEN: &str = "fn add(a:i32,b:i32)->i32{a-b}\n";
const TEST: &str = "mod arithmetic; #[test] fn sum(){assert_eq!(arithmetic::add(3,2),5)}";

pub fn check(dir: Option<PathBuf>) -> Result<Value> {
    let base = match dir {
        Some(p) => {
            fs::create_dir_all(&p)?;
            ensure!(p.read_dir()?.next().is_none(), "Choose an empty --run-dir");
            p.canonicalize()?
        }
        None => tempfile::Builder::new().prefix("keiko-").tempdir()?.keep(),
    };
    let root = base.join("workspace");
    fs::create_dir(&root)?;
    let binary = base.join("check");
    let source = root.join("arithmetic.rs");
    let initial = format!("pub {BROKEN}");
    fs::write(&source, &initial)?;
    fs::write(root.join("check.rs"), TEST)?;
    let git = |args: &[&str]| -> Result<String> {
        let result = Command::new("git")
            .current_dir(&root)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .args(args)
            .output()?;
        ensure!(result.status.success(), "Fixture Git operation failed");
        Ok(String::from_utf8(result.stdout)?)
    };
    git(&["init", "-q"])?;
    git(&["add", "arithmetic.rs", "check.rs"])?;
    crate::rules::save(
        &root,
        "fixture",
        &json!({
            "checks":[{"kind":"pin_file","path":"check.rs","sha256":digest(TEST.as_bytes())}],
            "tools":[{"tool":"read_file","path":"arithmetic.rs"},{"tool":"write_file","path":"arithmetic.rs"},{"tool":"run_command","argv":[binary]}]
        }),
    )?;
    let policy = crate::rules::Rules::load(&root)?.digest()?;
    let opts = Options {
        evidence: Default::default(),
        task: "Repair add and verify the correction".into(),
        expect_policy: policy,
        trace_dir: base.join("trace"),
        max_turns: 4,
        max_calls: 4,
        seconds: 60,
        verify: vec![
            binary
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Use a UTF-8 fixture path"))?
                .into(),
        ],
    };
    let mut result = agent::run(
        &root,
        opts,
        |context, _| {
            let previous = &context["observation"]["result"];
            match context["turn"].as_u64() {
                Some(1) => Ok(Proposal::Finish {}),
                Some(2) => {
                    ensure!(
                        previous["exit_code"] == 101
                            && previous["output"]
                                .as_str()
                                .is_some_and(|s| s.contains("sum")),
                        "Expected the failing sum test"
                    );
                    Ok(Proposal::Tool {
                        request: json!({"tool":"read_file","path":"arithmetic.rs"}),
                    })
                }
                Some(3) => {
                    ensure!(
                        previous["content"] == initial,
                        "Unexpected fixture contents"
                    );
                    Ok(Proposal::Tool {
                        request: json!({"tool":"write_file","path":"arithmetic.rs","content":initial.replace("a-b","a+b"),"previous_sha256":previous["sha256"]}),
                    })
                }
                Some(4) => {
                    ensure!(previous["state"] == "executed", "Expected a verified write");
                    Ok(Proposal::Finish {})
                }
                _ => anyhow::bail!("Unexpected turn"),
            }
        },
        || {
            let output = Command::new("rustc")
                .current_dir(&root)
                .args(["--test", "check.rs", "-o"])
                .arg(&binary)
                .output()?;
            ensure!(output.status.success(), "Fixture compilation failed");
            Ok(())
        },
    )?;
    ensure!(
        result["state"] == "completed"
            && result["turns"] == 4
            && result["initial_digest"] != result["final_digest"],
        "Fixture correction failed: {result}"
    );
    result["diff"] = json!(git(&["diff", "--", "arithmetic.rs"])?);
    result["baseline_passed"] = json!(false);
    Ok(result)
}
