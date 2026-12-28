//! Derive obligations from observed checks, independently of operator profiles.
use crate::{scope, trace};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io::Write, path::Path};

pub const FIX: &str = "Resolve the outstanding check and rerun it on the current work. A prior issue still needs a fix. If authority or access prevents a fix, report the specific blocker and keep the check open. Do not hide the finding or broaden permissions.";

#[derive(Serialize, Deserialize)]
struct Record {
    owner: String,
    open: bool,
    counted: bool,
    target: Option<String>,
    revision: Option<String>,
}

type Ledger = BTreeMap<String, Record>;

fn release(cmd: &str) -> bool {
    let mut args = cmd.split_whitespace().peekable();
    if args.peek() == Some(&"rtk") {
        args.next();
    }
    matches!(
        (args.next(), args.next()),
        (Some("git"), Some("commit" | "push"))
    )
}

fn revision(path: &Path) -> Option<String> {
    use std::io::Read;
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (!data.is_empty() && data.len() <= 16 * 1024 * 1024).then(|| trace::digest(&data))
}

fn identity(path: &Path) -> String {
    trace::digest(path.as_os_str().as_encoded_bytes())
}

fn apply(
    ledger: &mut Ledger,
    root: &Path,
    owner: &str,
    cmd: &str,
    outcome: crate::observation::Check<'_>,
) -> Result<Option<String>> {
    let crate::observation::Check {
        failed,
        count,
        channel,
    } = outcome;
    let file = root.join(cmd.split_whitespace().next_back().unwrap_or(""));
    let target = file
        .canonicalize()
        .ok()
        .filter(|p| p.starts_with(root) && p.is_file() && p == &file);
    // Keep open checks session-local. Reuse only recovered artifact checks.
    let pending = trace::digest(&serde_json::to_vec(&(owner, channel, cmd))?);
    let settled = trace::digest(&serde_json::to_vec(&(channel, cmd))?);
    let prior = ledger.get(&pending).or_else(|| ledger.get(&settled));
    if !failed && prior.is_none_or(|r| r.counted && count.is_none()) {
        return Ok(None);
    }
    let key = if failed { &pending } else { &settled };
    ensure!(
        ledger.len() < 128 || ledger.contains_key(key) || !failed && ledger.contains_key(&pending),
        "Check history is full. Review the open checks."
    );
    let digest = target.as_deref().and_then(revision);
    let counted = count.is_some_and(|n| n > 0) || prior.is_some_and(|r| r.counted);
    let stale = prior.is_some_and(|r| {
        r.target.is_some() && (digest.is_none() || target.as_deref().map(identity) != r.target)
    });
    if stale && !failed {
        return Ok(None);
    }
    let target = target
        .as_deref()
        .map(identity)
        .or_else(|| prior.and_then(|r| r.target.clone()));
    if !failed {
        ledger.remove(&pending);
        if target.is_none() {
            return Ok(None);
        }
    }
    ledger.insert(
        key.clone(),
        Record {
            owner: owner.into(),
            open: failed,
            counted,
            target,
            revision: digest,
        },
    );
    Ok(failed.then(|| format!("Check {} remains open. {FIX}", &key[..12])))
}

pub fn event(event: &Value, kind: &str) -> Result<Option<String>> {
    let field = |k: &str| event[k].as_str().unwrap_or_default();
    let input = &event["tool_input"];
    let cmd = input["cmd"]
        .as_str()
        .or_else(|| input["command"].as_str())
        .unwrap_or("");
    if field("session_id").is_empty()
        || field("cwd").is_empty()
        || (kind == "PreToolUse" && !release(cmd))
    {
        return Ok(None);
    }
    if !matches!(
        kind,
        "PreToolUse" | "PostToolUse" | "UserPromptSubmit" | "PostCompact" | "Stop"
    ) {
        return Ok(None);
    }
    let root = Path::new(field("cwd")).canonicalize()?;
    if input["workdir"]
        .as_str()
        .is_some_and(|p| root.join(p).canonicalize().ok().as_ref() != Some(&root))
    {
        return Ok(None);
    }
    let directory = scope::home()?.join("practice");
    let path = directory.join(identity(&root));
    if !path.exists() && kind != "PostToolUse" {
        return Ok(None);
    }
    let owner = trace::digest(&serde_json::to_vec(&(
        field("session_id"),
        field("agent_id"),
    ))?);
    if kind == "PostToolUse" {
        let Some(outcome) =
            crate::observation::Check::read(field("tool_name"), cmd, &event["tool_response"])
        else {
            return Ok(None);
        };
        fs::create_dir_all(&directory)?;
        let lock = fs::File::create(directory.join("update.lock"))?;
        lock.lock()?;
        let mut ledger = if path.try_exists()? {
            trace::load(&path)?
        } else {
            Ledger::new()
        };
        let before = serde_json::to_vec(&ledger)?;
        let notice = apply(&mut ledger, &root, &owner, cmd, outcome)?;
        let after = serde_json::to_vec(&ledger)?;
        if before != after {
            let mut tmp = tempfile::NamedTempFile::new_in(directory)?;
            tmp.write_all(&after)?;
            tmp.persist(path)?;
        }
        return Ok(notice);
    }
    let ledger: Ledger = trace::load(&path)?;
    let open = ledger
        .values()
        .filter(|r| r.open && r.owner == owner && (kind != "PreToolUse" || r.counted))
        .count();
    let closing = closing(field("last_assistant_message"));
    if kind == "Stop" && closing || kind == "UserPromptSubmit" {
        for link in field(if kind == "Stop" {
            "last_assistant_message"
        } else {
            "prompt"
        })
        .split("file://")
        .skip(1)
        .take(8)
        {
            let file = Path::new(link.split([')', ']', '\n']).next().unwrap_or(""));
            let id = identity(file);
            if !file.starts_with(&root) || file.canonicalize().is_ok_and(|p| p != file) {
                continue;
            }
            let current = std::cell::OnceCell::new();
            for r in ledger
                .values()
                .filter(|r| (!r.open || r.owner == owner) && r.target.as_ref() == Some(&id))
            {
                if r.open
                    || r.revision.is_none()
                    || current.get_or_init(|| revision(file)) != &r.revision
                {
                    return Ok(Some(format!(
                        "The linked file lacks a current result for a previously failed check. {FIX}"
                    )));
                }
            }
        }
    }
    Ok((open > 0
        && (matches!(kind, "UserPromptSubmit" | "PreToolUse" | "PostCompact")
            || kind == "Stop" && closing))
        .then(|| format!("{open} unresolved check(s). {FIX}")))
}

pub fn closing(draft: &str) -> bool {
    let draft = draft.to_lowercase();
    draft.split(['。', '.', '!', '！', '\n']).any(|part| {
        ![
            "not all",
            "並未",
            "尚未",
            "沒有",
            "未全部",
            "未全數",
            "無法確認",
        ]
        .iter()
        .any(|s| part.contains(s))
            && [
                "all passed",
                "all checks passed",
                "ready to ship",
                "全部通過",
                "全數通過",
                "均通過",
                "驗收通過",
                "全部完成",
            ]
            .iter()
            .any(|t| part.contains(t))
    })
}
