//! Local observation only. No network, prompt output, quota allocation or billing inference.
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};
use walkdir::WalkDir;

#[derive(Default)]
struct Counts {
    updates: u64,
    fresh: u64,
    cached: u64,
    output: u64,
    large: u64,
    compactions: u64,
    failures: u64,
    cache_write: u64,
    tool_bytes: u64,
    repeat_bytes: u64,
}

impl Counts {
    fn add(&mut self, fresh: u64, cached: u64, output: u64) {
        self.updates += 1;
        self.fresh += fresh;
        self.cached += cached;
        self.output += output;
        self.large += u64::from(fresh + cached >= 100_000);
    }
    fn advice(&self) -> Vec<&'static str> {
        let mut advice = Vec::new();
        if self.repeat_bytes > 0 {
            advice.push("Check repeated large results for polling. Reuse unchanged evidence.");
        }
        if self.large >= 5 && self.large * 2 >= self.updates {
            advice.push("Keep long outputs in local files and hand off at a task boundary.");
        }
        if self.compactions >= 2 {
            advice.push("Compare context reloads with the latest project checkpoint.");
        }
        if self.failures >= 2 {
            advice.push("Inspect failed calls for repeated inputs before retrying.");
        }
        if self.fresh > 100_000 && self.cached < self.fresh {
            advice.push("Check prefix churn and repeated uncached inputs.");
        }
        advice
    }
    fn value(&self) -> Value {
        let input = self.fresh + self.cached + self.cache_write;
        json!({"updates":self.updates,"uncached_input":self.fresh,"cache_read":self.cached,
            "output":self.output,"cache_write":self.cache_write,"tool_bytes":self.tool_bytes,
            "repeated_large_tool_bytes":self.repeat_bytes,
            "cache_share":(input>0).then(|| self.cached as f64/input as f64),
            "inputs_over_100k":self.large,"compactions":self.compactions,"tool_failures":self.failures})
    }
}

#[derive(Default)]
struct Report {
    recovery: crate::recovery_audit::Audit,
    by_session: BTreeMap<(String, String, String, String), Counts>,
    totals: BTreeMap<String, Counts>,
    weekly: BTreeMap<i64, (i64, f64)>,
    seen: HashSet<(String, String)>,
    blocks: BTreeMap<(String, String, String), BlockGroup>,
    invalid: u64,
}

#[derive(Default)]
struct BlockGroup {
    calls: HashSet<String>,
    inputs: HashSet<[u8; 32]>,
    matched: usize,
    times: Vec<i64>,
}

impl BlockGroup {
    fn summary(self, (project, session, reason): (String, String, String)) -> Value {
        let distinct = self.inputs.len();
        let repeats = self.matched - distinct;
        json!({"project":project,"session_hash":session,"reason_hash":reason,
            "times_ms":self.times,"blocks":self.calls.len(),"identical_retries":repeats,
            "distinct_inputs":distinct,"unknown_inputs":self.calls.len()-self.matched,
            "review_rule_scope":distinct>1,"review_unchanged_retry":repeats>0})
    }
}

fn timestamp(r: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(r.as_str()?)
        .ok()
        .map(|d| d.timestamp_millis())
}

impl Report {
    fn tool(
        &mut self,
        key: &(String, String, String, String),
        bytes: &[u8],
        failed: bool,
        seen: &mut HashSet<[u8; 32]>,
    ) {
        let repeated = bytes.len() >= 4096 && !seen.insert(Sha256::digest(bytes).into());
        for v in [
            self.totals.entry(key.0.clone()).or_default(),
            self.by_session.entry(key.clone()).or_default(),
        ] {
            v.failures += u64::from(failed);
            v.tool_bytes += bytes.len() as u64;
            if repeated {
                v.repeat_bytes += bytes.len() as u64;
            }
        }
    }

    fn claude(&mut self, file: &Path, start: i64, now: i64) {
        let Ok(f) = File::open(file) else {
            self.invalid += 1;
            return;
        };
        let mut seen = HashSet::new();
        let mut model = String::from("unknown");
        for line in BufReader::new(f).split(b'\n') {
            let Ok(line) = line else {
                self.invalid += 1;
                break;
            };
            let Ok(v) = serde_json::from_slice::<Value>(&line) else {
                self.invalid += 1;
                continue;
            };
            let Some(t) = timestamp(&v["timestamp"]) else {
                continue;
            };
            if !(start..=now).contains(&t) {
                continue;
            }
            let Some(id) = v["sessionId"].as_str().or(v["session_id"].as_str()) else {
                continue;
            };
            let session = crate::trace::digest(id.as_bytes())[..12].to_owned();
            let project = v["cwd"]
                .as_str()
                .and_then(|c| Path::new(c).file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("unknown");
            let msg = &v["message"];
            if let Some(name) = msg["model"].as_str() {
                model = name.into()
            }
            let key = (
                "claude".to_string(),
                project.to_owned(),
                session,
                model.clone(),
            );
            if v["type"] == "user" {
                if let Some(parts) = msg["content"].as_array() {
                    for part in parts.iter().filter(|p| p["type"] == "tool_result") {
                        if let Some(s) = part["content"].as_str() {
                            self.tool(&key, s.as_bytes(), part["is_error"] == true, &mut seen);
                        }
                    }
                }
                continue;
            }
            if v["type"] != "assistant" || msg["usage"].is_null() {
                continue;
            }
            let u = &msg["usage"];
            let (Some(input), Some(write), Some(read), Some(out), Some(req)) = (
                u["input_tokens"].as_u64(),
                u["cache_creation_input_tokens"].as_u64(),
                u["cache_read_input_tokens"].as_u64(),
                u["output_tokens"].as_u64(),
                v["requestId"].as_str().or(msg["id"].as_str()),
            ) else {
                self.invalid += 1;
                continue;
            };
            if req.is_empty() || !self.seen.insert(("claude".into(), req.into())) {
                continue;
            }
            for c in [
                self.totals.entry("claude".into()).or_default(),
                self.by_session.entry(key).or_default(),
            ] {
                c.add(input, read, out);
                c.cache_write += write;
            }
        }
    }
    fn observe(&mut self, file: &Path, agy: bool, start: i64, now: i64) {
        let Ok(f) = File::open(file) else {
            self.invalid += 1;
            return;
        };
        let mut project = String::from("unknown");
        let mut model = String::from("unknown");
        let host = if agy { "agy" } else { "codex" };
        let mut id = file
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if !agy {
            id = file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
        }
        let mut reader = BufReader::new(f);
        let mut tools = HashSet::new();
        let mut calls = BTreeMap::<String, [u8; 32]>::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Err(_) => {
                    self.invalid += 1;
                    break;
                }
                _ => {}
            }
            let prefix = String::from_utf8_lossy(&line[..line.len().min(1024)]);
            if ![
                "session_meta",
                "turn_context",
                "token_count",
                "compacted",
                "\"message\"",
                "CommandExecution",
                "custom_tool_call",
                "function_call",
                "PLANNER_RESPONSE",
                "GENERIC",
            ]
            .iter()
            .any(|k| prefix.contains(k))
            {
                continue;
            }
            let Ok(row) = serde_json::from_slice::<Value>(&line) else {
                self.invalid += 1;
                continue;
            };
            let p = if agy { &row } else { &row["payload"] };
            let kind = row["type"].as_str().unwrap_or_default();
            if kind == "session_meta" {
                if let Some(v) = p["id"].as_str() {
                    id = v.to_owned();
                }
                if let Some(v) = p["cwd"].as_str().and_then(|s| Path::new(s).file_name()) {
                    project = v.to_string_lossy().into_owned();
                }
                continue;
            }
            if kind == "turn_context" || kind == "PLANNER_RESPONSE" {
                model = p["model"].as_str().unwrap_or("unknown").to_owned();
                if !agy {
                    continue;
                }
            }
            let Some(t) = timestamp(if agy {
                &row["created_at"]
            } else {
                &row["timestamp"]
            }) else {
                continue;
            };
            if !(start..=now).contains(&t) {
                continue;
            }
            let full = crate::trace::digest(id.as_bytes());
            let session = full[..12].to_owned();
            if !agy {
                self.recovery.observe(&full, t, kind, p);
            }
            if kind == "response_item" {
                if matches!(
                    p["type"].as_str(),
                    Some("custom_tool_call" | "function_call")
                ) {
                    let fingerprint =
                        p["input"]
                            .as_str()
                            .or_else(|| p["arguments"].as_str())
                            .map(|input| {
                                let mut hash = Sha256::new();
                                hash.update(p["name"].as_str().unwrap_or_default());
                                hash.update([0]);
                                hash.update(input);
                                hash.finalize().into()
                            });
                    self.recovery.tool(&full, t, p, fingerprint);
                    if let (Some(call), Some(key)) = (p["call_id"].as_str(), fingerprint) {
                        calls.insert(call.into(), key);
                    }
                    continue;
                }
                let Some(call) = p["call_id"].as_str() else {
                    continue;
                };
                if let Some("custom_tool_call_output" | "function_call_output") = p["type"].as_str()
                {
                    let input = calls.remove(call);
                    let output = &p["output"];
                    let texts = output
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v["text"].as_str());
                    let reason = output.as_str().into_iter().chain(texts).find_map(|s| {
                        s.trim_start()
                            .strip_prefix("Script error:\n")
                            .unwrap_or(s)
                            .trim_start()
                            .strip_prefix("Command blocked by PreToolUse hook: ")
                    });
                    if let Some(reason) = reason {
                        let signature = reason
                            .split(". Protected path(s):")
                            .next()
                            .unwrap_or(reason)
                            .trim();
                        let key = crate::trace::digest(signature.as_bytes())[..12].to_owned();
                        let group = self
                            .blocks
                            .entry((project.clone(), session, key))
                            .or_default();
                        if group.calls.insert(call.into()) {
                            group.times.push(t);
                            if let Some(digest) = input {
                                group.matched += 1;
                                group.inputs.insert(digest);
                            }
                        }
                    }
                }
                continue;
            }
            let key = (
                host.to_owned(),
                project.clone(),
                session.clone(),
                model.clone(),
            );
            if !agy && p["type"] == "item_completed" && p["item"]["type"] == "CommandExecution" {
                let item = &p["item"];
                self.tool(
                    &key,
                    item["aggregated_output"].as_str().unwrap_or("").as_bytes(),
                    item["exit_code"].as_i64().is_some_and(|n| n != 0),
                    &mut tools,
                );
                continue;
            }
            let total = self.totals.entry(host.into()).or_default();
            if kind == "compacted" {
                total.compactions += 1;
                self.by_session.entry(key).or_default().compactions += 1;
                continue;
            }
            if agy && kind == "GENERIC" {
                if p["exit_code"].as_i64().is_some_and(|n| n != 0) {
                    total.failures += 1;
                    self.by_session.entry(key).or_default().failures += 1;
                }
                continue;
            }
            let (u, mark, cache) = if agy && kind == "PLANNER_RESPONSE" {
                let Some(response) = p["response_id"].as_str().filter(|s| !s.is_empty()) else {
                    self.invalid += 1;
                    continue;
                };
                (p, response.to_string(), "cache_read_tokens")
            } else if !agy && p["type"] == "token_count" {
                let rates = &p["rate_limits"];
                for w in [&rates["primary"], &rates["secondary"]] {
                    if rates["limit_id"] == "codex"
                        && w["window_minutes"] == 10080
                        && let (Some(reset), Some(used)) =
                            (w["resets_at"].as_i64(), w["used_percent"].as_f64())
                    {
                        self.weekly.insert(t, (reset, used));
                    }
                }
                let Some(mark) = p["info"]["total_token_usage"]["total_tokens"].as_u64() else {
                    continue;
                };
                (
                    &p["info"]["last_token_usage"],
                    mark.to_string(),
                    "cached_input_tokens",
                )
            } else {
                continue;
            };
            let (Some(input), Some(cached), Some(output)) = (
                u["input_tokens"].as_u64(),
                u[cache].as_u64(),
                u["output_tokens"].as_u64(),
            ) else {
                self.invalid += 1;
                continue;
            };
            // Codex includes cached reads in input. agy reports them separately.
            let Some(fresh) = (if agy {
                Some(input)
            } else {
                input.checked_sub(cached)
            }) else {
                self.invalid += 1;
                continue;
            };
            if !self.seen.insert((session, mark)) {
                continue;
            }
            total.add(fresh, cached, output);
            if !agy {
                self.recovery.tokens(&full, t, [fresh, cached, output]);
            }
            self.by_session
                .entry(key)
                .or_default()
                .add(fresh, cached, output);
        }
    }

    fn output(self, hours: u32) -> Value {
        let mut rows: Vec<_> = self.by_session.into_iter().collect();
        rows.sort_by_key(|(_, v)| std::cmp::Reverse(v.fresh));
        let sessions: Vec<_> = rows
            .into_iter()
            .map(|((host, project, id, model), v)| {
                json!({"host":host,"project":project,"session_hash":id,"model":model,
                   "counts":v.value(),"recommendations":v.advice()})
            })
            .collect();
        let weekly=self.weekly.last_key_value().and_then(|(&end,&(reset,used))|{
            let (&first,&(_,initial))=self.weekly.iter().find(|(_,v)|v.0==reset)?;
            Some(json!({"reset_s":reset,"first_ms":first,"last_ms":end,"from_pct":initial,"to_pct":used,
                "change_pp":(first<end).then_some(used-initial)}))
        });
        let totals: BTreeMap<_, _> = self.totals.iter().map(|(k, v)| (k, v.value())).collect();
        json!({"schema":"keiko.usage.v1","state":"completed","hours":hours,"weekly":weekly,"hosts":totals,"sessions":sessions,
        "codex_pretool_blocks":self.blocks.into_iter().map(|(k,g)|g.summary(k)).collect::<Vec<_>>(),
        "recovery":self.recovery.output(),"skipped":self.invalid,"attributable_to_hooks":null})
    }
}

pub fn analyze(home: &Path, hours: u32) -> Value {
    let now = DateTime::<Utc>::from(std::time::SystemTime::now()).timestamp_millis();
    let start = now - i64::from(hours) * 3600000;
    let mut report = Report {
        recovery: crate::recovery_audit::Audit::load(home, start, now),
        ..Default::default()
    };
    for (base, agy) in [
        (
            std::env::var_os("CODEX_HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"))
                .join("sessions"),
            false,
        ),
        (home.join(".gemini/antigravity-cli/brain"), true),
    ] {
        if !base.is_dir() {
            continue;
        }
        for entry in WalkDir::new(base)
            .max_depth(4)
            .into_iter()
            .filter_entry(|e| {
                !agy || !e.file_type().is_dir()
                    || e.depth() < 2
                    || matches!(e.file_name().to_str(), Some(".system_generated" | "logs"))
            })
        {
            let Ok(e) = entry else {
                report.invalid += 1;
                continue;
            };
            let name = e.file_name().to_string_lossy();
            if !e.file_type().is_file()
                || !(if agy {
                    name == "transcript_full.jsonl"
                } else {
                    name.starts_with("rollout-") && name.ends_with(".jsonl")
                })
            {
                continue;
            }
            if e.metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .is_some_and(|t| DateTime::<Utc>::from(t).timestamp_millis() < start)
            {
                continue;
            }
            report.observe(e.path(), agy, start, now);
        }
    }
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"))
        .join("projects");
    if claude.is_dir() {
        for e in WalkDir::new(claude).max_depth(6) {
            let Ok(e) = e else {
                report.invalid += 1;
                continue;
            };
            if e.file_type().is_file()
                && e.path().extension().is_some_and(|s| s == "jsonl")
                && e.metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .is_some_and(|m| DateTime::<Utc>::from(m).timestamp_millis() >= start)
            {
                report.claude(e.path(), start, now);
            }
        }
    }
    report.output(hours)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_rule_recurrence_from_identical_retries() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("events");
        let mut lines = String::new();
        for (id, input) in [
            ("a", "private"),
            ("b", "private"),
            ("c", "changed"),
            ("c", "changed"),
        ] {
            for payload in [
                json!({"type":"custom_tool_call","input":input,"call_id":id}),
                json!({"type":"custom_tool_call_output","call_id":id,"output":[{"text":"Script error:\nCommand blocked by PreToolUse hook: secret"}]}),
            ] {
                lines.push_str(&format!("{}\n",json!({"type":"response_item","timestamp":"2026-12-30T01:01:01Z","payload":payload})));
            }
        }
        std::fs::write(&f, lines).unwrap();
        let mut r = Report::default();
        r.observe(&f, false, 0, i64::MAX);
        let v = r.output(1);
        let g = &v["codex_pretool_blocks"][0];
        assert_eq!(g["blocks"], 3);
        assert_eq!(g["identical_retries"], 1);
        assert_eq!(g["distinct_inputs"], 2);
        assert!(!v.to_string().contains("private") && !v.to_string().contains("secret"));
    }
    #[test]
    fn claude_separates_writes_and_deduplicates_stream_chunks() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("data");
        let row = json!({"type":"assistant","timestamp":"2026-12-30T01:01:01Z","sessionId":"s","requestId":"r","message":{"usage":{"input_tokens":3,"output_tokens":5,"cache_read_input_tokens":40,"cache_creation_input_tokens":17}}});
        let tool = json!({"type":"user","timestamp":"2026-12-30T01:01:01Z","sessionId":"s","message":{"content":[{"type":"tool_result","content":"x".repeat(4096)}]}});
        std::fs::write(&f, format!("{row}\n{row}\n{tool}\n{tool}")).unwrap();
        let mut r = Report::default();
        r.claude(&f, 0, i64::MAX);
        let v = r.output(1);
        assert_eq!(v["hosts"]["claude"]["cache_write"], 17);
        assert_eq!(v["hosts"]["claude"]["updates"], 1);
        assert_eq!(v["hosts"]["claude"]["repeated_large_tool_bytes"], 4096);
    }
    #[test]
    fn agy_cache_is_separate_and_content_is_private() {
        let temp = tempfile::tempdir().unwrap();
        let f = temp.path().join("b");
        let row = json!({"type":"PLANNER_RESPONSE","response_id":"r","model":"test",
            "created_at":"2026-12-30T01:01:01Z","input_tokens":9,"cache_read_tokens":42,
            "output_tokens":3,"content":"private-marker"});
        std::fs::write(&f, format!("{row}\n{row}\n")).unwrap();
        let mut r = Report::default();
        r.observe(&f, true, 0, i64::MAX);
        let v = r.output(3);
        assert_eq!(v["hosts"]["agy"]["uncached_input"], 9);
        assert_eq!(v["hosts"]["agy"]["cache_read"], 42);
        assert!(!v.to_string().contains("private-marker"));
        assert!(v["weekly"].is_null());
    }
    #[test]
    fn duplicate_updates_and_prior_windows_do_not_inflate_usage() {
        let temp = tempfile::tempdir().unwrap();
        let f = temp.path().join("a");
        let mut data = String::new();
        for (sec, reset, used, mark) in [(1, 1, 97, 7), (2, 2, 2, 7), (3, 2, 4, 8)] {
            let v = json!({"timestamp":format!("2026-12-30T01:01:0{sec}Z"),"payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":mark},"last_token_usage":{"input_tokens":50,"cached_input_tokens":40,"output_tokens":3,"reasoning_output_tokens":2}},"rate_limits":{"limit_id":"codex","primary":{"used_percent":used,"window_minutes":10080,"resets_at":reset}}}});
            data.push_str(&format!("{v}\n"));
        }
        std::fs::write(&f, data).unwrap();
        let mut r = Report::default();
        r.observe(&f, false, 0, i64::MAX);
        let v = r.output(3);
        assert_eq!(v["weekly"]["change_pp"], 2.);
        assert_eq!(v["hosts"]["codex"]["uncached_input"], 20);
        assert_eq!(v["hosts"]["codex"]["output"], 6);
        assert!(v["attributable_to_hooks"].is_null());
    }
}
