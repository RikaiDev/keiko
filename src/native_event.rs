//! Project only binary image bodies out of a Codex result. Other fields retain
//! their original limits and still pass through the normal hook handlers.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::io::Read;

const TEXT: usize = 1 << 20;
const MEDIA: usize = 32 * TEXT;

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(borrow)]
    hook_event_name: &'a str,
    #[serde(borrow)]
    tool_name: Option<&'a str>,
    #[serde(borrow)]
    tool_response: Option<&'a RawValue>,
}

pub fn read(input: impl Read) -> Result<Value> {
    let mut bytes = Vec::new();
    input.take((MEDIA + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MEDIA, "Media event exceeds 32 MiB");
    if bytes.len() <= TEXT {
        return serde_json::from_slice(&bytes).context("Invalid native JSON");
    }
    // Borrow the response without allocating a large tree or copying pixels.
    let header: Envelope<'_> = serde_json::from_slice(&bytes).context("Invalid native JSON")?;
    let tool = header.tool_name.unwrap_or_default();
    ensure!(
        header.hook_event_name == "PostToolUse"
            && matches!(
                tool.rsplit("__").next(),
                Some("view_image" | "imagegen" | "image_gen" | "generate_image")
            ),
        "Event exceeds 1 MiB"
    );
    let body = header.tool_response.context("Event exceeds 1 MiB")?.get();
    let start = body.as_ptr() as usize - bytes.as_ptr() as usize;
    ensure!(bytes.len() - body.len() <= TEXT, "Event exceeds 1 MiB");
    let mut projected = Vec::with_capacity(TEXT);
    projected.extend_from_slice(&bytes[..start]);
    let mut last = 0;
    let binary = regex::bytes::Regex::new(
        r#"(?-u)(?:data:image/[a-zA-Z0-9.+-]+;base64,|iVBORw0KGgo|/9j/|UklGR|R0lGOD)[a-zA-Z0-9+/=]{256,}"#,
    )?;
    for m in binary.find_iter(body.as_bytes()) {
        ensure!(
            projected.len() + m.start() - last <= TEXT,
            "Event exceeds 1 MiB"
        );
        projected.extend_from_slice(&body.as_bytes()[last..m.start()]);
        projected.extend_from_slice(b"[image omitted]");
        last = m.end();
    }
    ensure!(
        projected.len() + bytes.len() - start - last <= TEXT,
        "Event exceeds 1 MiB"
    );
    projected.extend_from_slice(&bytes[start + last..]);
    serde_json::from_slice(&projected).context("Invalid native JSON")
}
