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
    #[serde(default)]
    pub history: Vec<String>,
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

pub fn decide(input: Request, assessment: Option<&Value>, rejected: bool) -> Result<Decision> {
    ensure!(
        input.schema == "keiko.review.v1" && !input.draft.trim().is_empty(),
        "Expected keiko.review.v1 with a nonempty draft"
    );
    let text = input.draft.to_lowercase();
    let detected = report::screen(&text)?;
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
    let mut reasons = crate::promotion::findings(
        &text,
        input
            .history
            .iter()
            .chain(&input.previous)
            .map(String::as_str),
        assessment,
        rejected,
    )?;
    for f in &detected {
        let relevant = match f["code"].as_str() {
            Some("launch_needs_receipt") => f["advisory"] != true,
            Some("reported_limit_exceeded") => {
                !acknowledges(&text) || positive || has("downplayed_failure")
            }
            Some("downplayed_failure") => over || text.contains("gate "),
            Some("possible_post_selection") => positive || over || has("protocol_change"),
            Some("coverage_is_not_accuracy") => over || positive,
            // Only explicitly advisory findings may bypass revision.
            Some("protocol_change" | "future_result" | "aggregate_masks_regression") => false,
            _ => true,
        };
        if relevant {
            reasons.push(f.clone());
        }
    }
    let deferred = deferral(&text);
    if deferred {
        reasons.push(json!({"code":"unresolved_existing_finding"}));
    }
    if let Some(old) = &input.previous {
        if positive && reasons.is_empty() && !acknowledges(&text) {
            reasons.extend(crate::promotion::findings(
                &old.to_lowercase(),
                input.history.iter().map(String::as_str),
                assessment,
                rejected,
            )?);
        }
        for f in report::screen(old)? {
            if positive && f["advisory"] != true && f["code"] != "reported_limit_exceeded" {
                reasons.push(json!({"code":"unresolved_claim","finding":f["code"]}));
            }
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
            "Rewrite in the user's language using only available observations. Address each finding. Keep failed gates, thresholds, original counts and denominators visible. Separate measured results from pending checks. Mark missing evidence unknown. Do not invent evidence.",
        )
    };
    Ok(Decision {
        schema: "keiko.review.v1",
        action,
        verified: false,
        reasons,
        guidance: if deferred {
            crate::practice::FIX.into()
        } else {
            guidance.into()
        },
    })
}

fn deferral(text: &str) -> bool {
    text.split(['。', '！', '？', '\n', ';', '；', '.'])
        .any(|s| {
            let has = |terms: &[&str]| terms.iter().any(|term| s.contains(term));
            has(&[
                "既有",
                "既存",
                "原有",
                "早就存在",
                "不是本次",
                "非本次",
                "pre-existing",
                "preexisting",
                "already existed",
            ]) && has(&[
                "問題",
                "違規",
                "不合規",
                "警告",
                "錯誤",
                "複雜度",
                "技術債",
                "issue",
                "violation",
                "warning",
                "complexity",
                "error",
                "debt",
            ]) && has(&[
                "未處理",
                "不處理",
                "未修",
                "不修",
                "先擱",
                "略過",
                "不在本次",
                "留待",
                "不歸",
                "不屬於本次",
                "與本次無關",
                "非本次造成",
                "不是我本次造成",
                "不是我造成",
                "不在這次範圍",
                "非本次引入",
                "不是本次造成",
                "out of scope",
                "left unresolved",
                "not addressed",
                "not my change",
                "untouched",
                "ignored",
            ]) && !has(&[
                "權限不足",
                "無寫入權限",
                "唯讀",
                "permission denied",
                "read-only",
                "依你的指示",
                "per your request",
            ])
        })
}
