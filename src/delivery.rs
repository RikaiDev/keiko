//! Keep separate observations for plan steps and remote fields, without storing their contents.
use crate::{scope, trace};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io::Write, path::Path};

type Pending = BTreeMap<String, Option<String>>;

fn pending_file(root: &Path, session: &Value, agent: &Value) -> Result<std::path::PathBuf> {
    Ok(scope::home()?
        .join("delivery")
        .join(trace::digest(&serde_json::to_vec(&(root, session, agent))?)))
}

pub fn summary(root: &Path, session: &str, agent: Option<&str>) -> Result<Value> {
    let file = pending_file(root, &serde_json::json!(session), &serde_json::json!(agent))?;
    if !file.try_exists()? {
        return Ok(serde_json::json!({"pending_record":false}));
    }
    let pending: Pending = trace::load(&file)?;
    let steps = pending.values().filter(|v| v.is_none()).count();
    Ok(
        serde_json::json!({"pending_record":true,"open_steps":steps,"fields_awaiting_readback":pending.len()-steps}),
    )
}

fn key(v: &Value) -> String {
    trace::digest(v.to_string().as_bytes())
}

fn observe(e: &Value, pending: &mut Pending, retired: impl Fn(&str) -> bool) -> bool {
    let input = &e["tool_input"];
    let result = &e["tool_response"];
    if result["isError"] == true || result["success"] == false {
        return false;
    }
    let mut changed = false;
    match e["tool_name"].as_str() {
        Some("update_plan") if result["success"] == true || result == "Plan updated" => {
            for item in input["plan"].as_array().into_iter().flatten() {
                let Some(step) = item["step"].as_str().filter(|s| !s.trim().is_empty()) else {
                    continue;
                };
                let id = key(&serde_json::json!(["step", step.trim()]));
                match item["status"].as_str() {
                    Some("pending" | "in_progress") => {
                        if retired(step.trim()) {
                            continue;
                        }
                        changed |= pending.insert(id, None) != Some(None);
                    }
                    Some("completed") => changed |= pending.remove(&id).is_some(),
                    _ => {}
                }
            }
        }
        Some("http_request")
            if (result["status"].is_null() && result["success"] == true)
                || result["status"]
                    .as_u64()
                    .is_some_and(|s| (200..300).contains(&s)) =>
        {
            let Some(url) = input["url"]
                .as_str()
                .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
            else {
                return false;
            };
            let (write, body) = match input["method"].as_str() {
                Some("PATCH" | "PUT") => (true, &input["json"]),
                Some("GET") => (false, &result["json"]),
                _ => return false,
            };
            for (field, value) in body.as_object().into_iter().flatten() {
                if !matches!(value, Value::String(_) | Value::Bool(_) | Value::Number(_)) {
                    continue;
                }
                let id = key(&serde_json::json!(["field", url, field]));
                let expected = Some(key(value));
                if write {
                    changed |= pending.insert(id, expected.clone()) != Some(expected);
                } else if pending.get(&id) == Some(&expected) {
                    pending.remove(&id);
                    changed = true;
                }
            }
        }
        _ => {}
    }
    changed
}

pub fn event(e: &Value, kind: &str) -> Result<Option<String>> {
    let projected;
    let observation = match (kind, e["tool_name"].as_str()) {
        ("PostToolUse", Some("exec_command" | "Bash" | "shell_command" | "run_command")) => {
            let Some(value) = curl_observation(e) else {
                return Ok(None);
            };
            projected = value;
            &projected
        }
        ("PostToolUse", Some("http_request" | "update_plan")) => e,
        ("PostToolUse", _) => return Ok(None),
        _ => e,
    };
    let mut guidance = None;
    const ACCESS_WINDOW: &str = concat!(
        r"(?i)\baccess (?:expires|ends|closes)\b|",
        r"(?:vpn|連線|操作窗口|維護窗口|存取權|權限)[^。\n]{0,24}",
        r"(?:到期|截止|限時|關閉|只到|開放到|expires|deadline)"
    );
    if kind == "UserPromptSubmit"
        && let Some(prompt) = e["prompt"].as_str()
        && regex::Regex::new(ACCESS_WINDOW)?.is_match(prompt)
    {
        guidance = Some("Check the actual access window and approved source now. Separate independently executable changes from builds. Verify live effects and the operator workflow separately. Do not infer permission from a deadline.".into());
    }
    let Ok(root) = Path::new(e["cwd"].as_str().unwrap_or_default()).canonicalize() else {
        return Ok(guidance);
    };
    let dir = scope::home()?.join("delivery");
    let path = pending_file(&root, &e["session_id"], &e["agent_id"])?;
    if !path.try_exists()? && kind != "PostToolUse" {
        return Ok(guidance);
    }
    fs::create_dir_all(&dir)?;
    let lock = fs::File::create(dir.join("update.lock"))?;
    lock.lock()?;
    let mut pending: Pending = if path.try_exists()? {
        trace::load(&path)?
    } else {
        Pending::new()
    };
    if kind == "PostToolUse" {
        if !observe(observation, &mut pending, crate::focus::retired_steps(e)?) {
            return Ok(None);
        }
        ensure!(pending.len() <= 512, "Review outstanding delivery evidence");
        if pending.is_empty() {
            if path.try_exists()? {
                fs::remove_file(path)?;
            }
            return Ok(None);
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(&serde_json::to_vec(&pending)?)?;
        tmp.persist(path)?;
    }
    let steps = pending.values().filter(|v| v.is_none()).count();
    let fields = pending.len() - steps;
    Ok(Some(format!(
        "{steps} unfinished plan steps, {fields} remote fields awaiting readback. Prioritize independent authorized work before access expires. Recheck each changed field on the same target. Test operator controls separately from API access. Report remaining blockers explicitly."
    )))
}

// Admit only simple, fail-on-HTTP-error calls. Never evaluate shell input.
fn curl_observation(e: &Value) -> Option<Value> {
    let req = &e["tool_input"];
    let res = &e["tool_response"];
    if res["exit_code"] != 0 || res["success"] == false || res["isError"] == true {
        return None;
    }
    let cmd = req["cmd"]
        .as_str()
        .or(req["command"].as_str())
        .or(req["CommandLine"].as_str())?
        .trim();
    if !cmd.starts_with("curl ")
        || cmd.len() > 16384
        || cmd.contains(['\n', '`', '$', ';', '|', '&', '<', '>'])
    {
        return None;
    }
    let pattern = regex::Regex::new(
        r"^curl -fsS(?: -X (PATCH|PUT) --json '([^']+)')? (https?://[a-zA-Z0-9._:/%~-]+)$",
    )
    .ok()?;
    let capture = pattern.captures(cmd)?;
    let method = capture.get(1).map_or("GET", |m| m.as_str());
    let data: Value = serde_json::from_str(capture.get(2).map_or("null", |m| m.as_str())).ok()?;
    let body: Value = if method == "GET" {
        serde_json::from_str(res["output"].as_str().or(res["stdout"].as_str())?).ok()?
    } else {
        Value::Null
    };
    Some(serde_json::json!({"tool_name":"http_request",
        "tool_input":{"method":method,"url":&capture[3],"json":data},
        "tool_response":{"success":true,"json":body}}))
}
