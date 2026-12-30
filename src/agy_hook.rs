//! Map native hook frames to the shared report decision. Never return draft text.
use crate::review::{self, Action, Request};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};

const MARK: &str = "[keiko.review.v1]";
const LIMIT: u64 = 1_048_576;

fn transcript(event: &Value) -> Result<Vec<Value>> {
    let id = event["conversationId"].as_str().context("Missing ID")?;
    ensure!(
        id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
        "Invalid ID"
    );
    let base = PathBuf::from(std::env::var_os("HOME").context("Missing home")?)
        .canonicalize()?
        .join(".gemini/antigravity-cli/brain")
        .join(id);
    let path = PathBuf::from(
        event["transcriptPath"]
            .as_str()
            .context("Missing transcript")?,
    );
    ensure!(
        path.canonicalize()? == base.join(".system_generated/logs/transcript_full.jsonl")
            && path.is_file(),
        "Unexpected transcript"
    );
    let mut f = File::open(path)?;
    let start = f.metadata()?.len().saturating_sub(LIMIT);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(LIMIT).read_to_end(&mut buf)?;
    let lines = buf
        .split(|b| *b == b'\n')
        .skip(usize::from(start > 0))
        .filter(|l| !l.is_empty());
    let mut turn = Vec::new();
    for line in lines {
        let row: Value = serde_json::from_slice(line)?;
        if row["type"] == "USER_INPUT" {
            turn.clear();
        }
        if row["type"] == "PLANNER_RESPONSE"
            || row["type"] == "SYSTEM_MESSAGE"
            || row["type"] == "GENERIC"
        {
            turn.push(row);
        }
    }
    Ok(turn)
}

pub fn handle(event: Value) -> Result<Value> {
    let stop = match event["hookEventName"].as_str() {
        Some("PostInvocation") => false,
        Some("Stop")
            if event["terminationReason"] == "NO_TOOL_CALL"
                && event["continuationActive"] != true =>
        {
            true
        }
        _ => return Ok(json!({})),
    };
    let rows = transcript(&event)?;
    let Some((index, row)) = rows
        .iter()
        .enumerate()
        .rev()
        .find(|(_, r)| r["type"] == "PLANNER_RESPONSE")
    else {
        return Ok(json!({}));
    };
    if row["status"] != "DONE"
        || row["source"] != "MODEL"
        || row["tool_calls"].as_array().is_some_and(|a| !a.is_empty())
        || (!stop && row["step_index"].as_u64() < event["initialNumSteps"].as_u64())
    {
        return Ok(json!({}));
    }
    let Some(draft) = row["content"].as_str().filter(|s| !s.trim().is_empty()) else {
        return Ok(json!({}));
    };
    let marker = rows.iter().rposition(|r| {
        r["type"] == "SYSTEM_MESSAGE"
            && r["source"] == "SYSTEM_SDK"
            && r["content"].as_str().is_some_and(|s| s.contains(MARK))
    });
    if marker.is_some_and(|m| m >= index || stop) {
        return Ok(json!({}));
    }
    let prior = marker
        .and_then(|m| {
            rows[..m]
                .iter()
                .rev()
                .find(|r| r["type"] == "PLANNER_RESPONSE")
        })
        .and_then(|r| r["content"].as_str());
    let cwd = event["cwd"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    let findings = crate::scope::report_findings(&cwd, event["conversationId"].as_str(), draft)?;
    let mut decision = review::decide(
        Request {
            schema: "keiko.review.v1".into(),
            draft: draft.into(),
            previous: prior.map(str::to_owned),
            history: rows[..index]
                .iter()
                .filter(|r| {
                    r["status"] == "DONE"
                        && (r["type"] == "GENERIC"
                            || (r["type"] == "PLANNER_RESPONSE"
                                && r["source"] == "MODEL"
                                && r["tool_calls"].as_array().is_none_or(Vec::is_empty)))
                })
                .filter_map(|r| r["content"].as_str().map(str::to_owned))
                .collect(),
        },
        None,
        false,
    )?;
    if !findings.is_empty() {
        if decision.action == Action::Allow {
            decision.action = if prior.is_some() {
                Action::Block
            } else {
                Action::Revise
            };
            decision.guidance = "Narrow the report to observed evidence. Do not rerun work.".into();
        }
        decision.reasons.extend(
            findings
                .into_iter()
                .map(|s| json!({"code":"unsupported_claim","guidance":s})),
        );
    }
    let message = format!(
        "{MARK} {} {}",
        decision.guidance,
        decision
            .reasons
            .iter()
            .take(8)
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    );
    Ok(match decision.action {
        Action::Allow => json!({}),
        Action::Revise if stop => json!({"decision":"continue","reason":message}),
        Action::Revise => {
            json!({"terminationBehavior":"force_continue","injectSteps":[{"systemMessage":{"systemMessage":message}}]})
        }
        Action::Block => {
            json!({"terminationBehavior":"terminate","injectSteps":[{"errorMessage":{"userMessage":message}}]})
        }
    })
}
