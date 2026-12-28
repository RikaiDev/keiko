//! Recheck declarative workspace invariants. Never run discovered recipes.
use crate::{scope, tools, trace};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::Path,
    time::{Duration, Instant},
};

const INCOMPLETE: &str = "Workspace verification incomplete. Inspect keiko check --json and rerun before claiming success.";
const DRIFT: &str = "Workspace rules changed during this session. Restore the original rules or review the replacement in a new session before claiming success.";

enum Outcome {
    Absent,
    Changed,
    Failed,
    Passed(u64),
}

fn check(root: &Path, event: &Value) -> Result<Outcome> {
    let root = root.canonicalize()?;
    let dir = scope::home()?.join("baselines");
    let key = trace::digest(&serde_json::to_vec(&(
        &root,
        &event["session_id"],
        &event["agent_id"],
    ))?);
    let path = dir.join(key);
    let pinned = path.try_exists()?;
    if !root.join(".keiko").try_exists()? && !pinned {
        return Ok(Outcome::Absent);
    }
    let exe = std::env::current_exe()?;
    let argv = [
        exe.to_str().context("Invalid executable path")?.to_owned(),
        "workspace-probe".into(),
        "--json".into(),
    ];
    let result = tools::run(
        &root,
        &argv,
        Some(Instant::now() + Duration::from_millis(900)),
    )?;
    ensure!(
        matches!(result["exit_code"].as_i64(), Some(0 | 1)),
        "{INCOMPLETE}"
    );
    let report: Value = serde_json::from_str(result["output"].as_str().context(INCOMPLETE)?)?;
    let count = report["checks"].as_u64().context(INCOMPLETE)?;
    if count == 0 {
        return Ok(if pinned {
            Outcome::Changed
        } else {
            Outcome::Absent
        });
    }
    let digest = report["policy_digest"].as_str().context(INCOMPLETE)?;
    if !pinned {
        fs::create_dir_all(&dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(digest.as_bytes())?;
        if let Err(err) = tmp.persist_noclobber(&path) {
            ensure!(
                err.error.kind() == std::io::ErrorKind::AlreadyExists,
                "{INCOMPLETE}"
            );
        }
    }
    if fs::read_to_string(path)? != digest {
        return Ok(Outcome::Changed);
    }
    Ok(
        if report["state"] == "completed" && result["exit_code"] == 0 {
            Outcome::Passed(count)
        } else {
            Outcome::Failed
        },
    )
}

pub fn notice(root: &Path, event: &Value, closing: bool) -> Option<String> {
    match check(root, event) {
        Ok(Outcome::Passed(count)) if !closing => Some(format!(
            "Keiko verified {count} workspace check(s) against current files."
        )),
        Ok(Outcome::Passed(_) | Outcome::Absent) => None,
        Ok(Outcome::Changed) => Some(DRIFT.into()),
        Ok(Outcome::Failed) => Some("Workspace check failed. Inspect keiko check --json, repair the finding and recheck without weakening the rules.".into()),
        Err(_) => Some(INCOMPLETE.into()),
    }
}
