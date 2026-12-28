//! Operator-owned scope. Never turn workspace text into hook instructions.
use serde::Deserialize;
use std::path::PathBuf;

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
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Gap {
    pub signal: String,
    pub claim: String,
    pub guidance: String,
}

impl Gap {
    pub fn key(&self) -> anyhow::Result<String> {
        Ok(crate::trace::digest(&serde_json::to_vec(self)?))
    }
    pub fn matches(pattern: &str, text: &str) -> anyhow::Result<bool> {
        anyhow::ensure!(!pattern.trim().is_empty(), "Empty gap pattern");
        Ok(regex::RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()?
            .is_match(text))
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
    pub fn missing(&self, draft: &str) -> Vec<&str> {
        let text = draft.to_lowercase();
        if !contains(&text, &self.completion) || contains(&text, &self.exclusions) {
            return vec![];
        }
        self.boundaries
            .iter()
            .filter(|b| !contains(&text, &b.terms))
            .map(|b| b.name.as_str())
            .collect()
    }
}
