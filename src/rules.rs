use crate::trace::{self, Case, Contract};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Check {
    RequireFile {
        path: PathBuf,
    },
    PinFile {
        path: PathBuf,
        sha256: String,
    },
    ForbidNames {
        names: Vec<String>,
        suffixes: Vec<String>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Workspace {
    checks: Vec<Check>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Rule {
    Http(Contract),
    Workspace(Workspace),
}

#[derive(Default, Serialize)]
pub struct Rules(BTreeMap<String, Rule>);

fn directory(root: &Path) -> Result<PathBuf> {
    let parent = root.join(".keiko");
    let dir = parent.join("rules");
    ensure!(
        !parent.is_symlink() && !dir.is_symlink(),
        "Keep rules inside the workspace"
    );
    Ok(dir)
}

pub fn save(root: &Path, name: &str, rule: &impl Serialize) -> Result<PathBuf> {
    ensure!(
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "Use letters, digits or hyphens for the rule name"
    );
    let dir = directory(root)?;
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{name}.json"));
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer_pretty(&mut temp, rule)?;
    temp.persist_noclobber(&path)
        .with_context(|| format!("Choose a fresh rule name for {}", path.display()))?;
    Ok(path)
}

fn local(root: &Path, path: &Path) -> Result<PathBuf> {
    let mut file = root.to_owned();
    for part in path.components() {
        ensure!(
            matches!(part, Component::Normal(_)),
            "Use a workspace-relative file path"
        );
        file.push(part);
        ensure!(
            !file.is_symlink(),
            "Remove the symlink at {}",
            file.display()
        );
    }
    ensure!(file.is_file(), "Restore required file {}", path.display());
    Ok(file)
}

fn hash(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

pub fn protect(root: &Path, path: PathBuf, name: &str) -> Result<Value> {
    let sha256 = hash(&local(root, &path)?)?;
    let saved = save(
        root,
        name,
        &Workspace {
            checks: vec![Check::PinFile { path, sha256 }],
        },
    )?;
    Ok(json!({"state":"completed","rule":saved}))
}

fn scan(root: &Path, names: &[String], suffixes: &[String]) -> Result<()> {
    ensure!(
        !(names.is_empty() && suffixes.is_empty())
            && names
                .iter()
                .chain(suffixes)
                .all(|s| !s.is_empty() && !s.contains('/')),
        "Provide file names or suffixes without directories"
    );
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in dir.read_dir()? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".git" || (dir == root && name == "target" && entry.file_type()?.is_dir()) {
                continue;
            }
            ensure!(
                !names.iter().any(|n| n == &name) && !suffixes.iter().any(|s| name.ends_with(s)),
                "Remove forbidden entry {}",
                entry.path().display()
            );
            if entry.file_type()?.is_dir() {
                pending.push(entry.path())
            }
        }
    }
    Ok(())
}

impl Rules {
    pub fn load(root: &Path) -> Result<Self> {
        let dir = directory(root)?;
        let mut rules = Self::default();
        if !dir.try_exists()? {
            return Ok(rules);
        }
        for entry in dir.read_dir()? {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            ensure!(!path.is_symlink(), "Use a local rule file");
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .context("Use UTF-8 rule names")?;
            let rule =
                trace::load(&path).with_context(|| format!("Check rule {}", path.display()))?;
            match &rule {
                Rule::Http(c) => trace::validate(&c.cases)?,
                Rule::Workspace(w) => ensure!(!w.checks.is_empty(), "Add checks to rule {name}"),
            }
            rules.0.insert(name.to_owned(), rule);
        }
        Ok(rules)
    }

    pub fn digest(&self) -> Result<String> {
        Ok(trace::digest(&serde_json::to_vec(self)?))
    }

    pub fn reviewed_digest(&self, expected: Option<&str>) -> Result<String> {
        let digest = self.digest()?;
        if let Some(pin) = expected {
            ensure!(
                pin == digest,
                "Rules changed. Restore the reviewed rule set"
            );
        }
        Ok(digest)
    }

    pub fn enforce(&self, root: &Path, cases: Option<&[Case]>) -> Result<usize> {
        let mut count = 0;
        for (name, rule) in &self.0 {
            match rule {
                Rule::Http(contract) => {
                    if let Some(actual) = cases {
                        for required in &contract.cases {
                            ensure!(
                                actual.contains(required),
                                "Restore required case {} from rule {name}",
                                required.name
                            );
                        }
                    }
                }
                Rule::Workspace(w) => {
                    for check in &w.checks {
                        check
                            .run(root)
                            .with_context(|| format!("Rule {name} blocked the workspace"))?;
                        count += 1;
                    }
                }
            }
        }
        Ok(count)
    }

    pub fn check(
        &self,
        root: &Path,
        required: Option<&str>,
        expected: Option<&str>,
    ) -> Result<Value> {
        if let Some(name) = required {
            ensure!(
                matches!(self.0.get(name), Some(Rule::Workspace(_))),
                "Restore workspace rule {name}"
            );
        }
        let digest = self.reviewed_digest(expected)?;
        let count = self.enforce(root, None)?;
        ensure!(
            count > 0,
            "Add a workspace rule under .keiko/rules before checking files"
        );
        Ok(json!({"state":"completed","scope":"workspace","checks":count,"policy_digest":digest}))
    }
}

impl Check {
    fn run(&self, root: &Path) -> Result<()> {
        match self {
            Self::RequireFile { path } => {
                local(root, path)?;
            }
            Self::PinFile { path, sha256 } => ensure!(
                hash(&local(root, path)?)? == *sha256,
                "Restore the reviewed contents of {}",
                path.display()
            ),
            Self::ForbidNames { names, suffixes } => scan(root, names, suffixes)?,
        }
        Ok(())
    }
}
