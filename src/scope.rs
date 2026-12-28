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
