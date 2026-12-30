//! Codex lifecycle adapter. Persist only routing flags, never prompts or tool results.
use crate::{
    review::{self, Action, Request},
    scope::{self, Gap},
    trace,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

#[derive(Serialize, Deserialize, Default)]
struct State {
    active: bool,
    pending: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    prompted: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    gaps: std::collections::BTreeSet<String>,
}

fn string<'a>(event: &'a Value, key: &str) -> &'a str {
    event[key].as_str().unwrap_or_default()
}

// The host echoes its question in a reply. Only the user's selection is new intent.
fn selected_answers(prompt: &str) -> Option<String> {
    let body = prompt
        .trim()
        .strip_prefix("<send_user_message_question_reply>")?
        .strip_suffix("</send_user_message_question_reply>")?;
    let rows: Vec<Value> = serde_json::from_str(body).ok()?;
    if rows.is_empty() {
        return None;
    }
    rows.iter()
        .map(|r| r["answer"].as_str())
        .collect::<Option<Vec<_>>>()
        .map(|answers| answers.join("\n"))
}

fn route(
    event: &Value,
    kind: &str,
    draft: &str,
    answering: bool,
) -> Result<(Value, Option<String>)> {
    let home = scope::home()?;
    let file = home.join("scopes.json");
    let id = string(event, "session_id");
    let cwd = string(event, "cwd");
    if id.is_empty() || cwd.is_empty() || !file.is_file() {
        return Ok((json!({}), None));
    }
    let Some(scope) = scope::resolve(&home, Path::new(cwd))? else {
        return Ok((json!({}), None));
    };
    let key = trace::digest(&serde_json::to_vec(&(
        &scope.root,
        id,
        event["agent_id"].as_str(),
    ))?);
    let dir = home.join("sessions");
    let path = dir.join(key);
    // Serialize concurrent tool callbacks across the read-modify-rename boundary.
    let _lock = if !scope.gaps.is_empty() || !scope.freshness.is_empty() {
        let lock = fs::File::create(home.join("sessions.lock"))?;
        lock.lock()?;
        Some(lock)
    } else {
        None
    };
    let mut state: State = if path.is_file() {
        trace::load(&path)?
    } else {
        State::default()
    };
    let mut inject = false;
    let mut notices = Vec::new();
    let rules = scope
        .gaps
        .iter()
        .map(|g| Ok((g.key()?, g)))
        .collect::<Result<Vec<_>>>()?;
    state.gaps.retain(|k| rules.iter().any(|(key, _)| key == k));
    match kind {
        "UserPromptSubmit" => {
            let prompt = string(event, "prompt");
            for rule in &scope.freshness {
                if rule.on_prompt(&home, prompt)? {
                    notices.push(rule.recheck());
                }
            }
            if answering && !scope.relevant(prompt) {
                // Keep the original gaps for Stop without reissuing unrelated instructions.
                return Ok((
                    if notices.is_empty() {
                        json!({})
                    } else {
                        json!({"hookSpecificOutput":{"hookEventName":kind,"additionalContext":notices.join("\n")}})
                    },
                    None,
                ));
            }
            let follow = scope.continues(prompt, state.active);
            if !follow {
                state.gaps.clear();
            } else {
                notices.extend(
                    rules
                        .iter()
                        .filter(|(k, _)| state.gaps.contains(k))
                        .map(|(_, g)| g.guidance.clone()),
                );
            }
            let requested = scope.relevant(prompt);
            state.prompted = requested || (state.prompted && follow);
            state.active = requested || (state.active && follow);
            state.pending = false;
            inject = state.prompted;
        }
        "PostCompact" => {
            // Keep gaps for claim checks. A compact event supplies no new evidence.
            state.pending = state.prompted;
        }
        "PostToolUse" => {
            let observation = crate::observation::Observation::new(
                string(event, "tool_name"),
                &event["tool_input"],
                &event["tool_response"],
            );
            let activated = !state.active && scope.relevant(&observation.input);
            if activated {
                state.active = true;
                // A tool can touch a related service without changing the user's task.
                inject = scope.relevant(string(&event["tool_input"], "path"))
                    || scope.relevant(string(&event["tool_input"], "file_path"));
            }
            for (key, g) in &rules {
                let observed = !state.gaps.contains(key)
                    && crate::learning::observed(&home, &scope, key, g, &observation)?;
                if observed {
                    state.gaps.insert(key.clone());
                    notices.push(g.guidance.clone());
                }
            }
            if !state.pending && notices.is_empty() && !activated {
                return Ok((json!({}), None));
            }
            inject |= state.pending && state.prompted;
            state.pending = false;
        }
        "Stop" => {
            let mut reasons = Vec::new();
            let text = draft.to_lowercase();
            let claims = scope.claims(&text);
            for rule in &scope.freshness {
                if rule.needs_review(&home, &claims)? {
                    reasons.push(rule.recheck());
                }
            }
            for (key, g) in &rules {
                if !state.gaps.contains(key) {
                    continue;
                }
                let pattern = Gap::pattern(&g.claim)?;
                if claims.iter().any(|c| pattern.is_match(c)) {
                    reasons.push(format!(
                        "Narrow the claim to observed evidence. {}",
                        g.guidance
                    ));
                }
            }
            if state.active || scope.relevant(draft) {
                let missing = scope.missing(&claims);
                if !missing.is_empty() {
                    reasons.push(format!("The whole-flow claim omits {}. {} Reconcile with existing evidence. Narrow the claim if checks are missing. Do not start a qualification run from this hook.",missing.join(", "),scope.context));
                }
            }
            return Ok((json!({}), (!reasons.is_empty()).then(|| reasons.join("\n"))));
        }
        _ => return Ok((json!({}), None)),
    }
    if state.active || !state.gaps.is_empty() || path.exists() {
        fs::create_dir_all(&dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&serde_json::to_vec(&state)?)?;
        tmp.persist(path)?;
    }
    if inject {
        notices.insert(0, scope.context.clone());
    }
    let reply = if !notices.is_empty() {
        json!({"hookSpecificOutput":{"hookEventName":kind,"additionalContext":notices.join("\n")}})
    } else {
        json!({})
    };
    Ok((reply, None))
}

pub fn handle(mut event: Value) -> Result<Value> {
    let mut answering = false;
    if event["hook_event_name"] == "UserPromptSubmit"
        && let Some(answer) = selected_answers(string(&event, "prompt"))
    {
        event["prompt"] = json!(answer);
        answering = true;
    }
    let kind = string(&event, "hook_event_name");
    if kind == "SessionStart" {
        return Ok(match crate::focus::event(&event, kind)? {
            Some(message) => {
                json!({"hookSpecificOutput":{"hookEventName":kind,"additionalContext":message}})
            }
            None => json!({}),
        });
    }
    if kind == "PreToolUse" {
        let tool = string(&event, "tool_name");
        let cwd = string(&event, "cwd");
        let input = &event["tool_input"];
        let check = if tool.is_empty() || cwd.is_empty() || input.is_null() {
            Err(anyhow::anyhow!("Missing action context"))
        } else {
            crate::action_guard::check_event(Path::new(cwd), tool, input, Some(&event)).and_then(
                |()| {
                    if let Some(reason) = crate::practice::event(&event, kind)? {
                        anyhow::bail!("{reason}")
                    }
                    Ok(())
                },
            )
        };
        return Ok(match check {
            Ok(()) => json!({}),
            Err(reason) => json!({"hookSpecificOutput":{"hookEventName":"PreToolUse",
                "permissionDecision":"deny","permissionDecisionReason":reason.to_string()}}),
        });
    }
    let draft = string(&event, "last_assistant_message");
    let (mut reply, scope) = route(&event, kind, draft, answering)?;
    let practice = crate::practice::event(&event, kind)?;
    let discover = matches!(kind, "UserPromptSubmit" | "PostCompact")
        || kind == "PostToolUse"
            && matches!(string(&event, "tool_name"), "apply_patch" | "ApplyPatch");
    let cwd = Path::new(string(&event, "cwd"));
    let valid = cwd.is_absolute() && !string(&event, "session_id").is_empty();
    let rejected = valid && crate::promotion::codex_rejection(&event, kind)?;
    let closing = kind == "Stop" && crate::practice::closing(draft);
    let cleanup = if valid && (kind != "Stop" || closing) {
        crate::cleanup::event(&event, kind)?
    } else {
        None
    };
    let delivery = if valid && (kind != "Stop" || closing) {
        crate::delivery::event(&event, kind)?
    } else {
        None
    };
    let focus = if valid && !answering {
        crate::focus::event(&event, kind).unwrap_or_else(|_| {
            eprintln!("Focus state unavailable");
            None
        })
    } else {
        None
    };
    let automatic = (valid && (discover || closing))
        .then(|| crate::automatic::notice(cwd, &event, closing))
        .flatten();
    let candidates = if discover && valid {
        crate::discovery::notice(
            cwd,
            string(&event, "session_id"),
            event["agent_id"].as_str(),
        )
    } else {
        None
    };
    if kind != "Stop"
        && (practice.is_some()
            || focus.is_some()
            || candidates.is_some()
            || automatic.is_some()
            || cleanup.is_some()
            || delivery.is_some())
    {
        let previous = reply["hookSpecificOutput"]["additionalContext"].as_str();
        let context = [
            previous,
            focus.as_deref(),
            practice.as_deref(),
            automatic.as_deref(),
            cleanup.as_deref(),
            delivery.as_deref(),
            candidates.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
        reply = if kind == "PostCompact" {
            json!({"systemMessage":context})
        } else {
            json!({"hookSpecificOutput":{"hookEventName":kind,"additionalContext":context}})
        };
    }
    if kind != "Stop" || draft.trim().is_empty() {
        return Ok(reply);
    }
    let decision = review::decide(
        Request {
            schema: "keiko.review.v1".into(),
            draft: draft.into(),
            previous: None,
            history: Vec::new(),
        },
        None,
        rejected,
    )?;
    let mut reasons: Vec<String> = practice
        .into_iter()
        .chain(automatic)
        .chain(cleanup)
        .chain(delivery)
        .collect();
    if let Some(reason) = scope {
        reasons.push(reason);
    }
    if valid {
        reasons.extend(crate::scope::report_findings(cwd, None, draft)?);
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
