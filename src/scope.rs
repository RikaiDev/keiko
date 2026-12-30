//! Operator-owned scope. Never turn workspace text into hook instructions.
use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// A trusted operator may bind a reporting policy to workspaces or native
/// conversations. Never infer a binding from model text or execute project code.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportPolicy {
    #[serde(default)]
    observe_only: bool,
    roots: Vec<PathBuf>,
    agy_sessions: Vec<String>,
    rules: Vec<ReportRule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportRule {
    claim: String,
    guidance: String,
}

pub fn report_findings(cwd: &Path, agy_id: Option<&str>, draft: &str) -> Result<Vec<String>> {
    let file = home()?.join("report-policy.json");
    if !file.try_exists()? {
        return Ok(Vec::new());
    }
    let policies: Vec<ReportPolicy> = crate::trace::load(&file)?;
    let root = cwd.is_absolute().then(|| cwd.canonicalize().ok()).flatten();
    let mut messages = Vec::new();
    for policy in policies {
        let bound = agy_id.is_some_and(|id| policy.agy_sessions.iter().any(|s| s == id));
        if !bound
            && !root
                .as_ref()
                .is_some_and(|r| policy.roots.iter().any(|p| r.starts_with(p)))
        {
            continue;
        }
        for rule in policy.rules {
            if Gap::pattern(&rule.claim)?.is_match(draft) && !messages.contains(&rule.guidance) {
                if policy.observe_only {
                    let _ = crate::telemetry::append(serde_json::json!({
                        "action":"shadow_match","rule":crate::trace::digest(rule.claim.as_bytes()),
                        "host":if agy_id.is_some() {"agy"} else {"codex"}
                    }));
                } else {
                    messages.push(rule.guidance);
                }
            }
        }
    }
    Ok(messages)
}

pub fn home() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("HOME").context("Missing home")?).join(".local/state/keiko"))
}

pub fn resolve(home: &Path, cwd: &Path) -> Result<Option<Scope>> {
    let root = cwd.canonicalize()?;
    let profiles: Vec<Scope> = crate::trace::load(&home.join("scopes.json"))?;
    Ok(profiles
        .into_iter()
        .filter(|p| root.starts_with(&p.root))
        .max_by_key(|p| p.root.components().count()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub root: PathBuf,
    pub triggers: Vec<String>,
    pub context: String,
    pub completion: Vec<String>,
    pub exclusions: Vec<String>,
    pub boundaries: Vec<Boundary>,
    #[serde(default)]
    pub gaps: Vec<Gap>,
    #[serde(default)]
    pub learning: Vec<crate::learning::Lesson>,
    #[serde(default)]
    pub freshness: Vec<crate::freshness::Requirement>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Gap {
    // Keep legacy fingerprints stable when a profile omits its source.
    #[serde(default, skip_serializing_if = "SignalSource::is_either")]
    source: SignalSource,
    pub signal: String,
    pub claim: String,
    pub guidance: String,
}

#[derive(Default, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum SignalSource {
    Input,
    Output,
    Diagnostic,
    #[default]
    Either,
}

impl SignalSource {
    fn is_either(&self) -> bool {
        matches!(self, Self::Either)
    }
}

impl Gap {
    pub fn diagnostic(&self) -> bool {
        matches!(self.source, SignalSource::Diagnostic)
    }
    pub fn observed(&self, evidence: &crate::observation::Observation<'_>) -> anyhow::Result<bool> {
        let pattern = Self::pattern(&self.signal)?;
        Ok(match self.source {
            SignalSource::Input => pattern.is_match(&evidence.input),
            SignalSource::Output => pattern.is_match(&evidence.output),
            SignalSource::Diagnostic => evidence.diagnostic_matches(&pattern),
            SignalSource::Either => {
                pattern.is_match(&evidence.input) || pattern.is_match(&evidence.output)
            }
        })
    }

    pub fn key(&self) -> anyhow::Result<String> {
        Ok(crate::trace::digest(&serde_json::to_vec(self)?))
    }
    pub fn pattern(pattern: &str) -> anyhow::Result<regex::Regex> {
        anyhow::ensure!(!pattern.trim().is_empty(), "Empty gap pattern");
        Ok(regex::RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()?)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Boundary {
    pub name: String,
    pub terms: Vec<String>,
}

fn contains(text: &str, terms: &[String]) -> bool {
    terms
        .iter()
        .any(|t| !t.is_empty() && text.contains(&t.to_lowercase()))
}

impl Scope {
    pub fn relevant(&self, text: &str) -> bool {
        contains(&text.to_lowercase(), &self.triggers)
    }
    pub fn continues(&self, prompt: &str, active: bool) -> bool {
        let text = prompt.trim().to_lowercase();
        if ["new task", "start over", "新任務", "重新開始"]
            .iter()
            .any(|p| text.starts_with(p))
        {
            return false;
        }
        let request = text
            .strip_prefix("please ")
            .or_else(|| text.strip_prefix('請'))
            .unwrap_or(&text)
            .trim_start();
        let first = request
            .split(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or_default();
        matches!(first, "continue" | "resume" | "好")
            || ["繼續", "接著做", "下一步", "接續"]
                .iter()
                .any(|p| request.starts_with(p))
            || (active && self.relevant(&text))
    }

    pub fn claims<'a>(&self, draft: &'a str) -> Vec<&'a str> {
        let mut claims = Vec::new();
        for sentence in draft
            .split(['\n', '。', '！', '？', ';', '；', '!', '?'])
            .flat_map(|line| line.split(". "))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if contains(sentence, &self.exclusions) {
                claims.extend(
                    sentence
                        .split([',', '，'])
                        .map(str::trim)
                        .filter(|part| !part.is_empty() && !contains(part, &self.exclusions)),
                );
            } else {
                claims.push(sentence);
            }
        }
        claims
    }

    pub fn missing(&self, claims: &[&str]) -> Vec<&str> {
        let mut missing = Vec::new();
        for claim in claims.iter().filter(|c| contains(c, &self.completion)) {
            for boundary in &self.boundaries {
                let name = boundary.name.as_str();
                if !contains(claim, &boundary.terms) && !missing.contains(&name) {
                    missing.push(name);
                }
            }
        }
        missing
    }
}

#[cfg(test)]
mod tests {
    use super::Gap;

    #[test]
    fn legacy_signal_keeps_its_state_key_and_invalid_sources_fail_closed() {
        let raw = r#"{"signal":"old","claim":"done","guidance":"check"}"#;
        let gap: Gap = serde_json::from_str(raw).unwrap();
        assert_eq!(gap.key().unwrap(), crate::trace::digest(raw.as_bytes()));
        let mut updated = serde_json::to_value(gap).unwrap();
        updated["source"] = "output".into();
        let scoped: Gap = serde_json::from_value(updated.clone()).unwrap();
        assert_ne!(scoped.key().unwrap(), crate::trace::digest(raw.as_bytes()));
        updated["source"] = "ouptut".into();
        assert!(serde_json::from_value::<Gap>(updated).is_err());
    }
}
