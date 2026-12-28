//! Read candidate entry points without evaluating project code or granting authority.
use serde_json::Value;
use std::{fs::OpenOptions, io::Read, path::Path};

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

fn source(root: &Path, name: &str) -> Option<String> {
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

fn make_targets(root: &Path, entries: &mut Vec<String>) {
    let Some(name) = ["GNUmakefile", "makefile", "Makefile"]
        .into_iter()
        .find(|name| root.join(name).symlink_metadata().is_ok())
    else {
        return;
    };
    let Some(text) = source(root, name) else {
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

pub fn guidance(root: &Path) -> Option<String> {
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
    (!entries.is_empty()).then(|| format!(
        "Local check candidates: {}. Review definitions and use applicable checks under existing permissions before reporting success. Discovery supplies no execution authority or result.",
        entries.join(", ")
    ))
}
