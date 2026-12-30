mod action_guard;
mod agent;
mod agy;
mod agy_hook;
mod automatic;
mod cleanup;
mod codex;
mod correction;
mod delivery;
mod discovery;
mod focus;
mod freshness;
mod hook_quality;
mod learning;
mod native_event;
mod observation;
mod practice;
mod promotion;
mod recovery_audit;
mod report;
mod review;
mod rules;
mod runtime;
mod scope;
mod session;
mod telemetry;
mod tools;
mod trace;
mod usage;
mod visual;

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
    /// Inspect a local priority queue in this workspace. No prompt text is retained.
    Focus {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        agent: Option<String>,
    },
    /// Analyze local agent usage and recurring pre-tool denials without exporting prompts.
    Usage {
        #[arg(long, default_value_t=24, value_parser=clap::value_parser!(u32).range(1..=168))]
        hours: u32,
    },
    /// Handle native Codex context and report events.
    CodexHook,
    /// Replay labeled native events offline. Optionally compare pinned provider usage.
    HookQuality(hook_quality::Options),
    #[command(hide = true)]
    WorkspaceProbe,
    /// Recheck a topic through its operator-pinned collector.
    RefreshEvidence { topic: String },
    /// Read one host-neutral keiko.review.v1 request from stdin.
    Review(report::Evidence),
    /// Handle native Antigravity CLI PostInvocation and Stop events.
    AgyHook,
    /// Publish one checked training result through a guarded agy conversation.
    AgyReport(agy::ReportOptions),
    /// Screen a progress report on stdin or recompute pinned training gates.
    AuditReport(report::Audit),
    /// Accept JSON proposals over stdin and independently verify completion.
    Session(agent::Options),
    /// Admit one JSON tool request from standard input under a reviewed policy.
    Tool {
        #[arg(long)]
        expect_policy: String,
        #[arg(long)]
        trace: PathBuf,
    },
    /// Check workspace files against the project's saved rules.
    Check {
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[arg(long)]
        require_rule: Option<String>,
        #[arg(long)]
        expect_policy: Option<String>,
    },
    /// Save a reviewed file digest as a permanent workspace rule.
    Protect {
        path: PathBuf,
        #[arg(long)]
        save_rule: String,
    },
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

fn read_event<T: serde::de::DeserializeOwned>() -> Result<T> {
    use std::io::Read;
    let mut buf = Vec::new();
    std::io::stdin().take(1_048_577).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 1_048_576, "Event exceeds 1 MiB");
    Ok(serde_json::from_slice(&buf)?)
}
fn run(action: Action) -> Result<Value> {
    match action {
        Action::Focus { session, agent } => {
            let id = session
                .or_else(|| std::env::var("CODEX_THREAD_ID").ok())
                .ok_or_else(|| anyhow::anyhow!("Specify --session or set CODEX_THREAD_ID"))?;
            focus::status(&id, agent.as_deref())
        }
        Action::Usage { hours } => {
            let home = std::env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("missing HOME"))?;
            Ok(usage::analyze(std::path::Path::new(&home), hours))
        }
        Action::RefreshEvidence { topic } => freshness::refresh(&topic),
        Action::WorkspaceProbe => {
            let root = std::env::current_dir()?;
            rules::Rules::load(&root)?.probe(&root)
        }
        Action::CodexHook => telemetry::handle(false),
        Action::HookQuality(options) => hook_quality::run(options),
        Action::Review(evidence) => Ok(serde_json::to_value(review::decide(
            read_event()?,
            evidence.evaluate()?.as_ref(),
            false,
        )?)?),
        Action::AgyHook => telemetry::handle(true),
        Action::AgyReport(options) => agy::run(options),
        Action::AuditReport(options) => report::audit(options),
        Action::Session(options) => agent::stdio(options),
        Action::Tool {
            expect_policy,
            trace,
        } => tools::dispatch(
            &std::env::current_dir()?,
            &expect_policy,
            &trace,
            std::io::stdin().lock(),
        ),
        Action::Check {
            cwd,
            require_rule,
            expect_policy,
        } => {
            let root = cwd.canonicalize()?;
            rules::Rules::load(&root)?.check(
                &root,
                require_rule.as_deref(),
                expect_policy.as_deref(),
            )
        }
        Action::Protect { path, save_rule } => {
            rules::protect(&std::env::current_dir()?, path, &save_rule)
        }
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
                let cases = old
                    .cases
                    .into_iter()
                    .zip(old.observed)
                    .filter_map(|(c, s)| (c.status != s).then_some(c))
                    .collect();
                rules::save(&std::env::current_dir()?, &name, &trace::Contract { cases })?;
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
    let native = matches!(args.command, Action::AgyHook | Action::CodexHook);
    let compact = args.json
        || native
        || matches!(
            args.command,
            Action::Session(_) | Action::AgyReport(_) | Action::Review(_)
        );
    let result =
        run(args.command).unwrap_or_else(|e| json!({"state":"blocked","reason":format!("{e:#}")}));
    if native && result["state"] == "blocked" {
        let category = match result["reason"].as_str() {
            Some("Event exceeds 1 MiB") => "text exceeds 1 MiB",
            Some("Media event exceeds 32 MiB") => "media envelope exceeds 32 MiB",
            Some("Invalid native JSON") => "invalid JSON",
            _ => "handler or input error",
        };
        eprintln!("Keiko could not read the native event: {category}");
        println!("{{}}");
        return ExitCode::from(2);
    }
    if compact {
        println!("{result}");
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&result).expect("JSON value")
        );
    }
    if native || result["schema"] == "keiko.review.v1" {
        return ExitCode::SUCCESS;
    }
    ExitCode::from(match result["state"].as_str() {
        Some("completed" | "executed") => 0,
        Some("failed") => 1,
        _ => 2,
    })
}
