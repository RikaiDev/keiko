//! Recovery carries bounded references only. Scheduling closure never certifies delivery.
use super::{Queue, Task, progress};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, path::Path};

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Recovery {
    closed: VecDeque<Closed>,
    pub(super) pending: bool,
}

#[derive(Serialize, Deserialize)]
struct Closed {
    key: String,
    issue: Option<u64>,
    version: Option<String>,
    by_plan: bool,
    at_ms: u64,
}

fn label(issue: Option<u64>, version: Option<&str>, key: &str) -> String {
    let mut text = issue.map_or_else(|| format!("task {:.8}", key), |n| format!("#{n}"));
    if let Some(v) = version
        .filter(|v| v.len() <= 22 && v.bytes().all(|b| b.is_ascii_digit() || b"v.".contains(&b)))
    {
        text.push(' ');
        text.push_str(v);
    }
    text
}

impl Recovery {
    pub(super) fn remember(&mut self, task: &Task, now: u64) {
        self.reopen(&task.key);
        if self.closed.len() == 8 {
            self.closed.pop_front();
        }
        self.closed.push_back(Closed {
            key: task.key.clone(),
            issue: task.criteria.issue,
            version: task.criteria.version.clone(),
            by_plan: task.from_plan,
            at_ms: now,
        });
    }
    pub(super) fn contains(&self, id: &str) -> bool {
        self.closed.iter().any(|c| c.key == id)
    }
    pub(super) fn reopen(&mut self, id: &str) {
        self.closed.retain(|c| c.key != id);
    }
}

impl Queue {
    pub(super) fn recovery_context(&self, root: &Path, now: u64) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(task) = &self.active {
            let name = label(
                task.criteria.issue,
                task.criteria.version.as_deref(),
                &task.key,
            );
            let elapsed = now.saturating_sub(task.since);
            let criteria = task.criteria.report(root, elapsed);
            let checks = progress::report(task, root, now).ok();
            let rows = checks.as_ref().and_then(|v| v["criteria"].as_object());
            let missing = rows.map(|m| m.values().filter(|v| v["state"] != "met").count());
            let unverified = criteria["user"]["required_commands"]
                .as_object()
                .map_or(0, |m| m.values().filter(|s| *s != "exit_zero").count());
            let next = if criteria["review_sources"] == true {
                "Reconcile changed criteria."
            } else if missing.is_some_and(|n| n > 0) {
                "Address unresolved acceptance checks first."
            } else if unverified > 0 {
                "Check outstanding required commands."
            } else if missing == Some(0) {
                "All tracked checks met. Reuse the evidence."
            } else {
                "Continue from the last verified step."
            };
            parts.push(format!(
                "Active {name} ({} min elapsed). {next}",
                elapsed / 60000
            ));
        }
        if !self.recovery.closed.is_empty() {
            let refs: Vec<_> = self
                .recovery
                .closed
                .iter()
                .rev()
                .take(3)
                .map(|c| {
                    let name = label(c.issue, c.version.as_deref(), &c.key);
                    format!("{name} ({})", if c.by_plan { "plan" } else { "user" })
                })
                .collect();
            parts.push(format!("Closed in schedule: {}. Do not repeat or recap unless requested or new evidence warrants it. Closure alone does not verify delivery.",refs.join(", ")));
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}
