//! Task-scoped criteria. No discovered text becomes an executable command.
use crate::{discovery, trace};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::LazyLock};

static VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9.])v([0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6})(?:$|[^a-z0-9.+-])")
        .unwrap()
});
static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:within|最多|限時|不得超過|不超過|≤|<=)\s*([1-9][0-9]{0,4})\s*(?:minutes?\b|min\b|分鐘)|([1-9][0-9]{0,4})\s*分鐘內").unwrap()
});
static ISSUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[\s，])#([1-9][0-9]{0,9})\b").unwrap());
static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[^a-zA-Z0-9_./-])((?:make|cargo) [a-z-]+|(?:go|bun|npm|pnpm) test|pytest)(?:$|[^\w./-]|[\p{Han}])").unwrap()
});

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Criteria {
    pub(super) version: Option<String>,
    minutes: Option<u64>,
    pub(super) issue: Option<u64>,
    required: BTreeMap<String, String>,
    baseline: Option<String>,
    project: Vec<String>,
    linked: Option<Linked>,
}

#[derive(Serialize, Deserialize)]
struct Linked {
    digest: String,
    changed: bool,
    checklist: usize,
    version: Option<String>,
    minutes: Option<u64>,
    checks: Vec<String>,
}

fn only<T: PartialEq>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.all(|v| v == first).then_some(first)
}
fn version(text: &str) -> Option<String> {
    only(VERSION.captures_iter(text).map(|c| format!("v{}", &c[1])))
}
fn minutes(text: &str) -> Option<u64> {
    only(
        LIMIT
            .captures_iter(text)
            .filter_map(|c| c.get(1).or(c.get(2))?.as_str().parse().ok()),
    )
}
fn commands(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for cap in COMMAND.captures_iter(text) {
        let name = &cap[1];
        let before = text[..cap.get(1).unwrap().start()]
            .rsplit(['。', '，', ',', '\n', ';'])
            .next()
            .unwrap_or_default()
            .to_lowercase();
        if [
            "不要",
            "不需",
            "不用",
            "禁止",
            "do not",
            "don't",
            "skip ",
            "instead of",
        ]
        .iter()
        .any(|word| before.contains(word))
        {
            continue;
        }
        if let Some(target) = name.strip_prefix("make ")
            && !discovery::CHECKS.contains(&target)
        {
            continue;
        }
        if name.starts_with("cargo ")
            && !matches!(name, "cargo test" | "cargo clippy" | "cargo check")
        {
            continue;
        }
        if !out.iter().any(|s| s == name) {
            out.push(name.to_owned())
        }
    }
    out
}

fn definitions(root: &Path) -> String {
    let sources = [
        discovery::makefile(root),
        discovery::source(root, "package.json"),
        discovery::source(root, "Cargo.toml"),
    ];
    trace::digest(&serde_json::to_vec(&sources).unwrap())
}

pub(super) fn shell(e: &Value) -> Option<&str> {
    if !matches!(
        e["tool_name"].as_str(),
        Some("Bash" | "exec_command" | "shell_command")
    ) {
        return None;
    }
    let input = &e["tool_input"];
    input["cmd"].as_str().or(input["command"].as_str())
}

pub(super) fn relevant(e: &Value) -> bool {
    shell(e).is_some_and(|s| {
        s.starts_with("gh issue view ")
            || s.starts_with("glab issue view ")
            || s == "pytest"
            || discovery::CHECKS
                .iter()
                .any(|t| s.strip_prefix("make ") == Some(*t))
    })
}

impl Criteria {
    pub(super) fn new(text: &str, plan: bool) -> Self {
        if plan {
            return Self::default();
        }
        Self {
            version: version(text),
            minutes: minutes(text),
            issue: only(ISSUE.captures_iter(text).filter_map(|c| c[1].parse().ok())),
            required: commands(text)
                .into_iter()
                .map(|s| (s, "unobserved".into()))
                .collect(),
            ..Default::default()
        }
    }

    pub(super) fn pin(&mut self, root: &Path) {
        if self.baseline.is_none() {
            self.project = discovery::entries(root);
            if discovery::source(root, "Cargo.toml").is_some_and(|v| {
                v.lines()
                    .any(|line| matches!(line.trim(), "[package]" | "[workspace]"))
            }) {
                self.project.push("cargo test".into());
            }
            self.baseline = Some(definitions(root));
        }
    }

    pub(super) fn invalidate(&mut self) {
        for value in self.required.values_mut() {
            if value == "exit_zero" {
                *value = "stale".into()
            }
        }
    }

    pub(super) fn observe(&mut self, e: &Value, root: &Path) {
        let Some(cmd) = shell(e) else { return };
        let input = &e["tool_input"];
        if ["workdir", "cwd"]
            .iter()
            .filter_map(|k| input[*k].as_str())
            .any(|p| root.join(p).canonicalize().ok().as_deref() != Some(root))
        {
            return;
        }
        let r = &e["tool_response"];
        if !r["session_id"].is_null() {
            return;
        }
        let valid = r["exit_code"] == 0
            && r["success"] != false
            && r["isError"] != true
            && r["error"].is_null();
        if let Some(state) = self.required.get_mut(cmd) {
            *state = if !valid {
                "not_verified"
            } else if self.baseline.as_ref() != Some(&definitions(root)) {
                "definition_changed"
            } else {
                "exit_zero"
            }
            .into();
            return;
        }
        let Some(id) = self.issue else { return };
        if !valid || r["truncated"] == true {
            return;
        }
        let args: Vec<_> = cmd.split_ascii_whitespace().collect();
        let (number, body) = match args.as_slice() {
            ["gh", "issue", "view", n, "--json", fields]
                if fields
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b',') =>
            {
                (*n, "body")
            }
            ["glab", "issue", "view", n, "--output" | "-F", "json"] => (*n, "description"),
            _ => return,
        };
        if number != id.to_string() {
            return;
        }
        let Some(output) = r["output"]
            .as_str()
            .or(r["aggregated_output"].as_str())
            .filter(|s| s.len() <= 131072)
        else {
            return;
        };
        let Ok(obj) = serde_json::from_str::<Value>(output) else {
            return;
        };
        if obj[if body == "body" { "number" } else { "iid" }] != id {
            return;
        }
        let Some(text) = obj[body].as_str() else {
            return;
        };
        let digest = trace::digest(text.as_bytes());
        if let Some(previous) = &mut self.linked {
            previous.changed = previous.digest != digest;
            return;
        }
        let lines: Vec<_> = text
            .lines()
            .map(str::trim)
            .filter(|s| {
                s.starts_with("- [ ] ") || s.starts_with("- [x] ") || s.starts_with("- [X] ")
            })
            .collect();
        let checklist = lines.len();
        let selected = if lines.is_empty() {
            text.to_owned()
        } else {
            lines.join("\n")
        };
        self.linked = Some(Linked {
            digest,
            changed: false,
            checklist,
            version: version(&selected),
            minutes: minutes(&selected),
            checks: commands(&selected),
        });
    }

    pub(super) fn conflicts(&self) -> bool {
        self.linked.as_ref().is_some_and(|l| {
            l.changed
                || (!l.checks.is_empty()
                    && self.required.keys().any(|name| !l.checks.contains(name)))
                || self
                    .version
                    .as_ref()
                    .zip(l.version.as_ref())
                    .is_some_and(|(a, b)| a != b)
                || self.minutes.zip(l.minutes).is_some_and(|(a, b)| a != b)
        })
    }

    pub(super) fn report(&self, root: &Path, elapsed: u64) -> Value {
        let changed = self
            .baseline
            .as_ref()
            .is_some_and(|v| v != &definitions(root));
        let mut checks = self.required.clone();
        if changed {
            for state in checks.values_mut() {
                *state = "definition_changed".into()
            }
        }
        let conflicts = self.conflicts();
        json!({"user":{"target_version":self.version,"within_minutes":self.minutes,
            "over_time":self.minutes.map(|m|elapsed>m*60000),"required_commands":checks},
            "issue_number":self.issue,"first_issue_candidates":self.linked,
            "review_sources":conflicts||changed,"project_candidates":self.project,"definitions_changed":changed})
    }
}
