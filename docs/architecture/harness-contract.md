# Keiko Harness Contract

Status: architecture definition. Product implementation has not started.

## Name and narrative

Keiko is the product name.

The name comes from the Japanese idea of deliberate practice: repeat an action, observe the result, correct the form, and practice again. That is the product loop.

> Practice changes. Prove behavior.

Yuj keeps a coding model on course through context and run control. Keiko gives that run a backend discipline: inspect the current system, define the required proof, execute it inside a safe boundary, and retain evidence tied to the exact revision.

Keiko is a tool, not a person or assistant persona. Product language uses verbs such as `map`, `plan`, `prove`, and `read`, not coaching dialogue.

The public names are:

| Surface | Name |
|---|---|
| Product | Keiko |
| CLI command | `keiko` |
| MCP server | `keiko` |
| Repository | `RikaiDev/keiko` |
| Python distribution | `keiko-harness` |

The Python distribution uses `keiko-harness` because the `keiko` name is already occupied on PyPI. The installed command remains `keiko`.

## Positioning

Keiko is the backend state layer for coding-agent harnesses.

It does not select a model, maintain a conversation, edit source code, or act as a course tutor. It turns backend execution state into evidence that is verifiable, traceable, and usable by a coding agent.

One core serves three entry points:

- Engineers use the CLI in a terminal.
- Coding agents call typed MCP tools.
- CI validates the same receipt in non-interactive mode.

A course may use Keiko, but course names, week numbers, lesson copy, and student roles must never enter the Keiko core.

## Two harness layers

| Layer | Responsibility |
|---|---|
| Host coding-agent harness | Model, context, session, tool dispatch, sandbox, approval, and run control |
| Keiko backend domain harness | Backend map, policy, scenario, evidence, detector, intervention, and receipt |

Codex, Yuj, Claude Code, and other host harnesses are replaceable. Replacing the host must not change the meaning of a Keiko scenario or receipt.

## The Keiko loop

```text
Observe
  -> Plan proof
  -> Authorize
  -> Execute inside the test boundary
  -> Record full evidence
  -> Render a compact working view
  -> Detect a stall or missing proof
  -> Intervene or finish
```

The model uses the working view to decide its next step. Full logs remain in the archive and do not return to every model turn.

## Six core responsibilities

### Evidence archive

The archive preserves the complete record outside model context:

- Workspace revision and dirty-state digest
- Resolved configuration digest
- Scenario digest
- Commands, HTTP/TCP transcripts, and test output
- Database assertions and migration results
- Policy decisions
- Final status

The archive is the audit source. It is not the next prompt.

### Working view

The working view is generated mechanically from the archive and current state. It must not call another model to summarize evidence.

It contains at least:

- `status`
- `workspace_digest`
- `affected_boundaries`
- `current_failure`
- `next_required_proof`
- `receipt_id`

### Detector

The detector reads recorded facts only. The first version may detect:

- The same command failing under the same workspace and scenario
- The same read-only request repeated without a source-hash change
- A completion claim made before a required proof ran
- A missing test database or secondary identity required by a scenario
- A receipt that targets a different revision from the current workspace

The detector does not decide how the source code should be written.

### Intervention

An intervention identifies the observed stall and the next unresolved boundary.

Rejected form:

```text
Please try another approach.
```

Accepted form:

```text
The last two runs used the same workspace, scenario, and test DSN.
Both stopped at migration preflight before the API process started.
Inspect the migration configuration before rerunning this proof.
```

### Receipt

Every execution that may change an engineering conclusion produces a receipt.

| Status | Meaning |
|---|---|
| `passed` | Every declared proof holds for the recorded revision |
| `failed` | A proof ran and observed a counterexample |
| `inconclusive` | Required environment, identity, data, or assertions are missing |
| `blocked` | Policy denied the operation |

Keiko has no completed state without a matching receipt.

### Policy gate

Policy runs before every dynamic operation and fails closed.

The first version constrains at least:

- Workspace root
- Readable and writable paths
- Allowed commands
- Localhost network targets
- Test database DSN
- Secret redaction
- Execution timeout
- Maximum output and evidence size

Keiko must not use production credentials or unauthorized remote services to fill a missing test requirement.

## Agent and terminal interfaces

Every interface uses the same application service. MCP must not implement a second copy of product logic.

Initial capabilities:

| Capability | Purpose | Default risk |
|---|---|---|
| `backend_map` | Map routes, schemas, dependencies, and data boundaries | Read-only |
| `plan_proof` | Derive proof obligations from an intent or Git diff | Read-only |
| `run_proof` | Execute a scenario inside an authorized test boundary | Controlled execution |
| `read_receipt` | Read a compact working view or a complete receipt | Read-only |

CLI and MCP outputs share one schema. Human-readable terminal rendering is a presentation layer.

## Implementation boundary

Python is the initial implementation language. It owns:

- FastAPI, Pydantic, SQLAlchemy, and pytest adapters
- Scenario validation
- Policy resolution
- Working-view and receipt schemas
- CLI and MCP adapters

A native runner is optional and deferred. It may later own measured hot paths such as HTTP/TCP connection handling, fault injection, high-concurrency execution, or high-volume event matching. No native project should exist until profiling demonstrates that the Python runner misses an explicit performance target.

The runner protocol must be versioned before a native runner exists. If a native runner is introduced, individual packets must not call back into Python.

## Week-one delivery boundary

Week one completes one observable vertical slice:

1. Read one FastAPI workspace.
2. Find one route and its request and response schemas.
3. Produce a `backend_map` working view.
4. Run one HTTP proof against localhost.
5. Archive the full transcript and return a compact receipt.
6. Return a cache reference when the same read-only request repeats against the same source hash.

Database, authorization, migrations, outbound APIs, and TCP faults remain later proof packs. Week one must not claim support for them.

## Non-goals

- No terminal emulator
- No general-purpose coding agent
- No model calls inside the Keiko core
- No production traffic capture
- No general DAST or full API-testing platform
- No course copy or student personas in the product
- No long natural-language report in place of machine-readable evidence

## Evaluation contract

The evaluation unit is the combination of model, host harness, Keiko version, tool contract, and policy. A model name alone is not a solver identity.

Every evaluation fixes and records:

- Task cohort
- Model and host-harness versions
- Keiko version and resolved-config digest
- Tool interface
- Context policy
- Execution and time budgets
- Success oracle
- Receipt-selection rule

The first evaluation tracks:

- Complete-proof pass rate
- Cases where `inconclusive` is incorrectly reported as `passed`
- Reduction in repeated read-only tool output
- Repeated attempts with the same failure state
- Agreement between agent completion claims and receipt status

## Design sources

- [Same Model, Different Harness: Different Coding-Agent Results](https://arxiv.org/html/2608.26218)
- [Yuj coding-agent harness](https://github.com/sydches/yuj)
- [OpenAI Harness engineering](https://openai.com/index/harness-engineering/)
- [OpenAI MCP server contract](https://developers.openai.com/plugins/concepts/mcp-server)
