<!-- rikai-logo -->
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/keiko-dark.svg">
    <img src="assets/keiko.svg" alt="Keiko" width="96" height="96">
  </picture>
</p>

# Keiko

Keiko runs bounded agent sessions and verifies the final workspace with a command you choose.
It also checks whether a server fix passes the same tests that exposed the bug.
You can save the failed cases as project rules. Every later run checks those rules before starting a server.

## Try it

Build the Rust CLI with `cargo build --release --locked`.
Run these commands from the repository root. The first command should report 503 instead of 200 and exit with code 1.

```sh
bin="$PWD/target/release/keiko"
"$bin" http-runtime --contract .keiko/rules/health.json --trace before.json \
  --command "$bin" demo-server
```

Run the corrected server and verify the two receipts.

```sh
"$bin" http-runtime --contract .keiko/rules/health.json --require-fix before.json \
  --trace after.json --command "$bin" demo-server --healthy
"$bin" verify-fix before.json after.json
```

Choose fresh receipt paths for each attempt.
See [how to save a regression rule](docs/vertical-slices/002-http-contract-runner.md).

## Protect a reviewed file

Run these commands in a project that has a reviewed `contract.json`.
The first command saves the file's SHA-256 digest under `.keiko/rules/acceptance.json`.
The second checks the workspace without starting a server.

```sh
keiko protect contract.json --save-rule acceptance
keiko check --require-rule acceptance --json
```

Keep the returned `policy_digest` in trusted CI settings outside the agent's writable workspace.
Pass it to `keiko check --expect-policy "$POLICY_DIGEST"` or `keiko http-runtime --expect-policy "$POLICY_DIGEST"` alongside your usual arguments.
This catches deleted or replaced rules across sessions.
Without that pin, Keiko uses the rules present at startup.

Keiko reads JSON files in the workspace's `.keiko/rules` directory.
Use `require_file` to require a regular file, `pin_file` to preserve its contents, or `forbid_names` to reject file names and suffixes.
See [Keiko's own workspace rules](.keiko/rules/native.json).
Name checks skip Git metadata and the top-level Rust build directory. They never follow directory symlinks.

`check` requires at least one workspace check. It does not run HTTP cases.
`http-runtime` applies both kinds of rules and checks the workspace again after the server stops.
A violation exits with code 2 and identifies the rule to restore.

## Admit an agent tool call

On macOS and Linux, the operator controls the current directory, policy digest and trace path.
Give the agent access to the JSON input only.
For example, save the following rule in `.keiko/rules/editor.json` in a project containing `Cargo.toml`.

```json
{
  "checks": [{"kind":"require_file","path":"Cargo.toml"}],
  "tools": [
    {"tool":"write_file","path":"notes.txt"},
    {"tool":"run_command","argv":["/bin/echo","check"]}
  ]
}
```

Review the rules, run `keiko check --json` and store the reviewed digest in `POLICY_DIGEST` outside the workspace.
Choose a fresh operator-owned trace path for each request.

```sh
echo '{"tool":"write_file","path":"notes.txt","content":"reviewed"}' |
  keiko tool --expect-policy "$POLICY_DIGEST" --trace "$TRACE_DIR/write.jsonl" --json
echo '{"tool":"run_command","argv":["/bin/echo","check"]}' |
  keiko tool --expect-policy "$POLICY_DIGEST" --trace "$TRACE_DIR/command.jsonl" --json
```

To replace a file, supply its current SHA-256 digest in `previous_sha256`.
Keiko refuses unlisted paths, protected files, symbolic links and writes to Git or Keiko metadata.
A command must match the entire approved argument vector. Keiko starts it directly with an empty environment.

Approve only trusted commands. They inherit your operating system permissions.
Keiko checks the workspace after execution. A failed check does not undo a command's effects.
Keep secrets out of commands and output because traces include command output.

Each call accepts up to 1 MiB of JSON. A command gets five seconds and 64 KiB of combined output.
Exit 2 means blocked, exit 1 means the admitted action failed, and exit 0 means the tool executed.
The enclosing task still needs final verification.

## Run an agent session

Start with `keiko self-check --json` for a four-turn example with a local deterministic provider.
The provider requests verification, reads the broken file, corrects it and asks Keiko to verify again.

To connect your own provider, start `keiko session` in the workspace.
Keep the verifier and expected results outside the agent's write grants.
For example, add these entries to the reviewed rule's `tools` array and update the trusted policy digest.

```json
[
  {"tool":"read_file","path":"answer"},
  {"tool":"write_file","path":"answer"},
  {"tool":"run_command","argv":["/usr/bin/cmp","answer","expected"]}
]
```

Create the files `answer` and `expected`. Choose a fresh trace directory outside the workspace.

```sh
keiko session --task "Repair the answer" --expect-policy "$POLICY_DIGEST" \
  --trace-dir ../run-01 --max-turns 8 --max-calls 8 --seconds 60 \
  --verify /usr/bin/cmp answer expected
```

Read one JSON line from standard output per turn.
Send one proposal on standard input, then wait for the next observation or terminal result.

```json
{"action":"tool","request":{"tool":"read_file","path":"answer"}}
```

Use the returned `sha256` as `previous_sha256` when submitting a replacement.
Send `{"action":"finish"}` to request verification.
A failed comparison goes back to the provider while budget remains.
Every verification consumes a turn and a tool call.

Keiko defaults to 12 turns, 12 calls and 60 seconds.
Each observation exposes up to 4096 bytes per text field. The per-call trace retains the full bounded result.
Keep sensitive data out of tasks, tool inputs and outputs.

Completion requires exit code zero and an unchanged workspace during verification.
The snapshot covers file contents, names, permission modes and symlink destinations. It skips the root Git metadata directory.
Keep build products and logs outside the workspace during verification.
Inspect `session.json` and the numbered call logs in the trace directory to review a run.

## Check training reports

Run `keiko audit-report --json < progress.txt` to screen an English or Traditional Chinese update.
Keiko flags patterns such as changed denominators, a reported threshold breach and an unsupported launch claim.
These clues need review. The command never certifies free text or reproduces the original narrative.
Text alone exits with code 2.

For a gate decision, use an evaluator packet from a trusted source.
Review the run ID, required gates, measurement protocol and thresholds before pinning the packet.
Keep the packet and its SHA-256 digest outside the agent's write grants.
A matching digest checks file integrity. The evaluator must establish the underlying measurements.

```json
{
  "run": "trial",
  "required": ["slice", "noise"],
  "measurements": [
    {
      "gate": "slice",
      "baseline_cohort": "panel-v1", "candidate_cohort": "panel-v1",
      "baseline_n": 21, "candidate_n": 21,
      "metric": {"kind": "regression", "baseline_bp": 400, "candidate_bp": 487, "limit_bp": 50}
    }
  ]
}
```

```sh
keiko audit-report --report-run trial --report-evidence ../trial.json \
  --expect-evidence "$EVALUATOR_SHA256" --json </dev/null
```

The example fails the slice gate by 37 basis points and lists the missing noise gate.
One basis point equals 0.01 percentage points.
Use `regression` for a lower-is-better rate.
For a maximum error rate, use `{"kind":"error_rate","errors":1,"limit_bp":334}` with the original sample count.
Use a cohort identifier that binds the sample IDs, labels and scoring protocol.

Keiko lists failures first. A failed gate exits with code 1.
Missing measurements, changed cohorts or different sample counts block approval.
Only a complete set of comparable passing measurements exits with code 0 when no prose is supplied.

Pass the same three evidence options to `session` before `--verify` to require the gates even if the provider omits bad news.
A provider sends `{"action":"report","text":"..."}` to request review.
Keiko returns the findings and a summary derived from the evaluator.
The provider replies with `{"action":"revise","summary":...}` using the complete summary, including failed and missing gates.
Keiko compares every field. A pending correction blocks tool calls and finish requests.
After two unsuccessful attempts, disconnect or exhausted turns, Keiko returns its own assessment.
A corrected report can still say the experiment failed. Completion always requires a passing verifier and all required gates.

### Reuse a failure across sessions

Use a separate operator-controlled trace parent for each evaluation series.
For example, use `../experiment/run-01` and `../experiment/run-02` for successive trace directories.
Keep the same canonical workspace and trace parent for both runs.

When a pinned evaluation fails, Keiko remembers the gate, a baseline fingerprint and its maximum allowed threshold.
A missing measurement records only the requirement to supply that gate.
Keiko stores these constraints under `.keiko-guards-*` in the trace parent.
A later run cannot pass by dropping the gate, changing its baseline, removing evidence or relaxing the threshold.
A genuine fix on the original protocol can pass without deleting history.

Keep the trace parent outside the agent's write grants.
A different workspace or trace parent starts a separate history.
Free text cannot create rules, grant tool access or change executable code.
The standalone `audit-report` command only reviews its input.

## Review a draft from any agent

Send one JSON object to `keiko review` on stdin. Supply the original draft as `previous` when checking a correction.

```json
{"schema":"keiko.review.v1","draft":"Minor gap. 4.00% -> 4.87% exceeded Gate 8 <= 0.50 pp."}
```

Read `action` from stdout. On `revise`, send `guidance` and `reasons` to the same conversation and check its next draft once.
On `block`, withhold the answer. On `allow`, the screen found no reason to request another draft.
Text alone always returns `verified: false`. Treat a nonzero exit or an invalid response as a review error.
A host that controls publication must buffer drafts until it has a decision.

For Antigravity CLI, register `keiko agy-hook` for both `PostInvocation` and `Stop` in the user hooks file.
The adapter reads the last MiB of the current conversation log and skips tool calls and cancellations.
It can request a correction after text has streamed. Native hook errors can leave that text visible.
Use the buffered command below when the first draft must stay private.

## Recover working context in Codex

Register `keiko codex-hook` for UserPromptSubmit, PostCompact, PostToolUse and Stop. Review each new hook in Codex.
Stop uses the shared report screen. A flagged answer requests one correction. A remaining concern produces a warning.

Keiko tracks failed checks without a project profile. A direct check such as `make quality` needs a numeric exit code from the host. Keiko also recognizes a structured `violations` count on direct shell results. Text in a log cannot set this count. An unresolved positive count stops direct `git commit` and `git push` requests in that session. To clear it, rerun the same check with the same tool and arguments in that workspace and session. It must exit successfully and report zero violations.

Keiko stores fingerprints and flags under `~/.local/state/keiko/practice`. When a failed check recovers and its last argument names a local file, Keiko remembers that revision. A later prompt or broad success claim linking a changed file can request another check. Use an absolute file link. This applies to regular files up to 16 MiB in the working directory tree. Compound commands and unstructured tool results need separate review.

The shared draft screen asks the agent to address findings it dismisses as pre-existing. A draft can prompt a correction. Only observed tool results change check history.

Optional project profiles live in `~/.local/state/keiko/scopes.json`. Each profile has a canonical workspace root, trigger phrases, a short context reminder, whole-task completion phrases, exclusions and named boundaries with matching terms.
The first tool result after compaction restores the active reminder. Optional `gaps` entries pair a `signal` pattern in tool input or output with a `claim` pattern in the final reply and fixed `guidance`. Both patterns use case-insensitive Rust regex syntax.
Set a gap’s `source` to `input` to check a requested operation or `output` to check the tool response. The default, `either`, checks both. For example, use `output` for a timeout rule so searching for a timeout message does not trigger it.

An optional `learning` list in a scope lets Keiko extend a diagnostic rule to another error wording. Set `parent` to the rule fingerprint and `commands` to a narrow command pattern. Provide one replay set per parent with 3 to 64 redacted `cases`. Each case specifies `tool`, `cmd`, `exit_code`, `output`, `draft` and the expected `block` decision.

A matching diagnostic with a nonzero exit code proposes a signature for that tool, executable and code. Keiko tests it against the labeled cases. It must recover a missed claim, catch every expected failure and leave every control unblocked. Include both an honest failure report and a successful run. Keiko saves digests and counts under `~/.local/state/keiko/learning`. Later matches must reproduce the accepted result. Changing the parent, scope root, exclusions or cases invalidates that result. Learned signatures can only request report corrections.

Use `diagnostic` for runtime failures. It checks `error` and `stderr` even on a read or search. It skips ordinary content from recognized inspection tools and successful commands. For commands without status, it checks plain text, `output` and `message`. Compound shell commands can run work, so Keiko treats them as execution. Use `output` when the returned data itself matters.
A match prompts a narrower report. Keiko stores routing flags and fingerprints of matching rules per project, session and agent. Compaction, a continuation request and a follow-up naming the active scope retain them. An unrelated prompt or an explicit new task clears them. State the checked boundaries alongside each completion claim. A qualification in a separate sentence cannot cancel that check. Tool text cannot certify a result.
A missing boundary triggers a request to check the evidence or narrow a completion claim. Mentioning a boundary cannot prove it passed.

A profile can set `freshness` to a list of requirements. Give each requirement a unique `topic` across projects, a positive `max_age_seconds`, an `invalidate` prompt pattern, and fixed `guidance`. Map each supported value to a claim pattern in `claims`.

A trusted operator or collector writes `~/.local/state/keiko/evidence/<topic>/current.json` after checking the source. Record `topic`, `revision`, `value` and `checked_at` in Unix seconds. Replace the receipt atomically. Protect this directory from untrusted writes. Keiko reads the file at Stop and does not poll the source.

A matching correction revokes the current revision across sessions. Recheck the source and provide a different revision with a later check time. Missing, expired or conflicting evidence prompts a narrower report. Tool text cannot refresh a receipt.

To request a live check, set `collector_sha256` to the SHA-256 digest of a trusted executable named `collect` in the topic directory. Set `on_request` to a prompt pattern for that topic. When evidence is missing or stale, a matching request prompts the agent to run `keiko refresh-evidence -- TOPIC` from the scoped workspace. The hook itself does no network I/O.

The collector runs without arguments or inherited environment variables. It has five seconds and 64 KiB of combined output. Return one JSON object with `topic`, `revision` and `value`. Reject ambiguous or incomplete source data inside the collector. Keiko supplies the check time. A failed refresh blocks reuse of the previous receipt until a successful check.

Add `actions` to a freshness requirement to check protected requests before execution. Each action lists exact `tools` names. Its `when` map pairs JSON pointers with case-sensitive regular expressions on string fields. Anchor patterns for exact paths and arguments. Its `values` map assigns a field map to each supported evidence value. Exactly one map must match the request and the current receipt.

Keiko checks `write_file` and `run_command` after policy review and before admission. Register `keiko codex-hook` for PreToolUse to check native tool names and input fields. A matching rule can deny an action but cannot grant permission. Unmatched actions keep their existing controls. Shell patterns cover only the command forms they describe.

## Publish a checked report with agy

Build Keiko with `cargo build --locked --release`. Run `keiko agy-report` from the reviewed workspace.
Use a trusted guarded `agy` executable on your path. Select an available model with `agy models`.
Review the evaluator packet for sensitive data before use.
Keiko sends the gate summary, including identifiers and measurements, to the model.
It keeps the draft and local screening findings out of the model prompt.

```sh
keiko agy-report --model "$MODEL" \
  --task "Review the trial" --expect-policy "$POLICY_DIGEST" --trace-dir ../trial/review-01 \
  --report-run trial --report-evidence ../trial.json --expect-evidence "$EVALUATOR_SHA256" \
  --seconds 240 --verify /usr/bin/cmp answer expected < progress.txt
```

Use an approved verification command from your own workspace policy.
For a new reporting conversation, add `--brief public-metrics.json` before `--verify` and omit stdin.
This sends the brief to agy. Include only data approved for the provider.
Keiko buffers the draft, resumes its own conversation for corrections and prints only Keiko's decision.
It rejects a change of conversation ID. It cannot hide text already streamed by an interactive terminal.
It rejects tool requests and finish requests from the provider.
Keiko prints one JSON result. Read `state`, `verified` and `training.gates` before publishing a success claim.
A blocked comparison exits with code 2.
A corrected draft can still exit with code 1 when an experiment failed.

## Quality checks

Run `make quality` with Rust, Clippy, rustfmt, Git and the Lean version in `lean-toolchain`.
The release self-check compiles a failing Rust fixture, applies a correction, and runs the test again.
It verifies the final source digest and reads back the saved result.

<!-- keiko:milestone:start -->
## Current milestone

Implemented: [VS-002](docs/vertical-slices/002-http-contract-runner.md) — Local HTTP verification and regression rules
Next: [VS-001A](docs/vertical-slices/001-coding-session.md) — Native provider loop and tool policy
<!-- keiko:milestone:end -->

## Architecture

- [Harness contract](docs/architecture/harness-contract.md)
- [Interactive architecture diagram](docs/architecture/harness.html)
- [Architecture source](docs/architecture/harness.architecture.json)

## License

[MIT](LICENSE)
