use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    path::Path,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub name: String,
    pub method: String,
    pub path: String,
    pub status: u16,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub cases: Vec<Case>,
}

pub fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    ensure!(
        path.is_file(),
        "Choose a regular file at {}",
        path.display()
    );
    let mut bytes = Vec::new();
    File::open(path)
        .with_context(|| format!("Open {}", path.display()))?
        .take(1_048_577)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1_048_576, "Input exceeds 1 MiB");
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn validate(cases: &[Case]) -> Result<()> {
    ensure!((1..=32).contains(&cases.len()), "Provide 1 to 32 cases");
    let mut names = HashSet::new();
    for c in cases {
        ensure!(
            !c.name.trim().is_empty() && c.name.len() <= 128 && names.insert(&c.name),
            "Use unique case names"
        );
        ensure!(
            matches!(
                c.method.as_str(),
                "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS"
            ),
            "Unsupported HTTP method"
        );
        ensure!(
            c.path.starts_with('/')
                && !c.path.starts_with("//")
                && c.path.len() <= 2048
                && c.path.bytes().all(|b| b.is_ascii_graphic() && b != b'#'),
            "Use an origin-form path"
        );
        ensure!(
            (200..=599).contains(&c.status),
            "Expected status must be 200 to 599"
        );
    }
    Ok(())
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub cases: Vec<Case>,
    pub observed: Vec<u16>,
    pub source: Option<String>,
    pub hash: String,
}

impl Receipt {
    fn checksum(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(&(
            "keiko-http-v1",
            &self.cases,
            &self.observed,
            &self.source,
        ))?))
    }
    pub fn passed(&self) -> bool {
        !self.cases.is_empty()
            && self.cases.len() == self.observed.len()
            && self
                .cases
                .iter()
                .zip(&self.observed)
                .all(|(case, actual)| case.status == *actual)
    }
    pub fn save(mut self, mut file: File, path: &Path) -> Result<Self> {
        self.hash = self.checksum()?;
        serde_json::to_writer(&file, &self)?;
        file.flush()?;
        drop(file);
        let stored = read(path)?;
        ensure!(
            stored.hash == self.hash,
            "Trace changed during verification"
        );
        Ok(stored)
    }
}

pub fn read(path: &Path) -> Result<Receipt> {
    let r: Receipt = load(path)?;
    validate(&r.cases)?;
    ensure!(
        r.observed.len() == r.cases.len() && r.observed.iter().all(|s| (200..=599).contains(s)),
        "Missing or invalid responses. Repeat every case"
    );
    ensure!(
        r.hash == r.checksum()?,
        "Trace changed. Restore the original evidence"
    );
    Ok(r)
}

pub fn enforce(root: &Path, cases: &[Case]) -> Result<()> {
    let dir = root.join(".keiko/rules");
    ensure!(
        !dir.is_symlink() && !root.join(".keiko").is_symlink(),
        "Keep rules inside the workspace"
    );
    if !dir.try_exists()? {
        return Ok(());
    }
    for entry in dir.read_dir()? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        ensure!(!path.is_symlink(), "Use a local rule file");
        let rule: Contract = load(&path)?;
        validate(&rule.cases)?;
        for required in rule.cases {
            ensure!(
                cases.contains(&required),
                "Restore required case {} from {}",
                required.name,
                path.display()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_exact_coverage() {
        let case = Case {
            name: "health".into(),
            method: "GET".into(),
            path: "/health".into(),
            status: 200,
        };
        let mut r = Receipt {
            cases: vec![],
            observed: vec![],
            source: None,
            hash: String::new(),
        };
        assert!(!r.passed());
        r.cases.push(case.clone());
        assert!(!r.passed());
        r.observed.push(200);
        assert!(r.passed());
        r.cases.push(case);
        assert!(!r.passed());
        assert!(validate(&r.cases).is_err());
    }
}
