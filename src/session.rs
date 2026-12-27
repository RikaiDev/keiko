use crate::trace::{digest, load};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
};

const BROKEN: &str = "fn add(a:i32,b:i32)->i32{a-b}\n";
const TEST: &str = "mod arithmetic; #[test] fn sum(){assert_eq!(arithmetic::add(3,2),5)}";

fn verify(root: &Path) -> Result<bool> {
    let output = Command::new("rustc")
        .current_dir(root)
        .args(["--test", "check.rs", "-o", "check"])
        .output()?;
    ensure!(
        output.status.success(),
        "Fixture compilation failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(Command::new(root.join("check"))
        .current_dir(root)
        .output()?
        .status
        .success())
}

fn snapshot(root: &Path) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        fs::read(root.join("arithmetic.rs"))?,
        fs::read(root.join("check.rs"))?,
    ))?))
}

pub fn check(dir: Option<PathBuf>) -> Result<Value> {
    let root = match dir {
        Some(p) => {
            fs::create_dir_all(&p)?;
            ensure!(p.read_dir()?.next().is_none(), "Choose an empty --run-dir");
            p.canonicalize()?
        }
        None => tempfile::Builder::new().prefix("keiko-").tempdir()?.keep(),
    };
    let source = root.join("arithmetic.rs");
    let initial = format!("pub {BROKEN}");
    fs::write(&source, &initial)?;
    fs::write(root.join("check.rs"), TEST)?;
    let git = |args: &[&str]| -> Result<String> {
        let result = Command::new("git")
            .current_dir(&root)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .args(args)
            .output()?;
        ensure!(result.status.success(), "Fixture Git operation failed");
        Ok(String::from_utf8(result.stdout)?)
    };
    git(&["init", "-q"])?;
    git(&["add", "arithmetic.rs", "check.rs"])?;
    let before = snapshot(&root)?;
    ensure!(!verify(&root)?, "Expected a failing baseline");
    let current = fs::read_to_string(&source)?;
    ensure!(current == initial, "Fixture changed before correction");
    fs::write(&source, current.replace("a-b", "a+b"))?;
    let diff = git(&["diff", "--", "arithmetic.rs"])?;
    let after = snapshot(&root)?;
    ensure!(
        after != before && verify(&root)? && snapshot(&root)? == after,
        "Final verification failed or stale"
    );
    let trace = root.join("session.json");
    let result = json!({"state":"completed","before":before,"after":after,"diff":diff,"trace":trace,"baseline_passed":false,"verified":true});
    serde_json::to_writer(File::create_new(&trace)?, &result)?;
    ensure!(load::<Value>(&trace)? == result, "Session readback failed");
    Ok(result)
}
