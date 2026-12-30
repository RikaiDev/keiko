//! Match confirmed edits to explicit topics. No shell interpretation or prompt storage.
use super::{Queue, key};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, VecDeque};

pub(super) type Terms = BTreeSet<String>;

// Expand only task subjects, never file paths. Pin these hashes at task creation.
pub(super) fn subject(text: &str) -> Terms {
    let mut tokens = terms(text);
    let Ok(home) = crate::scope::home() else {
        return tokens;
    };
    let file = home.join("focus-terms.json");
    if file.is_file()
        && let Ok(groups) =
            crate::trace::load::<std::collections::BTreeMap<String, Vec<String>>>(&file)
    {
        for (phrase, aliases) in groups {
            if !phrase.is_empty() && text.contains(&phrase) {
                tokens.extend(aliases.iter().take(8).flat_map(|s| terms(s)).take(8));
                if tokens.len() >= 32 {
                    break;
                }
            }
        }
    }
    tokens
}

pub(super) fn terms(text: &str) -> Terms {
    let mut out = Terms::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        let word = word.to_lowercase();
        if word.is_ascii() {
            if word.len() >= 4
                && !matches!(
                    word.as_str(),
                    "status"
                        | "what"
                        | "from"
                        | "with"
                        | "this"
                        | "that"
                        | "when"
                        | "does"
                        | "have"
                        | "will"
                        | "task"
                        | "test"
                        | "tests"
                        | "update"
                        | "file"
                        | "main"
                        | "index"
                        | "code"
                        | "docs"
                        | "work"
                        | "check"
                        | "please"
                        | "progress"
                        | "build"
                        | "feature"
                        | "start"
                        | "current"
                        | "project"
                        | "page"
                        | "data"
                        | "your"
                        | "into"
                        | "done"
                )
            {
                out.insert(key(&word));
            }
        } else {
            for pair in word.chars().collect::<Vec<_>>().windows(2) {
                if pair.iter().all(|c| ('\u{4e00}'..='\u{9fff}').contains(c)) {
                    out.insert(key(&pair.iter().collect::<String>()));
                }
            }
        }
        if out.len() >= 24 {
            break;
        }
    }
    out.into_iter().take(24).collect()
}

pub(super) struct Write {
    paths: Vec<Terms>,
    files: Terms,
    id: String,
}

pub(super) fn write(e: &Value) -> Option<Write> {
    let result = &e["tool_response"];
    let input = &e["tool_input"];
    let tool = e["tool_name"].as_str()?;
    if !matches!(
        tool,
        "apply_patch" | "ApplyPatch" | "Edit" | "Write" | "write_file" | "edit_file"
    ) || result["isError"] == true
        || result["success"] == false
        || result["exit_code"].as_i64().is_some_and(|c| c != 0)
        || !result["error"].is_null()
    {
        return None;
    }
    let paths: Vec<_> = if matches!(tool, "apply_patch" | "ApplyPatch") {
        let patch = input
            .as_str()
            .or(input["patch"].as_str())
            .or(input["input"].as_str())?;
        patch
            .lines()
            .filter_map(|line| {
                [
                    "*** Add File: ",
                    "*** Update File: ",
                    "*** Delete File: ",
                    "*** Move to: ",
                ]
                .iter()
                .find_map(|p| line.strip_prefix(p))
            })
            .collect()
    } else {
        vec![input["file_path"].as_str().or(input["path"].as_str())?]
    };
    if paths.is_empty() {
        return None;
    }
    let success = result
        .as_str()
        .or(result["output"].as_str())
        .is_some_and(|s| s.starts_with("Success. Updated the following files:\n"));
    if result["success"] != true && result["exit_code"] != 0 && !success {
        return None;
    }
    let id = e["tool_use_id"]
        .as_str()
        .or(e["call_id"].as_str())
        .filter(|s| !s.is_empty())
        .map(key)
        .unwrap_or_else(|| key(&input.to_string()));
    Some(Write {
        files: paths.iter().take(64).map(|p| key(p)).collect(),
        paths: paths.iter().map(|path| terms(path)).collect(),
        id,
    })
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Signals {
    pub(super) question: Terms,
    recent: VecDeque<String>,
    streak: Option<String>,
    alerted: bool,
    primary: u64,
    secondary: u64,
    unknown: u64,
    notices: u64,
    last_notice: Option<u64>,
    recoveries: u64,
    recovery_ms: u64,
    partial_primary: u64,
    previously_linked: Terms,
    linked_only: u64,
    unknown_files: Terms,
    review_start: Option<u64>,
    review_runs: u64,
    latest_review: Option<(u64, u64)>,
}

impl Signals {
    pub(super) fn reset(&mut self) {
        self.question.clear();
        self.streak = None;
        self.alerted = false;
        self.last_notice = None;
        self.previously_linked.clear();
        self.unknown_files.clear();
        self.review_start = None;
    }
    pub(super) fn metrics(&self) -> Value {
        let known = self.secondary + self.primary;
        let total = known + self.unknown;
        json!({"primary":self.primary,"secondary":self.secondary,"unknown":self.unknown,
            "unknown_breakdown":{"partial_primary":self.partial_primary,"prior_coedit_only":self.linked_only},
            "recurrent_unknown_runs":self.review_runs,"last_review_window_ms":self.latest_review,
            "coverage":(total>0).then(||known as f64/total as f64),
            "secondary_share":(known>0).then(||self.secondary as f64/known as f64),
            "notices":self.notices,"returns_after_notice":self.recoveries,
            "mean_return_ms":self.recovery_ms.checked_div(self.recoveries)})
    }
}

impl Queue {
    pub(super) fn observe(&mut self, w: Write, now: u64) -> Option<String> {
        let active = self.active.as_ref()?;
        let s = &mut self.signals;
        if s.recent.contains(&w.id) {
            return None;
        }
        if s.recent.len() >= 32 {
            s.recent.pop_front();
        }
        s.recent.push_back(w.id);
        let matches = |topic: &Terms| w.paths.iter().all(|p| !topic.is_disjoint(p));
        let touches = |topic: &Terms| w.paths.iter().any(|p| !topic.is_disjoint(p));
        let mut secondary = self
            .waiting
            .iter()
            .map(|t| &t.terms)
            .chain([&s.question])
            .filter(|topic| touches(topic));
        let other = secondary.next();
        // A co-edit is a lead for investigation. Never use it to certify progress.
        let partial = touches(&active.terms);
        let linked = !w.files.is_disjoint(&s.previously_linked);
        if partial && other.is_none() {
            s.previously_linked.extend(
                w.files
                    .iter()
                    .take(64usize.saturating_sub(s.previously_linked.len()))
                    .cloned(),
            );
        }
        if partial || linked || other.is_some() {
            s.unknown_files.clear();
            s.review_start = None;
        } else if !s.previously_linked.is_empty() {
            if s.unknown_files.is_disjoint(&w.files) {
                s.review_start = Some(now);
            } else if let Some(first) = s.review_start {
                s.review_runs += 1;
                s.latest_review = Some((first, now));
                s.review_start = None;
            }
            s.unknown_files = w.files.clone();
        }
        if matches(&active.terms) && other.is_none() {
            s.primary += 1;
            if let Some(start) = s.last_notice.take() {
                s.recoveries += 1;
                s.recovery_ms += now.saturating_sub(start);
            }
            s.streak = None;
            s.alerted = false;
            return None;
        }
        let Some(topic) = other.filter(|t| {
            !active.terms.is_empty()
                && !touches(&active.terms)
                && matches(t)
                && secondary.next().is_none()
        }) else {
            s.unknown += 1;
            if partial {
                s.partial_primary += 1
            } else if linked {
                s.linked_only += 1
            }
            s.streak = None;
            return None;
        };
        let id = key(&serde_json::to_string(topic).ok()?);
        s.secondary += 1;
        if s.streak.replace(id.clone()).as_ref() != Some(&id) || s.alerted {
            return None;
        }
        s.alerted = true;
        s.notices += 1;
        s.last_notice = Some(now);
        Some("Two edits match a secondary topic. If they do not unblock the active task, defer further edits and return to its last verified step.".into())
    }
}
