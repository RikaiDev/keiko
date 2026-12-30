//! Observe scoped acceptance probes without invoking them or granting permissions.
use super::{Task, key};
use crate::{scope, trace};
use anyhow::{Result, ensure};
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Check {
    commands: Vec<String>,
    capture: String,
    expected: String,
    ttl_seconds: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    root: PathBuf,
    task: String,
    checks: BTreeMap<String, Check>,
}

fn profile(root: &Path, task: &Task) -> Result<Option<Profile>> {
    let file = scope::home()?.join("focus-checks.json");
    if !file.try_exists()? {
        return Ok(None);
    }
    let mut profiles = trace::load::<Vec<Profile>>(&file)?
        .into_iter()
        .filter(|p| p.root == root && key(&p.task) == task.key);
    let Some(p) = profiles.next() else {
        return Ok(None);
    };
    ensure!(
        profiles.next().is_none() && (1..=32).contains(&p.checks.len()),
        "Ambiguous acceptance profile"
    );
    for (name, c) in &p.checks {
        ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                && (1..=64).contains(&c.commands.len())
                && c.commands
                    .iter()
                    .all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                && (1..=86400).contains(&c.ttl_seconds)
                && c.capture.len() <= 1024,
            "Invalid acceptance check"
        );
    }
    Ok(Some(p))
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Progress {
    contract: String,
    recent: VecDeque<String>,
    checks: BTreeMap<String, Reading>,
}

impl Progress {
    pub(super) fn is_empty(&self) -> bool {
        self.checks.is_empty()
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Reading {
    digest: Option<String>,
    at: u64,
    pass: Option<bool>,
    last_known: Option<bool>,
    changes: u64,
    repeats: u64,
    recoveries: u64,
    regressions: u64,
    unknown: u64,
}

impl Reading {
    fn record(&mut self, measurement: Option<&str>, expected: &str, now: u64) {
        self.at = now;
        self.pass = measurement.map(|s| s == expected);
        let Some(value) = measurement else {
            self.unknown += 1;
            return;
        };
        let digest = trace::digest(value.as_bytes());
        if self.digest.as_ref() == Some(&digest) {
            self.repeats += 1
        } else {
            self.changes += 1;
            match (self.last_known, self.pass) {
                (Some(false), Some(true)) => self.recoveries += 1,
                (Some(true), Some(false)) => self.regressions += 1,
                _ => {}
            }
        }
        self.last_known = self.pass;
        self.digest = Some(digest);
    }
}

// These counters describe check processes, not user acceptance. Only recognize
// a single direct invocation. Never infer a verdict from echoed shell text.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Checks {
    recent: VecDeque<String>,
    outcomes: BTreeMap<String, bool>,
    passed: u64,
    failed: u64,
    recovered: u64,
    repeated_failures: u64,
    regressions: u64,
}
impl Checks {
    pub(super) fn observe(&mut self, e: &Value) {
        let input = &e["tool_input"];
        let Some(cmd) = input["cmd"].as_str().or(input["command"].as_str()) else {
            return;
        };
        if cmd.len() > 1024
            || !cmd
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" _-./:=@".contains(&b))
        {
            return;
        }
        let mut words = cmd.split_ascii_whitespace();
        if !matches!(
            (words.next(), words.next()),
            (Some("make"), Some("quality" | "test" | "check"))
                | (Some("cargo"), Some("test" | "clippy" | "check"))
                | (Some("go" | "bun" | "npm" | "pnpm"), Some("test"))
                | (Some("pytest"), _)
        ) {
            return;
        }
        let r = &e["tool_response"];
        let Some(exit) = r["exit_code"].as_i64().filter(|v| (0..=255).contains(v)) else {
            return;
        };
        if !r["session_id"].is_null()
            || r["isError"] == true
            || !r["error"].is_null()
            || (exit == 0 && r["success"] == false)
        {
            return;
        }
        if let Some(id) = e["tool_use_id"]
            .as_str()
            .or(e["call_id"].as_str())
            .filter(|s| !s.is_empty())
        {
            let id = key(id);
            if self.recent.contains(&id) {
                return;
            }
            if self.recent.len() >= 32 {
                self.recent.pop_front();
            }
            self.recent.push_back(id);
        }
        let id = trace::digest(input.to_string().as_bytes());
        if self.outcomes.len() >= 64 && !self.outcomes.contains_key(&id) {
            return;
        }
        let pass = exit == 0;
        if pass {
            self.passed += 1
        } else {
            self.failed += 1
        }
        match (self.outcomes.insert(id, pass), pass) {
            (Some(false), true) => self.recovered += 1,
            (Some(true), false) => self.regressions += 1,
            (Some(false), false) => self.repeated_failures += 1,
            _ => {}
        }
    }
    pub(super) fn metrics(&self) -> Value {
        json!({"passed":self.passed,"failed":self.failed,"recoveries":self.recovered,
            "regressions":self.regressions,"repeated_failures":self.repeated_failures,
            "last_failed_commands":self.outcomes.values().filter(|&&p|!p).count()})
    }
}

fn extract<'a>(pattern: &str, output: &'a str) -> Option<&'a str> {
    let regex = RegexBuilder::new(pattern)
        .size_limit(256 * 1024)
        .build()
        .ok()?;
    if regex.captures_len() != 2 {
        return None;
    }
    let mut captures = regex.captures_iter(output);
    let first = captures.next()?.get(1)?.as_str();
    (!first.is_empty() && captures.next().is_none()).then_some(first)
}

fn fingerprint(p: &Profile) -> Result<String> {
    Ok(trace::digest(&serde_json::to_vec(&p.checks)?))
}

pub(super) fn observe(task: &mut Task, root: &Path, e: &Value, now: u64) -> Result<()> {
    let Some(p) = profile(root, task)? else {
        return Ok(());
    };
    let input = &e["tool_input"];
    let Some(cmd) = input["cmd"].as_str().or(input["command"].as_str()) else {
        return Ok(());
    };
    if let Some(cwd) = input["workdir"].as_str().or(input["cwd"].as_str())
        && root.join(cwd).canonicalize().ok().as_deref() != Some(root)
    {
        return Ok(());
    }
    let hash = trace::digest(cmd.as_bytes());
    let mut matched = p
        .checks
        .iter()
        .filter(|(_, check)| check.commands.contains(&hash))
        .peekable();
    if matched.peek().is_none() {
        return Ok(());
    }
    let contract = fingerprint(&p)?;
    let progress = &mut task.progress;
    if progress.contract != contract {
        *progress = Progress {
            contract,
            ..Default::default()
        }
    }
    if let Some(id) = e["tool_use_id"]
        .as_str()
        .or(e["call_id"].as_str())
        .filter(|s| !s.is_empty())
    {
        let id = key(id);
        if progress.recent.contains(&id) {
            return Ok(());
        }
        if progress.recent.len() >= 32 {
            progress.recent.pop_front();
        }
        progress.recent.push_back(id);
    }
    let r = &e["tool_response"];
    let output = r["output"]
        .as_str()
        .or(r["aggregated_output"].as_str())
        .filter(|s| {
            r["exit_code"] == 0
                && r["isError"] != true
                && r["success"] != false
                && r["error"].is_null()
                && r["truncated"] != true
                && r["session_id"].is_null()
                && s.len() <= 262144
        });
    for (name, check) in matched {
        let value = output.and_then(|s| extract(&check.capture, s));
        progress
            .checks
            .entry(name.clone())
            .or_default()
            .record(value, &check.expected, now);
    }
    Ok(())
}

pub(super) fn report(task: &Task, root: &Path, now: u64) -> Result<Value> {
    let Some(p) = profile(root, task)? else {
        return Ok(json!({"configured":false}));
    };
    let valid = task.progress.contract == fingerprint(&p)?;
    let mut rows = BTreeMap::new();
    for (name, c) in p.checks {
        let reading = task.progress.checks.get(&name).filter(|_| valid);
        let state = match reading {
            None => "unobserved",
            Some(r) if r.at > now || now - r.at >= u64::from(c.ttl_seconds) * 1000 => "expired",
            Some(r) => match r.pass {
                Some(true) => "met",
                Some(false) => "blocked",
                None => "unknown",
            },
        };
        rows.insert(name,json!({"state":state,"last_observed_ms":reading.map(|r|r.at),
            "new_observations":reading.map_or(0,|r|r.changes),"unchanged":reading.map_or(0,|r|r.repeats),
            "recoveries":reading.map_or(0,|r|r.recoveries),"regressions":reading.map_or(0,|r|r.regressions),
            "unreadable":reading.map_or(0,|r|r.unknown)}));
    }
    Ok(json!({"configured":true,"criteria":rows}))
}
