//! Project tool results into evidence channels without persisting their contents.
use serde_json::Value;

pub struct Observation<'a> {
    pub input: String,
    pub output: String,
    tool: &'a str,
    request: &'a Value,
    result: &'a Value,
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        _ => value.to_string(),
    }
}

impl<'a> Observation<'a> {
    pub fn new(tool: &'a str, request: &'a Value, result: &'a Value) -> Self {
        Self {
            input: request.to_string(),
            output: text(result),
            tool,
            request,
            result,
        }
    }

    pub fn signature(tool: &str, cmd: &str, code: i64) -> Option<String> {
        if !(1..=255).contains(&code)
            || !matches!(
                tool,
                "Bash" | "exec_command" | "shell_command" | "run_command"
            )
            || cmd.contains([';', '|', '&', '\n', '$', '\u{60}', '(', ')', '<', '>'])
        {
            return None;
        }
        let program = cmd.split_whitespace().next()?;
        if program.is_empty()
            || !program
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_./-".contains(&c))
        {
            return None;
        }
        Some(crate::trace::digest(
            &serde_json::to_vec(&(tool, program, code)).ok()?,
        ))
    }

    pub fn failure_key(&self, commands: &regex::Regex) -> Option<String> {
        if self.inspection() || self.result["success"] == true || self.result["isError"] == false {
            return None;
        }
        let cmd = self.request["cmd"]
            .as_str()
            .or_else(|| self.request["command"].as_str())
            .or_else(|| self.request["CommandLine"].as_str())?;
        if !commands.is_match(cmd) {
            return None;
        }
        Self::signature(self.tool, cmd, self.result["exit_code"].as_i64()?)
    }

    fn inspection(&self) -> bool {
        match self.tool {
            "Read" | "Grep" | "read_file" | "search_files" | "file_search" => return true,
            "" | "Bash" | "shell" | "shell_command" | "exec_command" | "run_command" => {}
            _ => return false,
        }
        let Some(cmd) = self.request["cmd"]
            .as_str()
            .or_else(|| self.request["command"].as_str())
            .or_else(|| self.request["CommandLine"].as_str())
        else {
            return false;
        };
        // A compound command may run a workload after reading a file.
        if cmd.contains([';', '|', '&', '\n', '$', '\u{60}', '(', ')', '<', '>']) {
            return false;
        }
        let mut words = cmd.split_whitespace();
        let mut program = words.next().unwrap_or_default().rsplit('/').next();
        if program == Some("rtk") {
            program = words.next();
        }
        matches!(
            program,
            Some("cat" | "head" | "tail" | "rg" | "grep" | "less" | "bat")
        ) || (program == Some("git") && matches!(words.next(), Some("show" | "grep" | "diff")))
    }

    pub fn diagnostic_matches(&self, pattern: &regex::Regex) -> bool {
        let result = self.result;
        let matches = |field: &str| {
            result
                .get(field)
                .is_some_and(|v| !v.is_null() && pattern.is_match(&text(v)))
        };
        if matches("stderr") || matches("error") {
            return true;
        }
        let failed = result["success"] == false
            || result["isError"] == true
            || result["exit_code"].as_i64().is_some_and(|code| code != 0);
        let succeeded = result["success"] == true || result["exit_code"] == 0;
        if !failed && (self.inspection() || succeeded) {
            return false;
        }
        if !result.is_object() {
            return pattern.is_match(&self.output);
        }
        // Avoid matching echoed commands, filenames or unrelated metadata.
        matches("output")
            || matches("message")
            || (failed && (matches("stdout") || matches("content")))
    }
}

pub struct Check<'a> {
    pub failed: bool,
    pub count: Option<u64>,
    pub channel: &'a str,
}

impl<'a> Check<'a> {
    pub fn read(tool: &'a str, cmd: &str, result: &Value) -> Option<Self> {
        if let Some(output) = result.as_str() {
            return Some(Self {
                failed: sarif_findings(tool, cmd, output)?,
                count: None,
                channel: "Bash:sarif",
            });
        }
        let (failed, count) = check_outcome(tool, cmd, result)?;
        Some(Self {
            failed,
            count,
            channel: tool,
        })
    }
}

fn check_outcome(tool: &str, cmd: &str, result: &Value) -> Option<(bool, Option<u64>)> {
    let code = result["exit_code"]
        .as_i64()
        .filter(|v| (0..=255).contains(v))?;
    if Observation::signature(tool, cmd, 1).is_none()
        || result.get("session_id").is_some_and(|v| !v.is_null())
        || result["timed_out"] == true
    {
        return None;
    }
    let mut words = cmd.split_whitespace();
    let first = words.next()?;
    let exe = if first == "rtk" {
        words.next().unwrap_or("")
    } else {
        first
    }
    .rsplit('/')
    .next()
    .unwrap_or("");
    let check = |s: &str| crate::discovery::CHECKS.contains(&s);
    let subcommand = match (exe, words.next()) {
        ("npm" | "pnpm" | "yarn", Some("run")) => words.next(),
        (_, sub) => sub,
    };
    if result.get("violations").is_none()
        && !((check(exe) && exe != "test")
            || matches!(
                exe,
                "cargo"
                    | "make"
                    | "npm"
                    | "pnpm"
                    | "yarn"
                    | "dotnet"
                    | "go"
                    | "just"
                    | "uv"
                    | "ruff"
                    | "biome"
                    | "design-evidence"
            ) && check(subcommand.unwrap_or("")))
    {
        return None;
    }
    if code != 0 && (result["success"] == true || result["isError"] == false)
        || code == 0 && (result["success"] == false || result["isError"] == true)
    {
        return None;
    }
    let violations = match result.get("violations") {
        Some(v) => Some(v.as_u64()?),
        None => None,
    };
    Some((code != 0 || violations.is_some_and(|n| n > 0), violations))
}

// Codex unified exec supplies only rendered stdout/stderr to PostToolUse.
// A complete report can challenge a draft, never attest a process exit.
fn sarif_findings(tool: &str, cmd: &str, output: &str) -> Option<bool> {
    if tool != "Bash" || output.len() > 1024 * 1024 {
        return None;
    }
    Observation::signature(tool, cmd, 1)?;
    let mut args = cmd.split_whitespace();
    let program = args.next()?.rsplit('/').next()?;
    if !args.any(|arg| arg == "--output-format=sarif") {
        return None;
    }
    let report: Value = serde_json::from_str(output).ok()?;
    let [run] = report["runs"].as_array()?.as_slice() else {
        return None;
    };
    if report["version"] != "2.1.0" || run["tool"]["driver"]["name"] != program {
        return None;
    }
    if let Some(invocations) = run.get("invocations") {
        for invocation in invocations.as_array()? {
            if invocation["executionSuccessful"] != true {
                return None;
            }
        }
    }
    let results = run["results"].as_array()?;
    for result in results {
        if result["ruleId"].as_str()?.trim().is_empty()
            || result["message"]["text"].as_str()?.trim().is_empty()
            || !matches!(result["level"].as_str()?, "error" | "warning")
        {
            return None;
        }
    }
    Some(!results.is_empty())
}
