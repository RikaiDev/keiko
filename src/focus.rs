//! Scheduling is advisory. It never establishes verification or changes authorization.
use crate::{scope, trace};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path, time::UNIX_EPOCH};
mod criteria;
mod progress;
mod recovery;
mod signals;

#[derive(Serialize, Deserialize)]
struct Task {
    #[serde(default)]
    criteria: criteria::Criteria,
    #[serde(default)]
    checks: progress::Checks,
    #[serde(default)]
    progress: progress::Progress,
    #[serde(default)]
    terms: signals::Terms,
    key: String,
    since: u64,
    urgent: bool,
    from_plan: bool,
    query_seen: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Queue {
    #[serde(default)]
    recovery: recovery::Recovery,
    #[serde(default)]
    signals: signals::Signals,
    active: Option<Task>,
    waiting: Vec<Task>,
    interruptions: u64,
    returns: u64,
    deferred: u64,
    status_queries: u64,
    resume_due: Option<u64>,
    confirmed_resumes: u64,
    resume_delay_ms: u64,
}

enum Event<'a> {
    Start(&'a str, bool, bool),
    Return,
    Finish(Option<&'a str>),
    Question(&'a str),
    Write(signals::Write),
    Recall,
}

fn prompt(text: &str) -> Option<Event<'_>> {
    let text = text.trim();
    if text.len() > 512 || text.contains(['\n', '\r']) {
        return None;
    }
    if matches!(text, "插單完成" | "回到原任務" | "resume previous task") {
        return Some(Event::Return);
    }
    if matches!(text, "目前任務完成" | "close current task") {
        return Some(Event::Finish(None));
    }
    if matches!(text, "繼續" | "continue" | "resume") {
        return Some(Event::Recall);
    }
    if text.ends_with(['?', '？'])
        && ["進度", "多久", "了嗎", "好了沒", "status", "how long"]
            .iter()
            .any(|s| text.contains(s))
    {
        return Some(Event::Question(text));
    }
    for (prefix, urgent) in [
        ("請緊急處理", true),
        ("緊急先處理", true),
        ("請立即處理", true),
        ("urgent: ", true),
        ("請開始", false),
        ("接下來請處理", false),
        ("start task: ", false),
    ] {
        if let Some(task) = text
            .strip_prefix(prefix)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(Event::Start(task, urgent, false));
        }
    }
    None
}

fn key(name: &str) -> String {
    trace::digest(name.trim().as_bytes())
}

impl Queue {
    fn change(&mut self, event: Event<'_>, now: u64) -> Option<String> {
        match event {
            Event::Write(w) => self.observe(w, now),
            Event::Start(name, urgent, from_plan) => {
                let id = key(name);
                if from_plan && self.recovery.contains(&id) {
                    return None;
                }
                if !from_plan {
                    self.recovery.reopen(&id)
                }
                if let Some(active) = &mut self.active {
                    if active.key == id {
                        active.urgent |= urgent;
                        if let Some(at) = self.resume_due.take() {
                            self.confirmed_resumes += 1;
                            self.resume_delay_ms += now.saturating_sub(at);
                        }
                        return None;
                    }
                    // A plan step can be a subtask of a user goal.
                    if from_plan && !active.from_plan && !urgent {
                        return None;
                    }
                    let queued = self.waiting.iter().position(|t| t.key == id);
                    if queued.is_some() && !urgent {
                        return None;
                    }
                    if queued.is_none() && self.waiting.len() >= 32 {
                        return None;
                    }
                    let mut task = queued.map(|i| self.waiting.remove(i)).unwrap_or(Task {
                        criteria: criteria::Criteria::new(name, from_plan),
                        checks: Default::default(),
                        progress: Default::default(),
                        terms: signals::subject(name),
                        key: id,
                        since: now,
                        urgent,
                        from_plan,
                        query_seen: false,
                    });
                    if urgent && !active.urgent {
                        self.signals.reset();
                        task.urgent = true;
                        self.waiting.insert(0, std::mem::replace(active, task));
                        self.interruptions += 1;
                        self.resume_due = None;
                        return Some("Handle the urgent task first. Retain the original start time and resume the interrupted task afterward.".into());
                    }
                    task.urgent |= urgent;
                    let i = if urgent {
                        self.waiting
                            .iter()
                            .position(|t| !t.urgent)
                            .unwrap_or(self.waiting.len())
                    } else {
                        self.waiting.len()
                    };
                    self.waiting.insert(i, task);
                    if queued.is_some() {
                        return None;
                    }
                    self.deferred += 1;
                    return Some("An earlier task is still active. Keep this item queued unless the user explicitly changes priority.".into());
                }
                self.active = Some(Task {
                    criteria: criteria::Criteria::new(name, from_plan),
                    checks: Default::default(),
                    progress: Default::default(),
                    terms: signals::subject(name),
                    key: id,
                    since: now,
                    urgent,
                    from_plan,
                    query_seen: false,
                });
                None
            }
            Event::Return => {
                if !self.active.as_ref()?.urgent || self.waiting.is_empty() {
                    return None;
                }
                self.change(Event::Finish(None), now)
            }
            Event::Finish(name) => {
                let active = self.active.as_ref()?;
                if let Some(name) = name {
                    let id = key(name);
                    if id != active.key {
                        if let Some(index) =
                            self.waiting.iter().position(|t| t.key == id && t.from_plan)
                        {
                            self.recovery.remember(&self.waiting.remove(index), now);
                        }
                        return None;
                    }
                    if !active.from_plan {
                        return None;
                    }
                }
                self.recovery.remember(active, now);
                self.active = None;
                self.signals.reset();
                self.resume_due = None;
                if self.waiting.is_empty() {
                    return None;
                }
                let next = self.waiting.remove(0);
                self.returns += 1;
                self.resume_due = Some(now);
                self.active = Some(next);
                self.reminder(now)
            }
            Event::Question(text) => {
                let active = self.active.as_mut()?;
                self.signals.question = signals::subject(text);
                self.status_queries += 1;
                if active.query_seen {
                    return None;
                }
                active.query_seen = true;
                Some("Answer the question without starting new implementation work. Return to the active task unless the user redirects it.".into())
            }
            Event::Recall => self.reminder(now),
        }
    }

    fn reminder(&self, now: u64) -> Option<String> {
        let task = self.active.as_ref()?;
        Some(format!(
            "Resume the {} task started at Unix time {} ({} min elapsed). Use the last verified checkpoint. Keep the original clock.",
            if task.urgent { "urgent" } else { "primary" },
            task.since / 1000,
            now.saturating_sub(task.since) / 60000
        ))
    }
    fn report(&self, now: u64) -> Value {
        let mut queue = serde_json::to_value(self).expect("serializable focus queue");
        queue.as_object_mut().unwrap().remove("signals");
        if let Some(task) = queue["active"].as_object_mut() {
            task.remove("progress");
            task.remove("criteria");
            task.remove("checks");
        }
        for task in queue["waiting"].as_array_mut().into_iter().flatten() {
            task.as_object_mut().unwrap().remove("progress");
            task.as_object_mut().unwrap().remove("criteria");
            task.as_object_mut().unwrap().remove("checks");
        }
        json!({"schema":"keiko.focus.v1","state":"completed","queue":queue,
            "writes":self.signals.metrics(),
            "check_commands":self.active.as_ref().map(|t|t.checks.metrics()),
            "elapsed_ms":self.active.as_ref().map(|t|now.saturating_sub(t.since)),
            "mean_confirmed_resume_ms":self.resume_delay_ms.checked_div(self.confirmed_resumes),
            "extra_tokens":null,"observed":true})
    }
}

fn now() -> Result<u64> {
    Ok(UNIX_EPOCH.elapsed()?.as_millis() as u64)
}
fn file(cwd: &Path, session: &str, agent: Option<&str>) -> Result<std::path::PathBuf> {
    let id = trace::digest(&serde_json::to_vec(&(cwd.canonicalize()?, session, agent))?);
    Ok(scope::home()?.join("focus").join(id))
}
pub fn status(session: &str, agent: Option<&str>) -> Result<Value> {
    let path = file(&std::env::current_dir()?, session, agent)?;
    if !path.try_exists()? {
        return Ok(json!({"state":"completed","observed":false}));
    }
    let q = trace::load::<Queue>(&path)?;
    let time = now()?;
    let mut report = q.report(time);
    let root = std::env::current_dir()?.canonicalize()?;
    report["discovered"] = q
        .active
        .as_ref()
        .map(|t| t.criteria.report(&root, time.saturating_sub(t.since)))
        .unwrap_or(Value::Null);
    report["acceptance"] = q
        .active
        .as_ref()
        .map(|t| progress::report(t, &root, time))
        .transpose()?
        .unwrap_or(Value::Null);
    report["delivery"] = crate::delivery::summary(&root, session, agent)?;
    Ok(report)
}

pub(crate) fn retired_steps(event: &Value) -> Result<impl Fn(&str) -> bool> {
    let cwd = Path::new(event["cwd"].as_str().unwrap_or_default());
    let session = event["session_id"].as_str().unwrap_or_default();
    let retired = if cwd.is_absolute() && !session.is_empty() && event["tool_name"] == "update_plan"
    {
        let path = file(cwd, session, event["agent_id"].as_str())?;
        if path.try_exists()? {
            Some(trace::load::<Queue>(&path)?.recovery)
        } else {
            None
        }
    } else {
        None
    };
    Ok(move |text: &str| {
        retired
            .as_ref()
            .is_some_and(|r| r.contains(&key(text.strip_prefix("[urgent] ").unwrap_or(text))))
    })
}

pub fn event(e: &Value, kind: &str) -> Result<Option<String>> {
    let mut events = Vec::new();
    let restoring =
        kind == "SessionStart" && matches!(e["source"].as_str(), Some("compact" | "resume"));
    match kind {
        "SessionStart" if restoring => {}
        "UserPromptSubmit" => events.extend(e["prompt"].as_str().and_then(prompt)),
        "PostToolUse" if e["tool_name"] != "update_plan" => {
            events.extend(signals::write(e).map(Event::Write))
        }
        "PostCompact" => events.push(Event::Recall),
        "PostToolUse" if e["tool_name"] == "update_plan" => {
            let r = &e["tool_response"];
            if r["isError"] == true || !(r["success"] == true || r == "Plan updated") {
                return Ok(None);
            }
            for step in e["tool_input"]["plan"].as_array().into_iter().flatten() {
                let Some(text) = step["step"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let (name, urgent) = text
                    .strip_prefix("[urgent] ")
                    .map_or((text, false), |n| (n, true));
                match step["status"].as_str() {
                    Some("completed") => events.push(Event::Finish(Some(name))),
                    Some("in_progress") => events.push(Event::Start(name, urgent, true)),
                    _ => {}
                }
            }
        }
        _ => return Ok(None),
    }
    let probe = kind == "PostToolUse"
        && matches!(
            e["tool_name"].as_str(),
            Some("Bash" | "exec_command" | "shell_command")
        )
        && (criteria::relevant(e)
            || scope::home()?.join("focus-checks.json").is_file()
            || e["tool_input"]["cmd"]
                .as_str()
                .or(e["tool_input"]["command"].as_str())
                .and_then(|s| s.split_ascii_whitespace().next())
                .is_some_and(|s| {
                    matches!(
                        s,
                        "make" | "cargo" | "go" | "bun" | "npm" | "pnpm" | "pytest"
                    )
                }));
    let passive = events.is_empty() && kind == "PostToolUse" && !probe;
    if events.is_empty() && kind != "UserPromptSubmit" && !probe && !restoring && !passive {
        return Ok(None);
    }
    let Some((cwd, id)) = e["cwd"].as_str().zip(e["session_id"].as_str()) else {
        return Ok(None);
    };
    let path = file(Path::new(cwd), id, e["agent_id"].as_str())?;
    if !path.try_exists()? && !events.iter().any(|v| matches!(v, Event::Start(..))) {
        return Ok(None);
    }
    let dir = path.parent().unwrap();
    if passive && !trace::load::<Queue>(&path)?.recovery.pending {
        return Ok(None);
    }
    fs::create_dir_all(dir)?;
    let lock = fs::File::create(dir.join("update.lock"))?;
    lock.lock()?;
    let mut queue = if path.try_exists()? {
        trace::load::<Queue>(&path)?
    } else {
        Queue::default()
    };
    let before = serde_json::to_vec(&queue)?;
    if kind == "PostCompact" {
        queue.recovery.pending = true;
    }
    let recovering =
        restoring || (queue.recovery.pending && matches!(kind, "UserPromptSubmit" | "PostToolUse"));
    if recovering {
        queue.recovery.pending = false;
    }
    if kind == "UserPromptSubmit" && !matches!(events.first(), Some(Event::Question(_))) {
        queue.signals.question.clear();
    }
    let time = now()?;
    let mut notice = None;
    if probe && let Some(active) = queue.active.as_mut() {
        let conflict = active.criteria.conflicts();
        active.criteria.observe(e, &Path::new(cwd).canonicalize()?);
        if !conflict && active.criteria.conflicts() {
            notice=Some("Issue criteria changed or conflict with the task. Preserve the user's requirements and reconcile sources before claiming completion.".to_owned());
        }
        active.checks.observe(e);
        progress::observe(active, &Path::new(cwd).canonicalize()?, e, time)?;
    }
    events.sort_by_key(|e| !matches!(e, Event::Finish(_)));
    for event in events {
        if matches!(event, Event::Write(_))
            && let Some(task) = queue.active.as_mut()
        {
            task.criteria.invalidate()
        }
        if let Some(s) = queue.change(event, time) {
            notice = Some(s)
        }
    }
    if kind == "UserPromptSubmit" || e["tool_name"] == "update_plan" {
        let root = Path::new(cwd).canonicalize()?;
        for task in queue.active.iter_mut().chain(queue.waiting.iter_mut()) {
            task.criteria.pin(&root)
        }
    }
    let after = serde_json::to_vec(&queue)?;
    if recovering && let Some(context) = queue.recovery_context(Path::new(cwd), time) {
        notice = Some(match notice {
            Some(s) => format!("{s} {context}"),
            None => context,
        });
    }
    if let Some(message) = notice.as_mut()
        && let Some(task) = queue.active.as_ref()
        && !task.progress.is_empty()
        && let Ok(data) = progress::report(task, &Path::new(cwd).canonicalize()?, time)
        && let Some(criteria) = data["criteria"].as_object()
    {
        let met = criteria.values().filter(|v| v["state"] == "met").count();
        let blocked = criteria
            .values()
            .filter(|v| v["state"] == "blocked")
            .count();
        message.push_str(&format!(
            " Acceptance checks: {met} met, {blocked} blocked, {} unresolved.",
            criteria.len() - met - blocked
        ));
    }
    if before != after {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&after)?;
        tmp.persist(path)?;
    }
    Ok(notice)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clock_survives_status_checks_preemption_and_retries() {
        let mut q = Queue::default();
        let minute = 60_000;
        q.change(prompt("請開始部署").unwrap(), 0);
        q.change(prompt("這版有將統計功能上線了嗎？").unwrap(), 130 * minute);
        q.change(prompt("請緊急處理故障").unwrap(), 145 * minute);
        q.change(prompt("接下來請處理統計").unwrap(), 150 * minute);
        q.change(prompt("插單完成").unwrap(), 160 * minute);
        assert_eq!(q.active.as_ref().unwrap().key, key("部署"));
        assert_eq!(q.waiting[0].key, key("統計"));
        q.change(prompt("請開始部署").unwrap(), 163 * minute);
        assert_eq!(q.report(201 * minute)["elapsed_ms"], 201 * minute);
        assert_eq!(
            q.report(201 * minute)["mean_confirmed_resume_ms"],
            3 * minute
        );
        assert_eq!(q.interruptions, 1);
        assert_eq!(q.deferred, 1);
        assert!(prompt("12:00 meeting\nurgent: quoted history").is_none());
    }
}
