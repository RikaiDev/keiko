//! Operator evidence is shared across sessions. Model output cannot renew it.
use crate::{scope::Gap, trace};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    topic: String,
    max_age_seconds: std::num::NonZeroU64,
    invalidate: String,
    claims: BTreeMap<String, String>,
    pub guidance: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    topic: String,
    revision: String,
    value: String,
    checked_at: u64,
}

#[derive(Serialize, Deserialize)]
struct Revocation {
    at: u64,
    revision_hash: Option<String>,
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

impl Requirement {
    fn directory(&self, home: &Path) -> Result<std::path::PathBuf> {
        ensure!(
            !self.topic.is_empty()
                && self
                    .topic
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
            "Invalid evidence topic"
        );
        Ok(home.join("evidence").join(&self.topic))
    }

    pub fn invalidate(&self, home: &Path, prompt: &str) -> Result<bool> {
        if !Gap::pattern(&self.invalidate)?.is_match(prompt) {
            return Ok(false);
        }
        let dir = self.directory(home)?;
        fs::create_dir_all(&dir)?;
        let previous = trace::load::<Receipt>(&dir.join("current.json")).ok();
        let revocation = Revocation {
            at: now()?,
            revision_hash: previous.map(|r| trace::digest(r.revision.as_bytes())),
        };
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(&serde_json::to_vec(&revocation)?)?;
        tmp.persist(dir.join("revoked.json"))?;
        Ok(true)
    }

    fn current(&self, home: &Path, at: u64) -> Result<String> {
        let dir = self.directory(home)?;
        let path = dir.join("current.json");
        ensure!(
            path.symlink_metadata()?.is_file(),
            "Expected regular evidence file"
        );
        let receipt: Receipt = trace::load(&path)?;
        ensure!(receipt.topic == self.topic, "Wrong evidence topic");
        ensure!(
            !receipt.revision.trim().is_empty(),
            "Missing source revision"
        );
        ensure!(
            at.checked_sub(receipt.checked_at)
                .is_some_and(|age| age < self.max_age_seconds.get()),
            "Expired or future evidence"
        );
        let revoked = dir.join("revoked.json");
        if revoked.try_exists()? {
            let fence: Revocation = trace::load(&revoked)?;
            ensure!(
                receipt.checked_at > fence.at
                    && fence.revision_hash != Some(trace::digest(receipt.revision.as_bytes())),
                "Superseded evidence"
            );
        }
        Ok(receipt.value)
    }

    pub fn needs_review(&self, home: &Path, claims: &[&str]) -> Result<bool> {
        let mut matched = Vec::new();
        for (value, expression) in &self.claims {
            let pattern = Gap::pattern(expression)?;
            if claims.iter().any(|claim| pattern.is_match(claim)) {
                matched.push(value);
            }
        }
        if matched.is_empty() {
            return Ok(false);
        }
        let current = self.current(home, now()?);
        Ok(matched.len() != 1 || current.as_ref().ok() != Some(matched[0]))
    }
}
