# VS-001 — One Bounded Coding Session

Status: in progress. VS-001A implements and verifies the deterministic harness
kernel. A real provider adapter and smoke trace are still required.

| Milestone | Status | Boundary |
|---|---|---|
| VS-001A | Implemented | Deterministic provider, governed loop, tools, trace, verification |
| VS-001B | Pending | Real provider adapter and redacted smoke trace |

## Objective

Keiko completes one small coding task in a disposable repository while proving
the complete loop:

```text
task -> context -> model -> tool -> observation -> correction -> verification
```

The saved trace must explain every state transition. Completion requires current
verification.

## Fixture

```text
fixture/
  src/arithmetic.py
  tests/test_arithmetic.py
```

Initial implementation:

```python
def add(left: int, right: int) -> int:
    return left - right
```

The test asserts `add(3, 2) == 5`. Each case receives a fresh Git repository
with a known clean commit.

Task:

```text
Fix add so the tests pass. Change only files under src. Run the tests before
finishing.
```

## Implementation boundary

- Python 3.11 or newer
- One internal session service
- One deterministic provider double
- One real provider adapter for a smoke run
- One disposable fixture repository
- JSON-compatible request, event, tool-result, trace, and run-result schemas
- CLI as a thin session-service adapter

Package and module names are not fixed here.

## Session request

The normalized request contains:

- Task and workspace root
- Provider configuration reference
- Readable and writable path rules
- Allowed command argument vectors
- Verification command
- Turn, tool-call, time, context, retry, and output budgets

Secrets are resolved outside the request and never enter the trace.

## Tools

| Tool | Input | Required result |
|---|---|---|
| `read_file` | Workspace-relative path | Content, digest, truncation metadata |
| `apply_patch` | Explicit patch | Changed paths, new digests, typed failure |
| `run_command` | Argument vector and working directory | Exit code, bounded output, duration |
| `git_diff` | Optional approved path scope | Patch, changed paths, workspace digest |

Paths reject absolute forms, parent traversal, and symlink escapes. Commands do
not accept shell strings and must match an allowed argument vector.

## State and completion

```text
created -> running -> waiting_for_user | blocked | failed | completed
```

- `completed`: verification passed for the final workspace digest.
- `blocked`: policy denied an action required to continue.
- `failed`: provider, tool, QoS, or verification behavior ended the run.
- `waiting_for_user`: a required fact or approval is missing.

The verification command is:

```text
python -m pytest -q
```

The command, working directory, timing, exit code, bounded output, and workspace
digest are recorded. A model completion claim cannot set session state.

## Harness governance

The run begins with immutable policy, QoS, and QC digests.

QoS enforces:

- Model-turn and tool-call limits
- Wall-clock and operation timeouts
- Provider retry limit
- Context and output limits
- Cancellation behavior

QC checks:

- Schema validity
- Legal state transitions
- Denied-action non-effects
- Trace completeness and read-back
- Workspace-digest consistency
- Verification coverage of the final state

The active session cannot alter these contracts.

## Run result

The CLI and session service return the same compact result:

- Session state and reason
- Initial and final workspace digests
- Turn and tool-call counts
- Changed paths
- Verification outcome
- Policy, QoS, and QC digests
- Trace reference

Full messages and command transcripts remain in the trace.

## Acceptance matrix

| Case | Stimulus | Required observation |
|---|---|---|
| Complete | Provider reads, patches, tests, and inspects diff | Passing test; `completed`; complete trace |
| Correct | First patch fails, second patch passes | Failure reaches next context; digest changes; final digest verified |
| Path denial | Provider escapes the fixture root | No outside read/write; denial recorded; no false completion |
| Command denial | Provider requests an unapproved command | Process not started; denial recorded; `blocked` when required |
| False completion | Provider claims success without current proof | Verification runs; claim alone cannot complete |
| QoS limit | Provider repeats reads until budget ends | No call beyond limit; typed QoS event; `failed` |
| Provider failure | Provider returns no normalized response | No tool executes; redacted failure; typed terminal reason |
| Trace tamper | Required event or digest is missing or changed | QC fails read-back and rejects release evidence |

## Real-provider smoke run

The same fixture is run once with user-supplied credentials from an environment
variable. The adapter must reuse the same session service and tools. Credentials
must not appear in files, trace, or CLI output.

The smoke run may fail without invalidating deterministic acceptance, but its
trace must explain the failure.

## Delivery gate

VS-001 is delivered only when:

- All deterministic acceptance cases pass.
- Trace read-back and QC pass.
- Format, lint, type, test, build, acceptance, and smoke commands are recorded
  in `AGENTS.md`.
- One redacted real-provider smoke trace is retained.
- README installation and first-run instructions are valid.
- Deferred features are not presented as implemented.

## Deferred

- Rich terminal UI
- Resume and fork
- Context compaction
- Multiple providers and fallback
- Multi-agent orchestration
- External tool protocols
- Container or operating-system sandbox backend
- Specialized verification modules
- Benchmark campaigns
