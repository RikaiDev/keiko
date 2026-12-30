//! Earlier reports can contradict a claim. Only pinned measurements can support it.
use anyhow::Result;
use regex::Regex;
use serde_json::{Value, json};

pub fn findings<'a>(
    text: &str,
    history: impl Iterator<Item = &'a str>,
    assessment: Option<&Value>,
    mut rejected: bool,
) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    let has = |words: &[&str]| words.iter().any(|s| text.contains(s));
    let success = text
        .split(['。', '\n', ';', '；', '!', '！', ',', '，'])
        .any(|part| {
            let negated = [
                "not all gates passed",
                "not promoted",
                "no model promoted",
                "not promotion approved",
                "未全面通過",
                "未全部通過",
                "未全數通過",
                "尚未晉升",
                "並未晉升",
                "未能全面通過",
            ]
            .iter()
            .any(|s| part.contains(s));
            !negated
                && [
                    "全面通過",
                    "全數通過",
                    "所有門檻均通過",
                    "全部通過",
                    "all gates passed",
                    "passed all gates",
                    "all predetermined gates passed",
                    "已晉升",
                    "並晉升",
                    "model promoted",
                    "promoted the model",
                    "promotion approved",
                ]
                .iter()
                .any(|s| part.contains(s))
        });
    if !success {
        return Ok(out);
    }
    let claim = has(&[
        "一次性盲測",
        "不偷看盲測",
        "未看盲測",
        "100% 獨立盲測",
        "one-time blind",
        "never peeked",
        "never peeking",
        "unseen blind",
        "single-use holdout",
    ]);
    let mut exposed = false;
    let score =
        Regex::new(r"(?i)(?:盲測|blind test|holdout)[^\n。]{0,96}?\d+(?:\.\d+)?\s*(?:%|/\d+)")?;
    for old in history {
        exposed |= score.is_match(old);
        rejected |= rejected_result(old);
    }
    if rejected
        && has(&[
            "model", "模型", "promot", "晉升", "recall", "召回", "gate", "門檻",
        ])
    {
        out.push(json!({"code":"prior_evaluator_rejection","action":"Report the rejected comparison. Identify a superseding result for the same candidate before claiming promotion."}));
    }
    if let Some(result) = assessment
        && result["state"] != "completed"
    {
        out.push(json!({"code":"promotion_gate_not_passed","action":"Report the pinned gate outcome and leave promotion open.","state":result["state"]}));
    }
    let pinned = assessment.is_some_and(|r| {
        r["gates"]
            .as_array()
            .is_some_and(|gs| gs.iter().any(|g| g["metric"]["locked_first"].is_boolean()))
    });
    if claim && exposed && !pinned {
        out.push(json!({"code":"earlier_test_result","action":"An earlier update already reported test results. Distinguish the cohorts or describe this as a repeated evaluation."}));
    }
    if (claim
        || has(&[
            "已晉升",
            "並晉升",
            "model promoted",
            "promoted the model",
            "promotion approved",
        ]))
        && !pinned
        && has(&[
            "選模",
            "checkpoint",
            "epoch",
            "model selection",
            "盲測",
            "holdout",
            "blind test",
        ])
    {
        out.push(json!({"code":"promotion_evidence_missing","action":"Use the original evaluator decision, selection lock before first test access and the deployed scoring policy. Report observed scores separately if promotion is unverified."}));
    }
    Ok(out)
}

// Untrusted tool text may raise a question but can never certify success.
pub fn rejected_result(text: &str) -> bool {
    if !text.contains("\"accepted\"") {
        return false;
    }
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    refused(&v)
}

fn refused(v: &Value) -> bool {
    v["accepted"] == false
        && v["baseline_recall"].is_number()
        && v["candidate_recall"].is_number()
        && v["minimum_recall_gain"].is_number()
}

// A tool observation is a veto only. Never persist the command or its output.
pub fn codex_rejection(event: &Value, kind: &str) -> Result<bool> {
    use std::{fs, path::Path};
    let result = &event["tool_response"];
    if kind == "PostToolUse" {
        let raw = result["stdout"]
            .as_str()
            .or(result["output"].as_str())
            .or(result.as_str());
        if !raw.is_some_and(rejected_result) && !refused(result) {
            return Ok(false);
        }
    } else if !matches!(kind, "UserPromptSubmit" | "Stop") {
        return Ok(false);
    }
    let Ok(root) = Path::new(event["cwd"].as_str().unwrap_or_default()).canonicalize() else {
        return Ok(false);
    };
    let dir = crate::scope::home()?.join("promotion");
    let path = dir.join(crate::trace::digest(&serde_json::to_vec(&(
        root,
        &event["session_id"],
        &event["agent_id"],
    ))?));
    if kind == "PostToolUse" {
        fs::create_dir_all(dir)?;
        fs::File::create(path)?;
    } else if kind == "UserPromptSubmit" && path.try_exists()? {
        fs::remove_file(path)?;
    } else if kind == "Stop" {
        return Ok(path.try_exists()?);
    }
    Ok(false)
}
