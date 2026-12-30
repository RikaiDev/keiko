//! Bind an observed control map to a rendered release and a native user decision.
use crate::trace;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub trigger: String,
    pub preview: Option<String>,
    pub release: String,
    pub expected: BTreeMap<String, String>,
    pub question: String,
    pub options: [String; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observed {
    revision: String,
    candidate: String,
    controls: BTreeMap<String, String>,
    screenshot_sha256: String,
}

fn screenshot(file: &Path) -> Result<String> {
    ensure!(
        file.symlink_metadata()?.is_file(),
        "Expected a local screenshot"
    );
    let mut bytes = Vec::new();
    File::open(file)?.take(8_388_609).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 8_388_608, "Screenshot exceeds 8 MiB");
    let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes)).read_info()?;
    let size = reader.output_buffer_size().context("Invalid dimensions")?;
    ensure!(
        size <= 32 * 1024 * 1024 && reader.info().width >= 240 && reader.info().height >= 160,
        "Invalid screenshot dimensions"
    );
    reader.next_frame(&mut vec![0; size])?;
    Ok(trace::digest(&bytes))
}

// Only mask a literal consumed by a fixed-string process probe. Keep every
// subsequent branch visible to the release guard.
fn without_probe_literal(cmd: &str) -> Result<Option<String>> {
    let pattern = concat!(
        r"\A[ \t]*(?:if[ \t]+)?(?:/bin/)?ps[ \t]+-p[ \t]+[0-9]+[ \t]+-o[ \t]+command=",
        r"[ \t]*\|[ \t]*(?:/usr/bin/)?grep[ \t]+-Fq?[ \t]+'([a-zA-Z0-9_ ./=:,-]+)'",
        r"(?:[ \t]*;|\z)"
    );
    Ok(regex::Regex::new(pattern)?.captures(cmd).map(|c| {
        let mut rest = cmd.to_owned();
        rest.replace_range(c.get(1).unwrap().range(), "");
        rest
    }))
}

impl Review {
    pub fn applies(&self, cmd: &str) -> Result<bool> {
        let trigger = crate::scope::Gap::pattern(&self.trigger)?;
        if !trigger.is_match(cmd) {
            return Ok(false);
        }
        if let Some(rest) = without_probe_literal(cmd)?
            && !trigger.is_match(&rest)
        {
            return Ok(false);
        }
        if let Some(pattern) = &self.preview
            && !cmd.contains([';', '|', '&', '\n', '$', '\u{60}', '(', ')', '<', '>'])
            && regex::Regex::new(pattern)?
                .find(cmd)
                .is_some_and(|m| m.as_str() == cmd)
        {
            return Ok(false);
        }
        Ok(true)
    }

    pub fn verify(
        &self,
        dir: &Path,
        revision: &str,
        cmd: &str,
        event: Option<&Value>,
    ) -> Result<()> {
        let captures = regex::Regex::new(&self.release)?
            .captures(cmd)
            .context("Use one explicit, versioned release command")?;
        let version = captures
            .name("candidate")
            .context("Missing candidate version")?
            .as_str();
        let path = dir.join("observed.json");
        ensure!(
            path.symlink_metadata().is_ok_and(|m| m.is_file()),
            "Missing observed.json and review.png. Capture the rendered candidate and verify each control separately."
        );
        let observed: Observed = trace::load(&path)?;
        ensure!(
            observed.revision == revision && observed.candidate == version,
            "Recheck source and release version"
        );
        ensure!(
            !self.expected.is_empty() && self.expected == observed.controls,
            "Rendered controls differ from the required mappings. Recheck each annotated position and behavior."
        );
        let file = dir.join("review.png");
        let digest = screenshot(&file).context("Capture a valid review.png")?;
        ensure!(
            observed.screenshot_sha256 == digest,
            "Screenshot changed. Repeat the visual review."
        );
        let binding = trace::digest(&serde_json::to_vec(&(
            dir,
            revision,
            cmd,
            &self.expected,
            digest,
        ))?);
        let question = json!({"title":format!("{} {} [PNG](file://{}#{binding})",self.question,version,file.display()),"options":self.options});
        ensure!(
            event.is_some_and(|e| approved(e, &question).unwrap_or(false)),
            "Show the actual screenshot and ask via request_user_input_async. Use this exact question: {question}"
        );
        Ok(())
    }
}

fn approved(event: &Value, question: &Value) -> Result<bool> {
    let id = event["session_id"].as_str().context("Missing session")?;
    let file = Path::new(
        event["transcript_path"]
            .as_str()
            .context("Missing transcript")?,
    );
    let root = std::path::PathBuf::from(std::env::var_os("HOME").context("Missing home")?)
        .join(".codex/sessions")
        .canonicalize()?;
    ensure!(
        !id.is_empty()
            && file.canonicalize()? == file
            && file.starts_with(root)
            && file.to_string_lossy().ends_with(&format!("-{id}.jsonl")),
        "Wrong session"
    );
    let mut log = BufReader::new(File::open(file)?);
    let mut first = String::new();
    log.read_line(&mut first)?;
    let meta: Value = serde_json::from_str(&first)?;
    ensure!(
        meta["type"] == "session_meta" && meta["payload"]["id"] == id,
        "Wrong session"
    );
    const WINDOW: u64 = 8 * 1024 * 1024;
    if log.get_ref().metadata()?.len() > WINDOW {
        log.seek(SeekFrom::End(-(WINDOW as i64)))?;
        log.skip_until(b'\n')?;
    }
    let mut pending = None;
    let mut accepted = false;
    for row in log.lines() {
        let line = row?;
        if !line.contains("request_user_input_async") {
            continue;
        }
        let event: Value = serde_json::from_str(&line)?;
        if event["type"] != "response_item" {
            continue;
        }
        let p = &event["payload"];
        if p["type"] == "function_call"
            && p["name"] == "request_user_input_async"
            && p["status"] == "completed"
        {
            let args: Value =
                serde_json::from_str(p["arguments"].as_str().context("Missing arguments")?)?;
            for (index, q) in args["questions"]
                .as_array()
                .context("Missing questions")?
                .iter()
                .enumerate()
            {
                if q == question {
                    pending = Some(json!([
                        "request_user_input_async",
                        p["call_id"].as_str().context("Missing call")?,
                        index
                    ]));
                    accepted = false;
                }
            }
        } else if let Some(key) = &pending
            && p["type"] == "message"
            && p["role"] == "user"
            && p["content"][0]["type"] == "input_text"
            && let Some(text) = p["content"][0]["text"].as_str()
            && let Some(body) = text
                .trim()
                .strip_prefix("<send_user_message_question_reply>")
                .and_then(|s| s.strip_suffix("</send_user_message_question_reply>"))
        {
            for answer in serde_json::from_str::<Vec<Value>>(body)? {
                if answer["question"] == question["title"]
                    && answer["questionItemId"]
                        .as_str()
                        .and_then(|s| serde_json::from_str::<Value>(s).ok())
                        .as_ref()
                        == Some(key)
                {
                    accepted = answer["answer"] == question["options"][0];
                }
            }
        }
    }
    Ok(accepted)
}
