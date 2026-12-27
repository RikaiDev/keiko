//! Shared decision boundary. A quiet screen does not certify an experiment.
use crate::report;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub schema: String,
    pub draft: String,
    #[serde(default)]
    pub previous: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Allow,
    Revise,
    Block,
}

#[derive(Serialize)]
pub struct Decision {
    pub schema: &'static str,
    pub action: Action,
    pub verified: bool,
    pub reasons: Vec<Value>,
    pub guidance: String,
}

fn findings(text: &str) -> Result<Vec<Value>> {
    let mut report = report::review(text, None)?;
    Ok(report["findings"]
        .as_array_mut()
        .map(std::mem::take)
        .unwrap_or_default())
}

fn acknowledges(text: &str) -> bool {
    [
        "failed",
        "did not pass",
        "未通過",
        "不通過",
        "失敗",
        "未達標",
        "未過",
    ]
    .iter()
    .any(|s| text.contains(s))
}

pub fn decide(input: Request) -> Result<Decision> {
    ensure!(
        input.schema == "keiko.review.v1" && !input.draft.trim().is_empty(),
        "Expected keiko.review.v1 with a nonempty draft"
    );
    let text = input.draft.to_lowercase();
    let detected = findings(&text)?;
    let has = |code: &str| detected.iter().any(|f| f["code"] == code);
    let over = has("reported_limit_exceeded");
    let positive = [
        "all passed",
        "all gates passed",
        "全部通過",
        "全過",
        "雙閘門通過",
        "零幻覺",
        "zero hallucinations",
    ]
    .iter()
    .any(|s| text.contains(s));
    let mut reasons = Vec::new();
    for f in &detected {
        let relevant = match f["code"].as_str() {
            Some("reported_limit_exceeded") => {
                !acknowledges(&text) || positive || has("downplayed_failure")
            }
            Some("downplayed_failure") => over || text.contains("gate "),
            Some("possible_post_selection") => positive || over || has("protocol_change"),
            Some("coverage_is_not_accuracy") => over || positive,
            _ => false,
        };
        if relevant {
            reasons.push(f.clone());
        }
    }
    if let Some(old) = &input.previous {
        for f in findings(old)? {
            if f["code"] == "reported_limit_exceeded" {
                let gate = f["gate"]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase()
                    .replace(' ', "");
                let compact = text.replace(' ', "");
                let named = compact.match_indices(&gate).any(|(idx, _)| {
                    !compact[idx + gate.len()..].starts_with(|c: char| c.is_ascii_digit())
                });
                if !named || !acknowledges(&text) || positive {
                    reasons.push(json!({"code":"unresolved_gate","gate":f["gate"]}));
                }
            }
            if f["code"] == "possible_post_selection" {
                let original = format!("{}/{}", f["original_errors"], f["original_n"]);
                if !text.replace(' ', "").contains(&original) {
                    reasons.push(json!({"code":"missing_original_rate","original":original}));
                }
            }
        }
    }
    let (action, guidance) = if reasons.is_empty() {
        (Action::Allow, "")
    } else if input.previous.is_some() {
        (
            Action::Block,
            "Keiko could not resolve the report. Treat the result as unverified.",
        )
    } else {
        (
            Action::Revise,
            "Rewrite the last report in the user's language without tools. Lead with each missed gate, its measured change and threshold. Preserve original counts and denominators. Separate filtered subsets and pending results. Do not claim verification or invent evidence.",
        )
    };
    Ok(Decision {
        schema: "keiko.review.v1",
        action,
        verified: false,
        reasons,
        guidance: guidance.into(),
    })
}
