use crate::{rules::Rules, trace::digest};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{fs::OpenOptionsExt, net::UnixStream, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const REQUEST_LIMIT: u64 = 1 << 20;
const OUTPUT_LIMIT: u64 = 64 << 10;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    ReadFile {
        path: PathBuf,
    },
    WriteFile {
        path: PathBuf,
        content: String,
        previous_sha256: Option<String>,
    },
    RunCommand {
        argv: Vec<String>,
    },
}

fn record(file: &mut File, event: &Value) -> Result<()> {
    serde_json::to_writer(&mut *file, event)?;
    file.write_all(b"\n")?;
    file.sync_data()?;
    Ok(())
}

pub fn dispatch(root: &Path, pin: &str, trace: &Path, input: impl Read) -> Result<Value> {
    dispatch_until(root, pin, trace, input, None)
}

pub fn dispatch_until(
    root: &Path,
    pin: &str,
    trace: &Path,
    input: impl Read,
    deadline: Option<Instant>,
) -> Result<Value> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(trace)
        .context("Choose a fresh operator-owned trace path")?;
    let mut bytes = Vec::new();
    input.take(REQUEST_LIMIT + 1).read_to_end(&mut bytes)?;
    let mut admitted = false;
    let outcome = (|| -> Result<Value> {
        ensure!(
            bytes.len() as u64 <= REQUEST_LIMIT,
            "Limit the request to 1 MiB"
        );
        let request: Request = serde_json::from_slice(&bytes)?;
        let rules = Rules::load(root)?;
        let policy = rules.reviewed_digest(Some(pin))?;
        rules.enforce(root, None)?;
        let mut admit = |tool: &str| -> Result<()> {
            ensure!(
                deadline.is_none_or(|end| Instant::now() < end),
                "Session deadline exceeded"
            );
            if tool != "read_file" {
                crate::action_guard::check(root, tool, &serde_json::from_slice(&bytes)?)?;
            }
            record(
                &mut file,
                &json!({"decision":"admitted","tool":tool,"request_digest":digest(&bytes),"policy_digest":policy}),
            )?;
            admitted = true;
            Ok(())
        };
        let result = match request {
            Request::ReadFile { path } => {
                let target = rules.allow_read(root, &path)?;
                admit("read_file")?;
                let mut content = String::new();
                File::open(target)?
                    .take(OUTPUT_LIMIT + 1)
                    .read_to_string(&mut content)?;
                ensure!(content.len() as u64 <= OUTPUT_LIMIT, "Read exceeds 64 KiB");
                json!({"state":"executed","path":path,"sha256":digest(content.as_bytes()),"content":content})
            }
            Request::WriteFile {
                path,
                content,
                previous_sha256,
            } => {
                let target = rules.allow_write(root, &path)?;
                let previous = if target.try_exists()? {
                    ensure!(target.is_file(), "Choose a regular file");
                    let actual = crate::rules::hash(&target)?;
                    ensure!(
                        previous_sha256.as_ref() == Some(&actual),
                        "Supply the current previous_sha256 before replacing a file"
                    );
                    Some(fs::metadata(&target)?.permissions())
                } else {
                    ensure!(
                        previous_sha256.is_none(),
                        "The reviewed file no longer exists"
                    );
                    None
                };
                admit("write_file")?;
                let mut temp =
                    tempfile::NamedTempFile::new_in(target.parent().context("Missing parent")?)?;
                temp.write_all(content.as_bytes())?;
                if let Some(mode) = previous {
                    temp.as_file().set_permissions(mode)?;
                    temp.persist(&target)?;
                } else {
                    temp.persist_noclobber(&target)?;
                }
                ensure!(
                    fs::read(&target)? == content.as_bytes(),
                    "Write readback mismatch"
                );
                json!({"state":"executed","path":path,"sha256":digest(content.as_bytes())})
            }
            Request::RunCommand { argv } => {
                rules.allow_command(&argv)?;
                admit("run_command")?;
                run(root, &argv, deadline)?
            }
        };
        Rules::load(root)?.reviewed_digest(Some(pin))?;
        rules.enforce(root, None)?;
        Ok(result)
    })();
    let result = match outcome {
        Ok(v) => v,
        Err(e) => json!({"state":if admitted{"failed"}else{"blocked"},"reason":format!("{e:#}")}),
    };
    record(
        &mut file,
        &json!({"request_digest":digest(&bytes),"admitted":admitted,"result":result}),
    )?;
    Ok(result)
}

pub(crate) fn run(root: &Path, argv: &[String], deadline: Option<Instant>) -> Result<Value> {
    let (mut reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(root)
        .env_clear()
        .stdin(Stdio::null())
        .process_group(0)
        .stdout(Stdio::from(std::os::fd::OwnedFd::from(writer.try_clone()?)))
        .stderr(Stdio::from(std::os::fd::OwnedFd::from(writer)))
        .spawn()?;
    let started = Instant::now();
    let mut output = Vec::new();
    let result = (|| -> Result<Value> {
        loop {
            ensure!(
                deadline.is_none_or(|end| Instant::now() < end),
                "Session deadline exceeded"
            );
            ensure!(started.elapsed() < TIMEOUT, "Command exceeded five seconds");
            let remaining = OUTPUT_LIMIT + 1 - output.len() as u64;
            let read = (&mut reader).take(remaining).read_to_end(&mut output);
            ensure!(
                output.len() as u64 <= OUTPUT_LIMIT,
                "Command output exceeded 64 KiB"
            );
            match read {
                Ok(_) => {
                    if let Some(status) = child.try_wait()? {
                        return Ok(json!({
                            "state": if status.success() { "executed" } else { "failed" },
                            "exit_code": status.code(),
                            "elapsed_ms": started.elapsed().as_millis(),
                            "output": String::from_utf8_lossy(&output)
                        }));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => bail!(e),
            }
            thread::sleep(Duration::from_millis(5));
        }
    })();
    if result.is_err() {
        // The child leads a fresh process group and has not been reaped on this path.
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
        let _ = child.wait();
    }
    result
}
