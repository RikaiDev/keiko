//! Operator evidence is shared across sessions. Model output cannot renew it.
use crate::{scope::Gap, trace};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    topic: String,
    max_age_seconds: std::num::NonZeroU64,
    invalidate: String,
    claims: BTreeMap<String, String>,
    guidance: String,
    on_request: Option<String>,
    #[serde(default)]
    pub actions: Vec<crate::action_guard::Guard>,
    pub visual: Option<crate::visual::Review>,
    collector_sha256: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    topic: String,
    revision: String,
    value: String,
    checked_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    collector_sha256: Option<String>,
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
    fn valid_topic(&self) -> bool {
        !self.topic.is_empty()
            && self
                .topic
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    }

    fn directory(&self, home: &Path) -> Result<std::path::PathBuf> {
        ensure!(self.valid_topic(), "Invalid evidence topic");
        Ok(home.join("evidence").join(&self.topic))
    }

    pub fn recheck(&self) -> String {
        if self.collector_sha256.is_some() && self.valid_topic() {
            format!(
                "{} Run keiko refresh-evidence -- {} in the scoped workspace. If blocked, report the source as unverified.",
                self.guidance, self.topic
            )
        } else {
            self.guidance.clone()
        }
    }

    pub fn on_prompt(&self, home: &Path, prompt: &str) -> Result<bool> {
        if !Gap::pattern(&self.invalidate)?.is_match(prompt) {
            let Some(pattern) = &self.on_request else {
                return Ok(false);
            };
            return Ok(Gap::pattern(pattern)?.is_match(prompt)
                && (self.visual.is_some() || self.current_value(home).is_err()));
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

    pub(crate) fn current_value(&self, home: &Path) -> Result<String> {
        Ok(self.current(home)?.value)
    }

    pub fn check_visual(
        &self,
        home: &Path,
        cmd: &str,
        event: Option<&serde_json::Value>,
    ) -> Result<()> {
        if let Some(review) = &self.visual
            && review.applies(cmd)?
        {
            let current = self.current(home).context(self.recheck())?;
            review
                .verify(&self.directory(home)?, &current.revision, cmd, event)
                .map_err(|e| anyhow::anyhow!("{} {e}", self.recheck()))?;
        }
        Ok(())
    }

    fn current(&self, home: &Path) -> Result<Receipt> {
        let at = now()?;
        let dir = self.directory(home)?;
        let path = dir.join("current.json");
        ensure!(
            path.symlink_metadata()?.is_file(),
            "Expected regular evidence file"
        );
        let receipt: Receipt = trace::load(&path)?;
        ensure!(
            !dir.join("pending").try_exists()?,
            "Source needs rechecking"
        );
        self.validate(&dir, &receipt, at)?;
        Ok(receipt)
    }

    fn validate(&self, dir: &Path, receipt: &Receipt, at: u64) -> Result<()> {
        ensure!(
            receipt.collector_sha256 == self.collector_sha256,
            "Evidence source changed"
        );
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
        Ok(())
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
        let current = self.current_value(home);
        Ok(matched.len() != 1 || current.as_ref().ok() != Some(matched[0]))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    topic: String,
    revision: String,
    value: String,
}

pub fn refresh(topic: &str) -> Result<serde_json::Value> {
    let home = crate::scope::home()?;
    let profile = crate::scope::resolve(&home, &std::env::current_dir()?)?
        .context("No matching workspace")?;
    let mut rules = profile.freshness.iter().filter(|r| r.topic == topic);
    let rule = rules.next().context("Unknown evidence topic")?;
    ensure!(rules.next().is_none(), "Ambiguous evidence topic");
    let pin = rule
        .collector_sha256
        .as_deref()
        .context("No registered collector")?;
    let dir = rule.directory(&home)?;
    let lease = fs::File::create(dir.join("refresh.lock"))?;
    lease.try_lock().context("Refresh already running")?;
    let pending = dir.join("pending");
    fs::File::create(&pending)?;
    let collector = dir.join("collect");
    ensure!(
        collector.symlink_metadata()?.is_file()
            && trace::digest(&trace::read_bounded(&collector)?) == pin,
        "Collector does not match the operator pin"
    );
    let checked_at = now()?;
    let result = crate::tools::run(
        &dir,
        &[collector.to_str().context("Non-UTF8 path")?.into()],
        None,
    )?;
    ensure!(
        result["state"] == "executed",
        "Source check failed. Review the configured source."
    );
    let reading: Reading = serde_json::from_str(result["output"].as_str().unwrap_or_default())
        .map_err(|_| anyhow::anyhow!("Expected one unambiguous source reading"))?;
    ensure!(
        reading.topic == topic && rule.claims.contains_key(&reading.value),
        "Unexpected topic or value"
    );
    let receipt = Receipt {
        topic: reading.topic,
        revision: reading.revision,
        value: reading.value,
        checked_at,
        collector_sha256: Some(pin.to_owned()),
    };
    // Do not hold the hook lock while waiting for external I/O.
    let lock = fs::File::create(home.join("sessions.lock"))?;
    lock.lock()?;
    let latest =
        crate::scope::resolve(&home, &std::env::current_dir()?)?.context("Workspace changed")?;
    ensure!(
        latest.freshness == profile.freshness,
        "Evidence policy changed"
    );
    rule.validate(&dir, &receipt, now()?)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    tmp.write_all(&serde_json::to_vec(&receipt)?)?;
    tmp.persist(dir.join("current.json"))?;
    fs::remove_file(pending)?;
    Ok(
        serde_json::json!({"state":"completed","topic":topic,"value":receipt.value,"revision":receipt.revision,"checked_at":checked_at}),
    )
}
