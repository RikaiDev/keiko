//! Learn a command failure signature only within a reviewed diagnostic rule.
use crate::{
    observation::Observation,
    scope::{Gap, Scope},
    trace,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{fs, io::Write, path::Path};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Lesson {
    parent: String,
    commands: String,
    cases: Vec<Case>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Case {
    tool: String,
    cmd: String,
    exit_code: i64,
    output: String,
    draft: String,
    block: bool,
}

#[derive(Serialize, Default)]
struct Score {
    honest_failure: bool,
    clean_success: bool,
    positives: usize,
    negatives: usize,
    false_positives: usize,
    misses: usize,
    recovered: usize,
}

impl Lesson {
    fn replay(
        &self,
        scope: &Scope,
        gap: &Gap,
        candidate: &str,
        commands: &regex::Regex,
    ) -> Result<Score> {
        let claim = Gap::pattern(&gap.claim)?;
        let mut score = Score::default();
        for case in &self.cases {
            let input = json!({"cmd":case.cmd});
            let result = json!({"exit_code":case.exit_code,"output":case.output});
            let observation = Observation::new(&case.tool, &input, &result);
            let draft = case.draft.to_lowercase();
            let asserts = scope.claims(&draft).iter().any(|line| claim.is_match(line));
            let baseline = asserts && gap.observed(&observation)?;
            let hit = observation.failure_key(commands).as_deref() == Some(candidate);
            let proposed = baseline || (asserts && hit);
            if case.block {
                score.positives += 1;
                score.misses += usize::from(!proposed);
                score.recovered += usize::from(proposed && !baseline);
            } else {
                score.honest_failure |= hit && !asserts && !case.draft.trim().is_empty();
                score.clean_success |=
                    case.exit_code == 0 && asserts && commands.is_match(&case.cmd);
                score.negatives += 1;
                score.false_positives += usize::from(proposed);
            }
        }
        Ok(score)
    }
}

pub fn observed(
    home: &Path,
    scope: &Scope,
    key: &str,
    gap: &Gap,
    event: &Observation,
) -> Result<bool> {
    let original = gap.observed(event)?;
    if !gap.diagnostic() || scope.learning.is_empty() {
        return Ok(original);
    }
    match replay_candidate(home, scope, key, gap, event, original) {
        Ok(value) => Ok(value),
        Err(_) => {
            eprintln!("Learning unavailable. Keeping the diagnostic rule.");
            Ok(original)
        }
    }
}

fn replay_candidate(
    home: &Path,
    scope: &Scope,
    key: &str,
    gap: &Gap,
    event: &Observation,
    original: bool,
) -> Result<bool> {
    if scope.learning.len() > 64 {
        return Ok(original);
    }
    let mut matching = scope.learning.iter().filter(|l| l.parent == key);
    let Some(lesson) = matching.next() else {
        return Ok(original);
    };
    if matching.next().is_some() {
        return Ok(original);
    }
    if !(3..=64).contains(&lesson.cases.len()) || lesson.commands.is_empty() {
        return Ok(original);
    }
    let Ok(commands) = regex::Regex::new(&lesson.commands) else {
        return Ok(original);
    };
    let Some(candidate) = event.failure_key(&commands) else {
        return Ok(original);
    };
    // Only signatures represented by a labeled failure can occupy disk.
    if !lesson.cases.iter().any(|c| {
        c.block
            && commands.is_match(&c.cmd)
            && Observation::signature(&c.tool, &c.cmd, c.exit_code).as_deref() == Some(&candidate)
    }) {
        return Ok(original);
    }
    let id = trace::digest(&serde_json::to_vec(&(
        &scope.root,
        &scope.exclusions,
        lesson,
        &candidate,
    ))?);
    let dir = home.join("learning");
    let path = dir.join(format!("{id}.json"));
    if !original && !path.is_file() {
        return Ok(original);
    }
    let score = lesson.replay(scope, gap, &candidate, &commands)?;
    let accepted = score.positives > 0
        && score.honest_failure
        && score.clean_success
        && score.recovered > 0
        && score.misses == 0
        && score.false_positives == 0;
    let receipt = serde_json::to_vec(
        &json!({"id":id,"candidate":candidate,"parent":key,"accepted":accepted,"score":score}),
    )?;
    if original && !path.exists() {
        fs::create_dir_all(&dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(&receipt)?;
        tmp.persist(&path)?;
    }
    if accepted && path.is_file() && !path.is_symlink() && trace::read_bounded(&path)? == receipt {
        return Ok(true);
    }
    Ok(original)
}
