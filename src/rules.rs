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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Grant>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case", deny_unknown_fields)]
pub enum Grant {
    ReadFile { path: PathBuf },
    WriteFile { path: PathBuf },
    RunCommand { argv: Vec<String> },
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

fn resolve(root: &Path, path: &Path) -> Result<PathBuf> {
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
    Ok(file)
}

fn local(root: &Path, path: &Path) -> Result<PathBuf> {
    let file = resolve(root, path)?;
    ensure!(file.is_file(), "Restore required file {}", path.display());
    Ok(file)
}

pub(crate) fn hash(path: &Path) -> Result<String> {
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
            tools: vec![],
        },
    )?;
    Ok(json!({"state":"completed","rule":saved}))
}

fn forbidden(name: &str, names: &[String], suffixes: &[String]) -> bool {
    names.iter().any(|n| n == name) || suffixes.iter().any(|s| name.ends_with(s))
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
                !forbidden(&name, names, suffixes),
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
    fn workspaces(&self) -> impl Iterator<Item = &Workspace> {
        self.0.values().filter_map(|r| match r {
            Rule::Workspace(w) => Some(w),
            _ => None,
        })
    }

    pub fn allow_command(&self, argv: &[String]) -> Result<()> {
        ensure!(
            argv.first().is_some_and(|p| Path::new(p).is_absolute())
                && self
                    .workspaces()
                    .flat_map(|w| &w.tools)
                    .any(|g| matches!(g, Grant::RunCommand { argv: allowed } if allowed == argv)),
            "Use an approved absolute command and exact arguments"
        );
        Ok(())
    }

    pub fn allow_read(&self, root: &Path, path: &Path) -> Result<PathBuf> {
        let granted = self.workspaces().flat_map(|w| &w.tools).any(|g| {
            matches!(g, Grant::ReadFile { path: allowed } if allowed.as_os_str()==path.as_os_str())
        });
        ensure!(granted, "Use an approved read path");
        local(root, path)
    }

    pub fn allow_write(&self, root: &Path, path: &Path) -> Result<PathBuf> {
        let granted = self.workspaces().flat_map(|w| &w.tools).any(|grant| {
            matches!(grant, Grant::WriteFile { path: allowed }
                if allowed.as_os_str() == path.as_os_str())
        });
        ensure!(granted, "Use an approved write path");
        let file = resolve(root, path)?;
        for part in path.components() {
            let component = part.as_os_str().to_string_lossy();
            ensure!(
                !component.eq_ignore_ascii_case(".git")
                    && !component.eq_ignore_ascii_case(".keiko"),
                "Keep policy and Git metadata read-only"
            );
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("Choose a file name")?;
        for check in self.workspaces().flat_map(|w| &w.checks) {
            match check {
                Check::PinFile { path: p, .. } => {
                    let pinned = local(root, p)?;
                    ensure!(
                        !file.try_exists()? || file.canonicalize()? != pinned.canonicalize()?,
                        "Cannot change a protected file"
                    );
                }
                Check::ForbidNames { names, suffixes } => ensure!(
                    !forbidden(name, names, suffixes),
                    "Choose a permitted file name"
                ),
                _ => {}
            }
        }
        Ok(file)
    }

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

    pub fn probe(&self, root: &Path) -> Result<Value> {
        let digest = self.digest()?;
        let count: usize = self.workspaces().map(|w| w.checks.len()).sum();
        let state = if self.enforce(root, None).is_ok() {
            "completed"
        } else {
            "failed"
        };
        Self::load(root)?.reviewed_digest(Some(&digest))?;
        Ok(json!({"state":state, "checks":count, "policy_digest":digest}))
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
