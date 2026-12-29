//! Evidence may veto a tool request. It never grants permission.
use crate::{freshness::Requirement, scope};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

type Fields = BTreeMap<String, String>;

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Guard {
    tools: Vec<String>,
    when: Fields,
    values: BTreeMap<String, Fields>,
}

fn matches(input: &Value, fields: &Fields) -> Result<bool> {
    ensure!(!fields.is_empty(), "Specify action fields");
    for (pointer, pattern) in fields {
        ensure!(
            pointer.starts_with('/') && !pattern.is_empty(),
            "Invalid action field"
        );
        let re = regex::Regex::new(pattern)?;
        let Some(value) = input.pointer(pointer).and_then(Value::as_str) else {
            return Ok(false);
        };
        if !re.is_match(value) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Guard {
    fn check(&self, rule: &Requirement, home: &Path, tool: &str, input: &Value) -> Result<()> {
        if !self.tools.iter().any(|t| t == tool) || !matches(input, &self.when)? {
            return Ok(());
        }
        let mut expected = None;
        for (value, fields) in &self.values {
            if matches(input, fields)? {
                ensure!(
                    expected.is_none(),
                    "Conflicting action values. {}",
                    rule.recheck()
                );
                expected = Some(value);
            }
        }
        ensure!(
            expected.is_some() && rule.current_value(home).ok().as_ref() == expected,
            "Action lacks matching current evidence. {}",
            rule.recheck()
        );
        Ok(())
    }
}

pub fn check(root: &Path, tool: &str, input: &Value) -> Result<()> {
    check_event(root, tool, input, None)
}

pub fn check_event(root: &Path, tool: &str, input: &Value, event: Option<&Value>) -> Result<()> {
    crate::cleanup::check_copy(input)?;
    let home = scope::home()?;
    if !home.join("scopes.json").try_exists()? {
        return Ok(());
    }
    let Some(profile) = scope::resolve(&home, root)? else {
        return Ok(());
    };
    for rule in &profile.freshness {
        for cmd in [input["command"].as_str(), input["cmd"].as_str()]
            .into_iter()
            .flatten()
        {
            rule.check_visual(&home, cmd, event)?;
        }
        if let Some(argv) = input["argv"].as_array() {
            rule.check_visual(
                &home,
                &argv
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
                event,
            )?;
        }
        for action in &rule.actions {
            action.check(rule, &home, tool, input)?;
        }
    }
    Ok(())
}
