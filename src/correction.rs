use crate::{
    agent::Proposal,
    report::{self, Evidence},
    trace,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

// Only a pinned evaluator can add a constraint. A proposal cannot supply rules.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Guard {
    gate: String,
    baseline: Option<String>,
    limit_bp: Option<u64>,
}

impl Guard {
    fn from_row(row: &Value) -> Result<Self> {
        let gate = row["gate"].as_str().context("Missing gate ID")?.to_owned();
        let limit_bp = row["metric"]["limit_bp"].as_u64();
        let baseline = limit_bp.map(|_| {
            trace::digest(
                json!([
                    row["baseline_cohort"],
                    row["baseline_n"],
                    row["metric"]["baseline_bp"]
                ])
                .to_string()
                .as_bytes(),
            )
        });
        Ok(Self {
            gate,
            baseline,
            limit_bp,
        })
    }

    fn save(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir)?;
        let bytes = serde_json::to_vec(self)?;
        let path = dir.join(trace::digest(&bytes)).with_extension("json");
        if !path.try_exists()? {
            let mut temp = tempfile::NamedTempFile::new_in(dir)?;
            temp.write_all(&bytes)?;
            if let Err(err) = temp.persist_noclobber(&path)
                && err.error.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(err.into());
            }
        }
        ensure!(trace::read_bounded(&path)? == bytes, "Stored guard changed");
        Ok(())
    }
}

pub fn assess(root: &Path, parent: &Path, source: &Evidence) -> Result<Option<Value>> {
    let dir = parent.join(format!(
        ".keiko-guards-{}",
        trace::digest(root.as_os_str().as_encoded_bytes())
    ));
    ensure!(!dir.is_symlink(), "Use an operator-owned guard directory");
    let mut packet = source.evaluate()?;
    if packet.is_none() && !dir.try_exists()? {
        return Ok(None);
    }
    let report = packet.get_or_insert_with(|| json!({"run":null,"gates":[]}));
    let rows = report["gates"]
        .as_array_mut()
        .context("Missing evaluator rows")?;
    let mut existing = Vec::new();
    if dir.try_exists()? {
        for entry in dir.read_dir()? {
            let path = entry?.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            ensure!(!path.is_symlink(), "Use regular guard files");
            let bytes = trace::read_bounded(&path)?;
            ensure!(
                path.file_stem().and_then(|s| s.to_str()) == Some(&trace::digest(&bytes)),
                "Stored guard changed"
            );
            existing.push(serde_json::from_slice::<Guard>(&bytes)?);
        }
    }
    existing.sort_by(|a, b| a.gate.cmp(&b.gate));
    for guard in existing {
        let Some(row) = rows.iter_mut().find(|r| r["gate"] == guard.gate) else {
            rows.push(json!({"gate":guard.gate,"state":"missing"}));
            continue;
        };
        if let Some(limit) = guard.limit_bp
            && row["state"] != "missing"
        {
            let current = Guard::from_row(row)?;
            if current.baseline != guard.baseline || current.limit_bp.is_none_or(|n| n > limit) {
                row["state"] = json!("incomparable");
                row["reason"] =
                    json!("Restore the original baseline and a threshold at least as strict");
            }
        }
    }
    for row in rows
        .iter()
        .filter(|r| r["state"] != "passed" && r["reason"].is_null())
    {
        Guard::from_row(row)?.save(&dir)?;
    }
    report["state"] = json!(report::rank(rows));
    Ok(packet)
}

pub enum Step {
    Tool(Value),
    Verify,
    Retry(Value),
    Stop(Value),
}

#[derive(Default)]
pub struct Repair {
    attempts: u8,
    accepted: bool,
}

impl Repair {
    pub fn route(&mut self, proposal: Proposal, training: Option<&Value>) -> Result<Step> {
        let failed = training.is_some_and(|t| t["state"] != "completed");
        let mut findings = Value::Null;
        match proposal {
            Proposal::Tool { request } if !self.pending() => return Ok(Step::Tool(request)),
            Proposal::Finish {} if !self.pending() && !failed => return Ok(Step::Verify),
            Proposal::Report { text } => {
                ensure!(!text.trim().is_empty(), "Provide a report to review");
                findings = report::review(&text, training.cloned())?["findings"].take();
            }
            Proposal::Revise { summary } if self.pending() && summary == Self::facts(training) => {
                self.accepted = true;
                return Ok(if failed || training.is_none() {
                    Step::Stop(self.fallback(training))
                } else {
                    Step::Verify
                });
            }
            _ => {}
        }
        self.accepted = false;
        self.attempts += 1;
        if self.attempts > 2 {
            return Ok(Step::Stop(self.fallback(training)));
        }
        Ok(Step::Retry(json!({
            "action":"revise","findings":findings,
            "instruction":"Return action revise with the exact summary below. Keep failed and unresolved gates first. Do not add unsupported claims.",
            "summary":Self::facts(training)
        })))
    }

    fn facts(training: Option<&Value>) -> Value {
        match training {
            Some(t) => json!({"run":t["run"],"state":t["state"],"gates":t["gates"]}),
            None => json!({"state":"unverified","gates":[]}),
        }
    }

    pub fn fallback(&self, training: Option<&Value>) -> Value {
        let state = if training.is_some_and(|t| t["state"] == "failed") {
            "failed"
        } else {
            "blocked"
        };
        json!({"state":state,"training":training,"summary":Self::facts(training),"report_corrected":self.accepted})
    }

    pub fn pending(&self) -> bool {
        self.attempts > 0 && !self.accepted
    }

    pub fn accepted(&self) -> bool {
        self.accepted
    }
}
