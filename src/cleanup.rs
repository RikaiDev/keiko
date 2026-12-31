//! Observe direct temporary allocations. Never remove a path supplied by a tool.
use crate::{scope, trace};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io::Write, os::unix::fs::MetadataExt, path::PathBuf};

type Allocations = BTreeMap<PathBuf, (u64, u64)>;

fn allocation(event: &Value) -> Option<PathBuf> {
    let input = &event["tool_input"];
    let cmd = input["command"]
        .as_str()
        .or_else(|| input["cmd"].as_str())
        .or_else(|| input["CommandLine"].as_str())?;
    if !matches!(
        cmd.trim(),
        "mktemp -d" | "/usr/bin/mktemp -d" | "mktemp" | "/usr/bin/mktemp"
    ) || !matches!(
        event["tool_name"].as_str()?,
        "Bash" | "exec_command" | "shell_command" | "run_command"
    ) {
        return None;
    }
    let response = &event["tool_response"];
    let text = response.as_str().or_else(|| {
        (response["exit_code"] == 0)
            .then(|| response["output"].as_str())
            .flatten()
    })?;
    let file = PathBuf::from(text.trim());
    if !file.is_absolute() || file.is_symlink() || !file.file_name()?.to_str()?.starts_with("tmp.")
    {
        return None;
    }
    let resolved = file.canonicalize().ok()?;
    (resolved.parent()? == std::env::temp_dir().canonicalize().ok()?).then_some(resolved)
}

pub fn event(event: &Value, kind: &str) -> Result<Option<String>> {
    let new = match kind {
        "PostToolUse" => match allocation(event) {
            Some(file) => Some(file),
            None => return Ok(None),
        },
        "UserPromptSubmit" | "PostCompact" | "Stop" => None,
        _ => return Ok(None),
    };
    let dir = scope::home()?.join("scratch");
    let key = trace::digest(&serde_json::to_vec(&(
        &event["session_id"],
        &event["agent_id"],
    ))?);
    let path = dir.join(key);
    if new.is_none() && !path.try_exists()? {
        return Ok(None);
    }
    fs::create_dir_all(&dir)?;
    let lock = fs::File::create(dir.join("update.lock"))?;
    lock.lock()?;
    let mut files: Allocations = if path.try_exists()? {
        trace::load(&path)?
    } else {
        Allocations::new()
    };
    files.retain(|name, id| match name.symlink_metadata() {
        Ok(meta) => (meta.dev(), meta.ino()) == *id,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    });
    if let Some(file) = new {
        let meta = file.symlink_metadata()?;
        ensure!(
            files.len() < 128 || files.contains_key(&file),
            "Review outstanding scratch files"
        );
        files.insert(file, (meta.dev(), meta.ino()));
    }
    if files.is_empty() {
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
        return Ok(None);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    tmp.write_all(&serde_json::to_vec(&files)?)?;
    tmp.persist(path)?;
    Ok(Some(format!(
        "{} temporary allocation(s) remain. Keep deliverables, remove only your own unused intermediates and verify removal. If still in use, report the blocker. Do not retain old binaries.",
        files.len()
    )))
}

pub fn check_copy(input: &Value) -> Result<()> {
    let Some(command) = input["command"].as_str().or_else(|| input["cmd"].as_str()) else {
        return Ok(());
    };
    for part in command.split([';', '&', '|', '\n']) {
        let mut words = part.split_whitespace();
        let Some(program) = words.next() else {
            continue;
        };
        if !matches!(program.rsplit('/').next(), Some("cp" | "ditto" | "install")) {
            continue;
        }
        let Some(destination) = words.next_back() else {
            continue;
        };
        let name = destination
            .trim_matches(['"', '\''])
            .rsplit('/')
            .next()
            .unwrap_or("");
        ensure!(
            !matches!(name, "prior-binary" | "keiko-before")
                && !name.ends_with(".app.bak")
                && !name.ends_with(".app.backup"),
            "Do not retain an old binary. Verify the staged replacement and remove intermediate files."
        );
    }
    Ok(())
}
