//! Join local transcripts to opt-in hook metadata offline. Never resubmit a prompt.
use crate::trace::digest;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
};

const WINDOW: i64 = 120_000;

fn issue(s: &str) -> Option<String> {
    let n = s.strip_prefix('#')?.parse::<u64>().ok()?;
    Some(digest(n.to_string().as_bytes()))
}

pub fn cue(text: &str) -> Value {
    let (active, closed) = text
        .split_once("Closed in schedule: ")
        .unwrap_or((text, ""));
    let ids: Vec<_> = closed
        .split(". Do not")
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(issue)
        .collect();
    json!({"digest":digest(text.as_bytes()),"active":active.starts_with("Active "),
        "active_issue":active.strip_prefix("Active ").and_then(|s|s.split_whitespace().next()).and_then(issue),
        "closed":!closed.is_empty(),"closed_issues":ids,
        "pending_checks":active.contains("unresolved acceptance")||active.contains("outstanding required")})
}

enum Mark {
    Compact,
    Redirect,
    Developer(String),
    Answer(String, bool),
    Tool(Option<[u8; 32]>, Option<String>),
    Tokens([u64; 3]),
}
#[derive(Default)]
struct Timeline {
    hooks: Vec<(i64, Value)>,
    marks: Vec<(i64, Mark)>,
}
#[derive(Default)]
pub struct Audit {
    sessions: BTreeMap<String, Timeline>,
    start: i64,
    now: i64,
    status: &'static str,
}

impl Audit {
    pub fn load(home: &Path, start: i64, now: i64) -> Self {
        let mut a = Self {
            start,
            now,
            status: "unavailable",
            ..Self::default()
        };
        let path = home.join(".local/state/keiko/hook-events.jsonl");
        let Ok(meta) = path.symlink_metadata() else {
            return a;
        };
        if !meta.is_file() || meta.len() > 5 * 1024 * 1024 {
            return a;
        }
        let Ok(data) = fs::read_to_string(path) else {
            return a;
        };
        a.status = if meta.len() >= 4 * 1024 * 1024 {
            "capped"
        } else {
            "read"
        };
        for line in data.lines().filter(|line| !line.trim().is_empty()) {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                a.status = "partial";
                continue;
            };
            if v["host"] == "codex"
                && v["recovery"]["root"] != false
                && matches!(v["event"].as_str(), Some("PostCompact" | "SessionStart"))
                && let Some((id, t)) = v["session"].as_str().zip(v["at_ms"].as_i64())
                && (start..=now).contains(&t)
            {
                a.sessions.entry(id.into()).or_default().hooks.push((t, v));
            }
        }
        a
    }
    pub fn tokens(&mut self, id: &str, t: i64, n: [u64; 3]) {
        self.sessions
            .entry(id.into())
            .or_default()
            .marks
            .push((t, Mark::Tokens(n)));
    }
    pub fn tool(&mut self, id: &str, t: i64, p: &Value, fingerprint: Option<[u8; 32]>) {
        let name = p["name"].as_str().unwrap_or_default();
        let input = p["arguments"].as_str().or_else(|| p["input"].as_str());
        let target = input
            .filter(|s| s.len() < 4096 && name == "exec_command")
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| {
                let args: Vec<_> = v["cmd"].as_str()?.split_ascii_whitespace().collect();
                match args.as_slice() {
                    ["gh" | "glab", "issue", "view", n] => issue(&format!("#{n}")),
                    _ => None,
                }
            });
        self.sessions
            .entry(id.into())
            .or_default()
            .marks
            .push((t, Mark::Tool(fingerprint, target)));
    }
    pub fn observe(&mut self, id: &str, t: i64, kind: &str, p: &Value) {
        let mark = match (kind, p["type"].as_str()) {
            ("compacted", _) => Mark::Compact,
            ("response_item", Some("message")) => {
                if p["role"] == "user" {
                    Mark::Redirect
                } else {
                    let Some(items) = p["content"].as_array() else {
                        return;
                    };
                    let mut texts = items.iter().filter_map(|v| v["text"].as_str());
                    match p["role"].as_str() {
                        Some("developer") => {
                            let Some(s) = texts.find(|s| {
                                s.contains("Active ") || s.contains("Closed in schedule:")
                            }) else {
                                return;
                            };
                            Mark::Developer(digest(s.trim().as_bytes()))
                        }
                        Some("assistant") => {
                            let s = texts.collect::<String>();
                            Mark::Answer(digest(s.as_bytes()), s.trim_end().ends_with(['?', '？']))
                        }
                        _ => return,
                    }
                }
            }
            _ => return,
        };
        self.sessions
            .entry(id.into())
            .or_default()
            .marks
            .push((t, mark));
    }
    pub fn output(self) -> Value {
        let mut episodes = Vec::new();
        for (id, mut stream) in self.sessions {
            stream.marks.sort_by_key(|m| m.0);
            stream.hooks.sort_by_key(|m| m.0);
            for (i, (t, m)) in stream.marks.iter().enumerate() {
                if matches!(m, Mark::Compact) {
                    episodes.push(stream.episode(&id, i, *t, self.start, self.now));
                }
            }
        }
        json!({"window_ms":WINDOW,"hook_log":self.status,"episodes":episodes,
            "extra_tokens_attributable_to_recovery":null})
    }
}

#[derive(Default)]
struct Window {
    tokens: [u64; 3],
    updates: usize,
    tools: usize,
    ids: HashSet<[u8; 32]>,
    questions: HashSet<String>,
}
impl Window {
    fn add(&mut self, m: &Mark) {
        match m {
            Mark::Tokens(nums) => {
                self.updates += 1;
                for (total, n) in self.tokens.iter_mut().zip(nums) {
                    *total = total.saturating_add(*n)
                }
            }
            Mark::Tool(id, _) => {
                self.tools += 1;
                if let Some(key) = id {
                    self.ids.insert(*key);
                }
            }
            Mark::Answer(id, true) => {
                self.questions.insert(id.clone());
            }
            _ => {}
        }
    }
    fn summary(&self) -> Value {
        json!({"calls":self.tools,"fingerprinted_distinct_calls":self.ids.len(),
          "token_updates":self.updates,"uncached_input":self.tokens[0],"cache_read":self.tokens[1],"output":self.tokens[2]})
    }
}

impl Timeline {
    fn episode(&self, id: &str, index: usize, t: i64, start: i64, now: i64) -> Value {
        let mut before = Window::default();
        let mut after = Window::default();
        let mut complete = t - start >= WINDOW && now - t >= WINDOW;
        for (at, m) in self.marks[..index].iter().rev() {
            if *at < t - WINDOW {
                break;
            }
            if matches!(m, Mark::Compact | Mark::Redirect) {
                complete = false;
                break;
            }
            before.add(m);
        }
        let mut end = t + WINDOW;
        let mut interrupted = false;
        let mut first = None;
        let mut response = None;
        let mut developers = Vec::new();
        let mut repeats = 0;
        let mut questions = 0;
        for (at, m) in &self.marks[index + 1..] {
            if *at >= end {
                break;
            }
            match m {
                Mark::Redirect | Mark::Compact => {
                    interrupted = true;
                    complete = false;
                    end = *at;
                    break;
                }
                Mark::Developer(hash) if response.is_none() => developers.push((*at, hash)),
                Mark::Tool(key, target) => {
                    response.get_or_insert(*at);
                    first.get_or_insert((*at, target));
                    repeats += usize::from(key.is_some_and(|k| before.ids.contains(&k)));
                }
                Mark::Answer(key, q) => {
                    response.get_or_insert(*at);
                    questions += usize::from(*q && before.questions.contains(key));
                }
                _ => {}
            }
            after.add(m);
        }
        let mut hooks = self.hooks.iter().filter(|(at, _)| {
            *at >= t && *at < end && *at - t <= 10_000 && *at <= response.unwrap_or(end)
        });
        let post = hooks.find(|(_, h)| h["event"] == "PostCompact");
        let start_hook = post
            .and_then(|_| hooks.next())
            .filter(|(_, h)| h["event"] == "SessionStart");
        let paired = start_hook.filter(|(_, h)| {
            h["recovery"]["source"] == "compact"
                && h["action"] != "fault"
                && post.is_some_and(|(_, p)| p["action"] != "fault")
        });
        let context = paired.map(|(_, h)| &h["recovery"]["cue"]);
        let observed = paired.is_some_and(|(at, h)| {
            developers
                .iter()
                .any(|(ts, s)| ts >= at && h["recovery"]["cue"]["digest"] == s.as_str())
        });
        let mut alignment = "unknown";
        if let (Some((_, Some(target))), Some(c)) = (first, context) {
            let active = c["active_issue"] == target.as_str();
            let closed = c["closed_issues"]
                .as_array()
                .is_some_and(|v| v.iter().any(|s| s == target.as_str()));
            alignment = match (active, closed) {
                (true, false) => "active_issue_read",
                (false, true) => "closed_issue_read",
                _ => "unknown",
            };
        }
        json!({"session_hash":&id[..12],"compact_ms":t,"post_observed":post.is_some(),
            "session_start_observed":start_hook.is_some(),"compact_pair_verified":paired.is_some(),
            "context_emitted":context.map(|v|!v.is_null()),
            "active":context.map(|v|&v["active"]),"closed":context.map(|v|&v["closed"]),
            "pending_checks":context.map(|v|&v["pending_checks"]),
            "context_observed_before_first_response":observed.then_some(true),
            "first_tool_ms":first.map(|(at,_)|at-t),"first_tool_relation":alignment,
            "interrupted":interrupted,"full_windows":complete,"before":before.summary(),"after":after.summary(),
            "exact_repeated_calls":repeats,"exact_repeated_questions":questions})
    }
}
