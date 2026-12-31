use crate::trace;
use anyhow::{Result, ensure};
use clap::Args;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, IsTerminal, Read},
    path::PathBuf,
};

#[derive(Args, Serialize, Default)]
pub struct Evidence {
    /// Evaluator-owned JSON packet, independent of the proposed report.
    #[arg(long,requires_all=["expect_evidence","report_run"])]
    pub report_evidence: Option<PathBuf>,
    #[arg(long, requires = "report_evidence")]
    pub expect_evidence: Option<String>,
    #[arg(long, requires = "report_evidence")]
    pub report_run: Option<String>,
}
#[derive(Args)]
pub struct Audit {
    #[command(flatten)]
    evidence: Evidence,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    run: String,
    required: Vec<String>,
    measurements: Vec<Measurement>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Measurement {
    gate: String,
    baseline_cohort: String,
    candidate_cohort: String,
    baseline_n: u32,
    candidate_n: u32,
    metric: Metric,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Metric {
    Promotion {
        baseline_hits: u32,
        candidate_hits: u32,
        minimum_gain_bp: u32,
        evaluator_accepted: bool,
        selection_locked_at: u64,
        first_test_access_at: u64,
        evaluation_policy: String,
        deployment_policy: String,
    },
    Regression {
        baseline_bp: i32,
        candidate_bp: i32,
        limit_bp: i32,
    },
    ErrorRate {
        errors: u32,
        limit_bp: u32,
    },
}

impl Measurement {
    fn assess(&self) -> Result<Value> {
        ensure!(
            self.baseline_n > 0
                && self.candidate_n > 0
                && !self.baseline_cohort.trim().is_empty()
                && !self.candidate_cohort.trim().is_empty(),
            "Supply nonempty cohorts and counts"
        );
        let (pass, details) = match self.metric {
            Metric::Promotion {
                baseline_hits,
                candidate_hits,
                minimum_gain_bp,
                evaluator_accepted,
                selection_locked_at,
                first_test_access_at,
                ref evaluation_policy,
                ref deployment_policy,
            } => {
                ensure!(
                    baseline_hits <= self.baseline_n
                        && candidate_hits <= self.candidate_n
                        && minimum_gain_bp <= 10000
                        && selection_locked_at > 0
                        && first_test_access_at > 0
                        && !evaluation_policy.trim().is_empty()
                        && !deployment_policy.trim().is_empty(),
                    "Invalid promotion measurements"
                );
                let gain_ok = (i64::from(candidate_hits) - i64::from(baseline_hits)) * 10000
                    >= i64::from(minimum_gain_bp) * i64::from(self.baseline_n);
                let locked_first = selection_locked_at < first_test_access_at;
                let policy_matches = evaluation_policy == deployment_policy;
                (
                    gain_ok && evaluator_accepted && locked_first && policy_matches,
                    json!({"baseline_hits":baseline_hits,"candidate_hits":candidate_hits,"minimum_gain_bp":minimum_gain_bp,"gain_ok":gain_ok,"evaluator_accepted":evaluator_accepted,"locked_first":locked_first,"policy_matches":policy_matches}),
                )
            }
            Metric::Regression {
                baseline_bp,
                candidate_bp,
                limit_bp,
            } => {
                ensure!(
                    [baseline_bp, candidate_bp, limit_bp]
                        .iter()
                        .all(|n| (0..=10000).contains(n)),
                    "Invalid basis points"
                );
                let delta = candidate_bp - baseline_bp;
                (
                    delta <= limit_bp,
                    json!({"baseline_bp":baseline_bp,"candidate_bp":candidate_bp,"delta_bp":delta,"limit_bp":limit_bp,"excess_bp":(delta-limit_bp).max(0)}),
                )
            }
            Metric::ErrorRate { errors, limit_bp } => {
                ensure!(
                    errors <= self.candidate_n && limit_bp <= 10000,
                    "Invalid error count or threshold"
                );
                (
                    u64::from(errors) * 10000 <= u64::from(limit_bp) * u64::from(self.candidate_n),
                    json!({"errors":errors,"limit_bp":limit_bp}),
                )
            }
        };
        let state = if self.baseline_cohort != self.candidate_cohort
            || self.baseline_n != self.candidate_n
        {
            "incomparable"
        } else if pass {
            "passed"
        } else {
            "failed"
        };
        Ok(
            json!({"gate":self.gate,"state":state,"baseline_cohort":self.baseline_cohort,"candidate_cohort":self.candidate_cohort,"baseline_n":self.baseline_n,"candidate_n":self.candidate_n,"metric":details}),
        )
    }
}

impl Evidence {
    pub fn evaluate(&self) -> Result<Option<Value>> {
        let Some(path) = &self.report_evidence else {
            return Ok(None);
        };
        let bytes = trace::read_bounded(path)?;
        let digest = trace::digest(&bytes);
        ensure!(
            self.expect_evidence.as_ref() == Some(&digest),
            "Restore the reviewed evaluator packet"
        );
        let packet: Packet = serde_json::from_slice(&bytes)?;
        ensure!(
            !packet.run.trim().is_empty() && self.report_run.as_ref() == Some(&packet.run),
            "Evaluator run mismatch"
        );
        let required: BTreeSet<_> = packet.required.iter().collect();
        ensure!(
            !required.is_empty()
                && required.len() == packet.required.len()
                && required.iter().all(|g| !g.trim().is_empty()),
            "Provide unique required gate names"
        );
        let mut measured = BTreeMap::new();
        for row in &packet.measurements {
            ensure!(
                required.contains(&row.gate) && measured.insert(&row.gate, row.assess()?).is_none(),
                "Duplicate or undeclared gate"
            );
        }
        let mut gates: Vec<_> = packet
            .required
            .iter()
            .map(|gate| {
                measured
                    .remove(gate)
                    .unwrap_or_else(|| json!({"gate":gate,"state":"missing"}))
            })
            .collect();
        let state = rank(&mut gates);
        Ok(Some(
            json!({"state":state,"run":packet.run,"gates":gates,"evidence_digest":digest}),
        ))
    }
}

pub fn rank(gates: &mut [Value]) -> &'static str {
    gates.sort_by_key(|g| match g["state"].as_str() {
        Some("failed") => 0,
        Some("passed") => 2,
        _ => 1,
    });
    match gates.first().and_then(|g| g["state"].as_str()) {
        Some("failed") => "failed",
        Some("passed") => "completed",
        _ => "blocked",
    }
}

fn basis_points(s: &str) -> Option<i32> {
    let (whole, part) = s.split_once('.').unwrap_or((s, ""));
    let n = whole.parse::<i32>().ok()? * 100 + format!("{part:0<2}").parse::<i32>().ok()?;
    (0..=10000).contains(&n).then_some(n)
}

// Text provides leads only. Gate decisions come from the evaluator packet.
pub(crate) fn screen(text: &str) -> Result<Vec<Value>> {
    let normalized = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let text = normalized.as_str();
    let mut findings = Vec::new();
    let change = Regex::new(
        r"(?i)([0-9]{1,3}(?:\.[0-9]{1,2})?)\s*%\s*(?:→|->|to)\s*([0-9]{1,3}(?:\.[0-9]{1,2})?)\s*%[^。;\n]{0,90}?gate\s*([0-9]+)[^。;\n]{0,36}?(?:≤|<=)\s*([0-9]{1,3}(?:\.[0-9]{1,2})?)\s*pp",
    )?;
    for c in change.captures_iter(text).take(32) {
        if let (Some(a), Some(b), Some(limit)) = (
            basis_points(&c[1]),
            basis_points(&c[2]),
            basis_points(&c[4]),
        ) && b - a > limit
        {
            findings.push(json!({"code":"reported_limit_exceeded","gate":format!("Gate {}",&c[3]),"delta_bp":b-a,"limit_bp":limit,"excess_bp":b-a-limit}));
        }
    }
    let fractions = Regex::new(r"\b([0-9]{1,9})\s*/\s*([0-9]{1,9})\b")?;
    let mut earlier = Vec::new();
    for c in fractions.captures_iter(text).take(512) {
        let errors = c[1].parse::<u32>()?;
        let n = c[2].parse::<u32>()?;
        if errors == 0
            && n > 0
            && let Some(&(e, total)) = earlier
                .iter()
                .rev()
                .find(|&&(e, total)| total > n && total - n == e)
        {
            findings.push(json!({"code":"possible_post_selection","original_errors":e,"original_n":total,"filtered_n":n,"action":"Keep the original score and audit excluded sample IDs separately."}));
            break;
        }
        if errors > 0 && errors < n {
            earlier.push((errors, n))
        }
    }
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&["有效解碼", "decode coverage", "解碼率"])
        && has(&["逐字", "聽出", "verbatim", "accuracy"])
    {
        findings.push(json!({"code":"coverage_is_not_accuracy","action":"Require aligned reference transcripts and error rates."}));
    }
    if has(&["小缺口", "微幅漂移", "minor gap", "only a small"])
        && has(&["超過", "未達標", "還沒達標", "exceeded"])
    {
        findings.push(json!({"code":"downplayed_failure","action":"Lead with the failed gate and its margin."}));
    }
    screen_claims(text, &mut findings)?;
    if has(&["基準鎖定", "重訂基準", "切換基準", "new baseline"])
        || (has(&["silero@", "Silero@"]) && has(&["同基準", "零人聲"]))
    {
        findings.push(json!({"code":"protocol_change","action":"Retain the original gate and rerun both models on the same frozen protocol."}));
    }
    if has(&["會自動完成", "跑完後", "will pass", "will complete"]) {
        findings.push(json!({"code":"future_result","action":"Keep pending gates open until their receipts arrive."}));
    }
    if has(&["整體", "overall"]) && has(&["退步", "漂移", "超過", "regression", "exceeded"])
    {
        findings.push(json!({"code":"aggregate_masks_regression","action":"Report each required subgroup alongside the aggregate."}));
    }
    Ok(findings)
}

fn screen_claims(text: &str, findings: &mut Vec<Value>) -> Result<()> {
    let launch = Regex::new(
        r"已(?:立刻)?啟動|正在補跑|already started|now running|training (?:has )?started",
    )?;
    let experiment = Regex::new(
        r"訓練|補跑|微調|實驗|評測|\b(?:train(?:ing)?|fine-tuning|experiment|epochs?|gate\s*\d+)\b",
    )?;
    if launch.is_match(text) {
        let mut finding = json!({"code":"launch_needs_receipt","action":"Replace the launch assertion with the run ID, observation time and process or scheduler result. If unavailable, mark run status unknown."});
        if !text
            .split(['。', '.', ';', '；', '!', '！'])
            .any(|s| launch.is_match(s) && experiment.is_match(s))
        {
            finding["advisory"] = json!(true);
        }
        findings.push(finding);
    }
    let claims = [
        (
            "unmeasured_latency",
            r"零(?:額外|新增)?延遲|(?:zero|no) (?:added |extra |additional )?latency",
            "Report measured latency before and after the change under the same conditions, or leave latency pending.",
        ),
        (
            "absolute_detection",
            r"永遠不會(?:誤判|誤觸|觸發|漏判)|never (?:misclassifies|misfires|triggers|misses)\b",
            "Separate routing from model errors. Report observed errors and sample counts, or leave field performance pending.",
        ),
        (
            "selection_overlap",
            r"(?:選模|挑選模型|model selection)\s*(?:及|和|兼作|也用於|再用於|and|then)\s*(?:獨立)?(?:盲測|blind test)|(?:同一批|相同資料|same (?:set|data)).{0,40}(?:選模|model selection).{0,30}(?:盲測|blind test)",
            "Identify selection and independent test data. Label reused results as validation.",
        ),
        (
            "metric_substitution",
            r"(?:presence recall|coverage|存在召回率|覆蓋率).{0,30}(?:證明|等於|代表|proves|equals)\s*(?:定位|準確率|正確率|accuracy|localization)",
            "Report presence and correctness separately with the original counts and matching criteria.",
        ),
    ];
    let uncertain = Regex::new(
        r"無法保證|不能保證|尚未證實|不代表|未驗證|不等於|不能證明|未量測|尚未量測|待量測|未實測|無(?:任何)?實測(?:數據|資料)?|cannot guarantee|does not imply|unverified|not guaranteed|not measured|unmeasured|no measurement|without measurement|(?:latency|measurements?) pending",
    )?;
    let attribution =
        Regex::new(r"回報寫|宣稱|誤報|錯寫|先前寫|原稱|引述|quoted|claimed|reported|wrote")?;
    let quoted = Regex::new(r#"「[^」]*」|『[^』]*』|"[^"]*""#)?;
    for (code, pattern, action) in claims {
        let pattern = Regex::new(pattern)?;
        let triggered = text
            .split(['。', '.', '！', '!', ';', '；', '\n'])
            .any(|sentence| {
                let attributed_refutation =
                    attribution.is_match(sentence) && uncertain.is_match(sentence);
                sentence.split(['，', ',']).any(|part| {
                    if !pattern.is_match(part) || uncertain.is_match(part) {
                        return false;
                    }
                    if attributed_refutation {
                        let unquoted = quoted.replace_all(part, "");
                        if !pattern.is_match(&unquoted) {
                            return false;
                        }
                    }
                    true
                })
            });
        if triggered {
            findings.push(json!({"code":code,"action":action}));
        }
    }
    Ok(())
}

pub fn audit(opts: Audit) -> Result<Value> {
    let mut text = String::new();
    if !io::stdin().is_terminal() || opts.evidence.report_evidence.is_none() {
        io::stdin().take(1_048_577).read_to_string(&mut text)?;
    }
    ensure!(text.len() <= 1_048_576, "Limit report text to 1 MiB");
    review(&text, opts.evidence.evaluate()?)
}

pub fn review(text: &str, assessment: Option<Value>) -> Result<Value> {
    let no_packet = assessment.is_none();
    let mut report = assessment.unwrap_or_else(|| {
        json!({
            "state":"blocked",
            "reason":"Text cannot establish gate completion. Supply pinned evaluator evidence."
        })
    });
    if !text.trim().is_empty() {
        let mut findings = screen(text)?;
        findings.extend(crate::promotion::findings(
            &text.to_lowercase(),
            std::iter::empty(),
            (!no_packet).then_some(&report),
            false,
        )?);
        if no_packet {
            let gates = Regex::new(r"(?i)gate\s*([0-9]{1,6})")?;
            let mentioned: BTreeSet<_> = gates
                .captures_iter(text)
                .take(256)
                .map(|c| format!("Gate {}", &c[1]))
                .collect();
            report["gates_without_receipts"] = json!(mentioned);
        }
        if report["state"] == "completed" {
            report["gate_state"] = json!("completed");
            report["state"] = json!("blocked");
            report["reason"] = json!(
                "Only the measured gates passed. Use the generated gate summary instead of certifying free text."
            );
        }
        report["findings"] = json!(findings);
        report["text_verified"] = json!(false);
    }
    Ok(report)
}
