//! Codex lifecycle adapter. Persist only routing flags, never prompts or tool results.
use crate::{
    review::{self, Action, Request},
    scope::Scope,
    trace,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::Write, path::PathBuf};

#[derive(Serialize, Deserialize, Default)]
struct State {
    active: bool,
    pending: bool,
}

fn string<'a>(event: &'a Value, key: &str) -> &'a str {
    event[key].as_str().unwrap_or_default()
}

fn route(event: &Value, kind: &str, draft: &str) -> Result<(Value, Option<String>)> {
    let home =
        PathBuf::from(std::env::var_os("HOME").context("Missing home")?).join(".local/state/keiko");
    let file = home.join("scopes.json");
    let id = string(event, "session_id");
    let cwd = string(event, "cwd");
    if id.is_empty() || cwd.is_empty() || !file.is_file() {
        return Ok((json!({}), None));
    }
    let root = PathBuf::from(cwd).canonicalize()?;
    let profiles: Vec<Scope> = trace::load(&file)?;
    let Some(scope) = profiles
        .iter()
        .filter(|p| root.starts_with(&p.root))
        .max_by_key(|p| p.root.components().count())
    else {
        return Ok((json!({}), None));
    };
    let key = trace::digest(&serde_json::to_vec(&(
        &scope.root,
        id,
        event["agent_id"].as_str(),
    ))?);
    let dir = home.join("sessions");
    let path = dir.join(key);
    let mut state: State = if path.is_file() {
        trace::load(&path)?
    } else {
        State::default()
    };
    let mut inject = false;
    match kind {
        "UserPromptSubmit" => {
            let prompt = string(event, "prompt");
            let follow = matches!(
                prompt.trim().to_lowercase().as_str(),
                "繼續" | "接著做" | "好" | "下一步" | "continue" | "resume"
            );
            state.active = scope.relevant(prompt) || (state.active && follow);
            state.pending = false;
            inject = state.active;
        }
        "PostCompact" => {
            state.pending = state.active;
        }
        "PostToolUse" => {
            if !state.active && scope.relevant(&event["tool_input"].to_string()) {
                state.active = true;
                state.pending = true;
            }
            if !state.pending {
                return Ok((json!({}), None));
            }
            inject = true;
            state.pending = false;
        }
        "Stop" if state.active || scope.relevant(draft) => {
            let missing = scope.missing(draft);
            let reason=(!missing.is_empty()).then(||format!("The whole-flow claim omits {}. {} Reconcile with existing evidence. Narrow the claim if checks are missing. Do not start a qualification run from this hook.",missing.join(", "),scope.context));
            return Ok((json!({}), reason));
        }
        _ => return Ok((json!({}), None)),
    }
    if state.active || path.exists() {
        fs::create_dir_all(&dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&serde_json::to_vec(&state)?)?;
        tmp.persist(path)?;
    }
    let reply = if inject {
        json!({"hookSpecificOutput":{"hookEventName":kind,"additionalContext":scope.context}})
    } else {
        json!({})
    };
    Ok((reply, None))
}

pub fn handle(event: Value) -> Result<Value> {
    let kind = string(&event, "hook_event_name");
    let draft = string(&event, "last_assistant_message");
    let (reply, scope) = route(&event, kind, draft)?;
    if kind != "Stop" || draft.trim().is_empty() {
        return Ok(reply);
    }
    let decision = review::decide(Request {
        schema: "keiko.review.v1".into(),
        draft: draft.into(),
        previous: None,
    })?;
    let mut reasons = Vec::new();
    if let Some(reason) = scope {
        reasons.push(reason);
    }
    if decision.action == Action::Revise {
        reasons.push(format!(
            "{} {}",
            decision.guidance,
            serde_json::to_string(&decision.reasons.iter().take(8).collect::<Vec<_>>())?
        ));
    }
    if reasons.is_empty() {
        return Ok(reply);
    }
    if event["stop_hook_active"] == true {
        return Ok(
            json!({"systemMessage":"Keiko still sees an unresolved reporting risk. Check the evidence before relying on this claim."}),
        );
    }
    Ok(json!({"decision":"block","reason":reasons.join("\n")}))
}
