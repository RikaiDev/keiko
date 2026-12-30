//! Read candidate entry points without evaluating project code or granting authority.
use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path,
};

// Cache only the last suggestion, never a check result or an admission decision.
pub fn notice(root: &Path, session: &str, agent: Option<&str>) -> Option<String> {
    let hint = guidance(root);
    // Failure to memoize an optional suggestion must not suppress other checks.
    if changed(root, session, agent, hint.as_deref()).unwrap_or(true) {
        hint
    } else {
        None
    }
}

fn changed(
    root: &Path,
    session: &str,
    agent: Option<&str>,
    hint: Option<&str>,
) -> anyhow::Result<bool> {
    let dir = crate::scope::home()?.join("discovery");
    let key = crate::trace::digest(&serde_json::to_vec(&(
        root.canonicalize()?,
        session,
        agent,
    ))?);
    let path = dir.join(key);
    if hint.is_none() && !path.try_exists()? {
        return Ok(false);
    }
    fs::create_dir_all(&dir)?;
    let lock = fs::File::create(dir.join("update.lock"))?;
    lock.lock()?;
    let Some(message) = hint else {
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
        return Ok(false);
    };
    let digest = crate::trace::digest(message.as_bytes());
    if fs::read_to_string(&path).is_ok_and(|last| last == digest) {
        return Ok(false);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(digest.as_bytes())?;
    tmp.persist(path)?;
    Ok(true)
}

pub const CHECKS: &[&str] = &[
    "quality",
    "verify",
    "check",
    "lint",
    "test",
    "validate",
    "audit",
    "clippy",
    "gate",
    "content-check",
    "typecheck",
];

pub(crate) fn source(root: &Path, name: &str) -> Option<String> {
    let path = root.join(name);
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    const LIMIT: u64 = 256 * 1024;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= LIMIT).then_some(text)
}

pub(crate) fn makefile(root: &Path) -> Option<String> {
    let name = ["GNUmakefile", "makefile", "Makefile"]
        .into_iter()
        .find(|name| root.join(name).symlink_metadata().is_ok())?;
    source(root, name)
}

fn make_targets(root: &Path, entries: &mut Vec<String>) {
    let Some(text) = makefile(root) else {
        return;
    };
    for line in text.lines().filter(|line| !line.starts_with('\t')) {
        let Some((target, rest)) = line.split_once(':') else {
            continue;
        };
        let name = target.trim();
        if CHECKS.contains(&name) && !rest.trim_start_matches(':').trim_start().starts_with('=') {
            let label = format!("make {name}");
            if !entries.contains(&label) {
                entries.push(label);
            }
        }
    }
}

pub(crate) fn entries(root: &Path) -> Vec<String> {
    let mut entries = Vec::new();
    make_targets(root, &mut entries);
    if let Some(pkg) =
        source(root, "package.json").and_then(|s| serde_json::from_str::<Value>(&s).ok())
    {
        for key in CHECKS {
            if pkg["scripts"][*key]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty())
            {
                entries.push(format!("package.json script {key}"));
            }
        }
    }
    if source(root, "ruff.toml").is_some()
        || source(root, ".ruff.toml").is_some()
        || source(root, "pyproject.toml").is_some_and(|s| {
            s.lines().any(|line| {
                let section = line.split('#').next().unwrap_or("").trim();
                section == "[tool.ruff]"
                    || section.starts_with("[tool.ruff.") && section.ends_with(']')
            })
        })
    {
        entries.push("ruff check --output-format=sarif".into());
    }
    entries
}

fn guidance(root: &Path) -> Option<String> {
    let entries = entries(root);
    (!entries.is_empty()).then(|| format!(
        "Local check candidates: {}. Review definitions and use applicable checks under existing permissions before reporting success. Discovery supplies no execution authority or result.",
        entries.join(", ")
    ))
}
