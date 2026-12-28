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
            || !matches!(tool, "Bash" | "exec_command" | "shell_command")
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
            .or_else(|| self.request["command"].as_str())?;
        if !commands.is_match(cmd) {
            return None;
        }
        Self::signature(self.tool, cmd, self.result["exit_code"].as_i64()?)
    }

    fn inspection(&self) -> bool {
        match self.tool {
            "Read" | "Grep" | "read_file" | "search_files" | "file_search" => return true,
            "" | "Bash" | "shell" | "shell_command" | "exec_command" => {}
            _ => return false,
        }
        let Some(cmd) = self.request["cmd"]
            .as_str()
            .or_else(|| self.request["command"].as_str())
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
