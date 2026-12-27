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
