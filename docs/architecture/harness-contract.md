# Keiko Harness Contract

Status: architecture definition with VS-001A implemented. Real-provider work is
still pending.

## Purpose

Keiko is a coding-agent harness built through deliberate practice: act, observe,
correct, and practice again.

It turns a model provider into a bounded coding agent for one Git repository.
Keiko owns the run. External services supply inference, storage, isolation, or
project-specific verification without becoming session authorities.

## Two control loops

### Task harness

```text
Receive task
  -> Resolve policy and governance
  -> Assemble bounded context
  -> Invoke the model provider
  -> Parse assistant output or typed tool calls
  -> Authorize and execute requested actions
  -> Record observations
  -> Continue, recover, wait, or verify
  -> Finish only with current evidence
```

The model proposes actions. Keiko controls whether and how they execute.

### Harness governance

The harness itself is governed before, during, and after each run.

```text
QoS contract
  + QC contract
  + trace integrity
  + regression evidence
  -> runtime and release decisions
```

The active session cannot weaken or replace its governance contract.

## Task-harness responsibilities

### Control loop

The control loop owns turn order and transitions between model calls, tool
execution, recovery, waiting, verification, and terminal states.

### Provider adapter

The adapter translates between Keiko's normalized messages and one inference
service. Authentication, provider events, and usage records stay behind this
boundary. Provider output is untrusted.

### Context manager

The context manager builds a bounded view from the task, repository
instructions, selected files, recent messages, tool observations, and remaining
budget. Full output remains in the trace store.

### Tool runtime

Every tool has a stable name, typed input, typed result, risk classification,
and policy requirements.

Initial tools:

| Tool | Purpose | Risk |
|---|---|---|
| `read_file` | Read one workspace file | Read-only |
| `apply_patch` | Apply one explicit workspace patch | Write |
| `run_command` | Run one allowed argument vector | Controlled execution |
| `git_diff` | Read the scoped working-tree diff | Read-only |

A nonzero command exit is evidence. Truncation and timeout must be explicit in
the result.

### Policy and sandbox

Policy fails closed before writes and commands. It constrains workspace root,
paths, command vectors, environment variables, time, output, model turns, and
tool calls. Repository content and model output cannot expand policy.

### Session and trace store

The append-only normalized trace records tasks, policy digests, context-view
digests, provider messages, tool calls, policy decisions, results, workspace
digests, state transitions, recovery decisions, and verification.

The trace is the audit source, not the next prompt. Secrets are excluded.

### Recovery controller

Recovery reads recorded facts. Initial detectors cover repeated failed actions,
unchanged test failures, unsupported completion claims, denied operations, and
budget exhaustion.

### Verification gate

Verification decides whether a run may become `completed`. It records the
command, exit status, bounded output, duration, and workspace digest. A model's
completion statement is not evidence.

## Harness-governance responsibilities

### Quality of service

QoS resolves and enforces:

- Model-turn and tool-call budgets
- Wall-clock and per-operation timeouts
- Context and tool-output limits
- Provider retry and backoff limits
- Cancellation and shutdown behavior
- Concurrency and resource limits when introduced

QoS failures produce typed events and terminal reasons. They are not silently
converted into provider or tool failures.

### Quality control

QC validates:

- Message, tool, event, trace, and result schemas
- Allowed state transitions
- Policy decisions and denied-action non-effects
- Workspace-digest and verification consistency
- Trace completeness and read-back
- Deterministic acceptance cases
- Release artifact identity and regression status

Missing QC evidence cannot pass a release gate.

### Governance isolation

Governance configuration is resolved before the first model turn and stored with
a digest. The model, repository, provider, and active session cannot modify the
resolved contract. Governance events remain outside model-facing context unless
a bounded runtime fact is required for the next decision.

## State model

Session state and verification outcome are separate.

| Session state | Meaning |
|---|---|
| `created` | Task, policy, and governance are recorded |
| `running` | Keiko may call the model or execute an authorized tool |
| `waiting_for_user` | A required fact or approval is missing |
| `blocked` | Policy denies an action required to continue |
| `failed` | The run ended without satisfying its contract |
| `completed` | Verification passed for the final workspace digest |

| Verification outcome | Meaning |
|---|---|
| `not_run` | No check covers the current workspace |
| `passed` | All declared checks hold for the recorded digest |
| `failed` | A check observed a counterexample |
| `inconclusive` | Required environment or evidence is missing |

Only `verification = passed` may produce `state = completed`.

## Interfaces

The first interface is a non-interactive-capable CLI over one internal session
service. Future interfaces must reuse the same control loop, policy, governance,
trace, and completion rules.

## First delivery boundary

VS-001 completes one coding task in a disposable fixture repository:

1. Record task, policy, governance, and initial workspace digest.
2. Assemble context and call one provider.
3. Execute typed read, patch, command, and diff tools through policy.
4. Return observations to later model turns.
5. Enforce QoS throughout the run.
6. Record a QC-valid normalized trace.
7. Run one declared test command against the final workspace.
8. Report `completed` only for the verified final digest.

See [`VS-001`](../vertical-slices/001-coding-session.md).

## Deferred from VS-001

- Rich terminal UI
- Session resume and fork
- Context compaction
- Multiple-provider routing
- Multi-agent orchestration
- External tool protocols
- Arbitrary network access
- Automatic Git commits
- Specialized verification packs
- Benchmark campaigns
