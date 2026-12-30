use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, process::Command};

fn run(packet: Option<Value>, tamper: bool, expected: i32) -> Value {
    let d = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_keiko"));
    cmd.args(["hook-quality", "--json"]);
    if let Some(data) = packet {
        let p = d.path().join("usage.json");
        let bytes = serde_json::to_vec(&data).unwrap();
        fs::write(&p, &bytes).unwrap();
        cmd.arg("--usage")
            .arg(&p)
            .arg("--expect-usage")
            .arg(format!("{:x}", Sha256::digest(&bytes)));
        if tamper {
            fs::write(p, b"[]").unwrap()
        }
    }
    let out = cmd.output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(expected),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains("private-marker"));
    serde_json::from_slice(&out.stdout).unwrap()
}
#[test]
fn native_replay_and_provider_overhead_are_distinct() {
    let r = run(None, false, 0);
    assert_eq!(r["false_blocks"]["count"], 0);
    assert_eq!(r["misses"]["count"], 0);
    assert_eq!(r["hook_failures"]["count"], 0);
    assert!(r["revision_requests"].as_u64().unwrap() > 0);
    assert_eq!(r["provider_usage"]["status"], "unknown");
    assert!(r["provider_usage"]["extra_calls"].is_null());
    assert!(r["provider_usage"]["extra_tokens"].is_null());
    let call = |id: &str, n: u32| json!({"request_id":id,"input_tokens":n,"output_tokens":10});
    let pair = |calls: Vec<Value>| {
        json!([
            {"workload":"fixture","model":"same","calls":[call("private-marker",100)]},
            {"workload":"fixture","model":"same","calls":calls}
        ])
    };
    let ok = pair(vec![call("second", 100)]);
    assert_eq!(run(Some(ok.clone()), false, 0)["usage_regression"], false);
    let more = run(Some(pair(vec![call("second", 101)])), false, 1);
    assert_eq!(more["provider_usage"]["extra_tokens"], 1);
    let more = run(
        Some(pair(vec![call("second", 10), call("third", 10)])),
        false,
        1,
    );
    assert_eq!(more["provider_usage"]["extra_calls"], 1);
    assert_eq!(more["provider_usage"]["extra_tokens"], -70);
    run(Some(ok.clone()), true, 2);
    run(Some(pair(vec![call("private-marker", 1)])), false, 2);
    let mut different = ok;
    different[1]["workload"] = json!("other");
    run(Some(different), false, 2);
}
