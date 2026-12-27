use crate::{
    correction::{self, Repair, Step},
    rules::{self, Rules},
    tools, trace,
};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, BufRead, Read, Write},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Args, Serialize)]
pub struct Options {
    #[command(flatten)]
    pub evidence: crate::report::Evidence,
    #[arg(long)]
    pub task: String,
    #[arg(long)]
    pub expect_policy: String,
    #[arg(long)]
    pub trace_dir: PathBuf,
    #[arg(long,default_value_t=12,value_parser=clap::value_parser!(u32).range(1..=100))]
    pub max_turns: u32,
    #[arg(long,default_value_t=12,value_parser=clap::value_parser!(u32).range(1..=100))]
    pub max_calls: u32,
    #[arg(long,default_value_t=60,value_parser=clap::value_parser!(u64).range(1..=3600))]
    pub seconds: u64,
    /// Exact approved verification command. Put this option last.
    #[arg(long,required=true,num_args=1..,allow_hyphen_values=true)]
    pub verify: Vec<String>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Proposal {
    Tool { request: Value },
    Report { text: String },
    Revise { summary: Value },
    Finish {},
}

pub fn stdio(options: Options) -> Result<Value> {
    let (tx, rx) = mpsc::sync_channel(0);
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        loop {
            let mut line = Vec::new();
            let Ok(1..) = (&mut input).take(1_048_577).read_until(b'\n', &mut line) else {
                break;
            };
            if line.len() > 1_048_576 || tx.send(line).is_err() {
                break;
            }
        }
    });
    run(
        &std::env::current_dir()?,
        options,
        |context, remaining| {
            writeln!(io::stdout(), "{context}")?;
            io::stdout().flush()?;
            let line = rx.recv_timeout(remaining).map_err(|err| match err {
                mpsc::RecvTimeoutError::Timeout => anyhow::anyhow!("Provider deadline exceeded"),
                _ => anyhow::anyhow!("Provider disconnected or exceeded 1 MiB"),
            })?;
            serde_json::from_slice(&line).map_err(|_| anyhow::anyhow!("Invalid provider proposal"))
        },
        || Ok(()),
    )
}

fn snapshot(root: &Path) -> Result<String> {
    let mut pending = vec![root.to_owned()];
    let mut entries = Vec::new();
    while let Some(dir) = pending.pop() {
        for item in dir.read_dir()? {
            let item = item?;
            let path = item.path();
            if dir == root && item.file_name() == ".git" {
                continue;
            }
            let kind = item.file_type()?;
            let content = if kind.is_dir() {
                pending.push(path.clone());
                "directory".to_string()
            } else if kind.is_symlink() {
                format!(
                    "link:{}",
                    trace::digest(path.read_link()?.as_os_str().as_encoded_bytes())
                )
            } else {
                ensure!(kind.is_file(), "Unsupported workspace entry");
                rules::hash(&path)?
            };
            entries.push((
                path.strip_prefix(root)?.to_owned(),
                item.metadata()?.permissions().mode(),
                content,
            ));
        }
    }
    entries.sort();
    Ok(trace::digest(&serde_json::to_vec(&entries)?))
}

fn project(mut result: Value) -> Value {
    for field in ["output", "content", "reason"] {
        if let Some(text) = result.get(field).and_then(Value::as_str)
            && text.len() > 4096
        {
            result[field] = json!(&text[..text.floor_char_boundary(4096)]);
            result["truncated"] = json!(true);
        }
    }
    result
}

pub fn run(
    root: &Path,
    opts: Options,
    mut propose: impl FnMut(&Value, Duration) -> Result<Proposal>,
    mut prepare: impl FnMut() -> Result<()>,
) -> Result<Value> {
    ensure!(
        !opts.task.trim().is_empty() && opts.task.len() <= 4096,
        "Supply a task up to 4096 bytes"
    );
    let parent = opts
        .trace_dir
        .parent()
        .context("Choose a trace directory")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    ensure!(
        !parent.canonicalize()?.starts_with(root),
        "Keep traces outside the workspace"
    );
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&opts.trace_dir)
        .context("Choose a fresh trace directory")?;
    let end = Instant::now() + Duration::from_secs(opts.seconds);
    let mut turns = 0;
    let mut calls = 0;
    let mut events = Vec::new();
    let mut evidence = Vec::new();
    let mut initial = None;
    let path = opts.trace_dir.join("session.json");
    let mut training = None;
    let mut repair = Repair::default();
    let assess = || correction::assess(root, parent, &opts.evidence);
    let outcome = (|| -> Result<Value> {
        let policy = Rules::load(root)?;
        policy.reviewed_digest(Some(&opts.expect_policy))?;
        policy.enforce(root, None)?;
        policy.allow_command(&opts.verify)?;
        training = assess()?;
        initial = Some(snapshot(root)?);
        let mut observation = Value::Null;
        while turns < opts.max_turns {
            ensure!(calls < opts.max_calls, "Tool budget exhausted");
            turns += 1;
            let context = json!({"event":"turn","turn":turns,"task":opts.task,"observation":observation,"calls_left":opts.max_calls-calls});
            let remaining = end
                .checked_duration_since(Instant::now())
                .context("Session deadline exceeded")?;
            let proposal = propose(&context, remaining)?;
            ensure!(Instant::now() < end, "Session deadline exceeded");
            let (request, verification) = match repair.route(proposal, training.as_ref())? {
                Step::Tool(request) => (request, None),
                Step::Retry(feedback) => {
                    events.push(json!({"turn":turns,"action":"request_revision","findings":feedback["findings"]}));
                    observation = feedback;
                    continue;
                }
                Step::Stop(result) => {
                    ensure!(assess()? == training, "Training evidence changed");
                    return Ok(result);
                }
                Step::Verify => {
                    let before = snapshot(root)?;
                    prepare()?;
                    (
                        json!({"tool":"run_command","argv":opts.verify}),
                        Some(before),
                    )
                }
            };
            calls += 1;
            let name = format!("call-{calls:03}.jsonl");
            let log = opts.trace_dir.join(&name);
            let result = tools::dispatch_until(
                root,
                &opts.expect_policy,
                &log,
                request.to_string().as_bytes(),
                Some(end),
            )?;
            let hash = rules::hash(&log)?;
            evidence.push((log, hash.clone()));
            let action = if verification.is_some() {
                "verify"
            } else {
                "tool"
            };
            events.push(json!({"turn":turns,"action":action,"trace":name,"digest":hash,"state":result["state"]}));
            ensure!(Instant::now() < end, "Session deadline exceeded");
            if result["state"] == "blocked" {
                return Ok(result);
            }
            if let Some(before) = verification {
                ensure!(
                    snapshot(root)? == before,
                    "Workspace changed during verification"
                );
                if result["state"] == "executed" && result["exit_code"] == 0 {
                    ensure!(assess()? == training, "Training evidence changed");
                    for (file, expected) in &evidence {
                        ensure!(rules::hash(file)? == *expected, "Tool trace changed");
                    }
                    ensure!(snapshot(root)? == before, "Verification is stale");
                    ensure!(Instant::now() < end, "Session deadline exceeded");
                    let mut completed =
                        json!({"state":"completed","verified":true,"final_digest":before});
                    if let Some(ref assessment) = training {
                        completed["training"] = assessment.clone();
                        if repair.accepted() {
                            completed["report_corrected"] = json!(true);
                        }
                    }
                    return Ok(completed);
                }
            }
            observation = json!({"action":action,"result":project(result)});
        }
        bail!("Turn budget exhausted")
    })();
    let mut result = outcome.unwrap_or_else(|e| {
        let mut result = if repair.pending() {
            repair.fallback(training.as_ref())
        } else {
            json!({"state":"failed"})
        };
        result["reason"] = json!(format!("{e:#}"));
        result
    });
    if result["state"] != "completed" {
        result["verified"] = json!(false);
    }
    result["turns"] = json!(turns);
    result["calls"] = json!(calls);
    result["trace"] = json!(path);
    result["initial_digest"] = json!(initial);
    let record = json!({"options":opts,"events":events,"result":result});
    serde_json::to_writer(File::create_new(&path)?, &record)?;
    ensure!(
        trace::load::<Value>(&path)? == record,
        "Session trace readback failed"
    );
    Ok(result)
}
