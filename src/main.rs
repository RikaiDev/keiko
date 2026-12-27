mod runtime;
mod session;
mod trace;

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Action,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Action {
    /// Start a loopback server and verify every case in order.
    #[command(alias = "http-check")]
    HttpRuntime(runtime::Options),
    /// Verify a failed run and its linked correction without starting a server.
    VerifyFix {
        before: PathBuf,
        after: PathBuf,
        #[arg(long)]
        save_rule: Option<String>,
    },
    /// Run a deterministic coding task in an isolated Git repository.
    SelfCheck {
        #[arg(long)]
        run_dir: Option<PathBuf>,
    },
    /// Serve the local example endpoint on the port assigned by Keiko.
    DemoServer {
        #[arg(long)]
        healthy: bool,
    },
}

fn run(action: Action) -> Result<Value> {
    match action {
        Action::HttpRuntime(opts) => runtime::run(opts),
        Action::VerifyFix {
            before,
            after,
            save_rule,
        } => {
            let old = trace::read(&before)?;
            let new = trace::read(&after)?;
            ensure!(
                !old.passed() && new.passed(),
                "Expected a failed run followed by a passing run"
            );
            ensure!(
                new.source.as_ref() == Some(&old.hash) && new.cases == old.cases,
                "The correction must reference the original trace and repeat every case"
            );
            if let Some(name) = save_rule {
                ensure!(
                    !name.is_empty()
                        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                    "Use letters, digits or hyphens for the rule name"
                );
                let dir = PathBuf::from(".keiko/rules");
                ensure!(
                    !dir.is_symlink() && !PathBuf::from(".keiko").is_symlink(),
                    "Keep rules inside the workspace"
                );
                std::fs::create_dir_all(&dir)?;
                let file = std::fs::File::create_new(dir.join(format!("{name}.json")))?;
                let cases = old
                    .cases
                    .into_iter()
                    .zip(old.observed)
                    .filter_map(|(c, s)| (c.status != s).then_some(c))
                    .collect();
                serde_json::to_writer_pretty(file, &trace::Contract { cases })?;
            }
            Ok(
                json!({"state":"completed","cases":new.cases.len(),"source":old.hash,"verified":new.hash}),
            )
        }
        Action::SelfCheck { run_dir } => session::check(run_dir),
        Action::DemoServer { healthy } => runtime::serve(healthy),
    }
}

fn main() -> ExitCode {
    let args = Cli::parse();
    let result =
        run(args.command).unwrap_or_else(|e| json!({"state":"blocked","reason":format!("{e:#}")}));
    if args.json {
        println!("{result}");
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&result).expect("JSON value")
        );
    }
    ExitCode::from(match result["state"].as_str() {
        Some("completed") => 0,
        Some("failed") => 1,
        _ => 2,
    })
}
