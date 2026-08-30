<!-- rikai-logo -->
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" alt="RikaiDev" width="96" height="96">
  </picture>
</p>

# Keiko — the backend state harness for coding agents

**Keiko maps backend state, runs authorized proofs, and returns compact receipts
tied to the exact workspace revision.**

*Keiko means deliberate practice: repeat an action, observe the result, correct
the form, and practice again. Applied to backend work, a change is not complete
because an agent says so. It is complete when the required proof passes against
that revision.*

Codex, Yuj, Claude Code, and other coding-agent harnesses already own the model,
conversation, context, tools, approvals, and session lifecycle. Keiko does not
replace them. It gives them a backend-specific state and evidence layer through
CLI, MCP, and CI interfaces.

![license](https://img.shields.io/badge/license-MIT-1F1C17)
![status](https://img.shields.io/badge/status-architecture%20phase-B23A28)
![interfaces](https://img.shields.io/badge/interfaces-CLI%20%7C%20MCP%20%7C%20CI-6B655A)

> **Architecture phase.** Keiko is not installable yet. The previous Rust
> prototype has been retired, and the first Python vertical slice has not been
> implemented. There is currently no valid `cargo`, `pip`, or package-manager
> install command.

---

## What Keiko owns

| Host coding-agent harness | Keiko backend domain harness |
|---|---|
| Model and conversation | Backend map and proof plan |
| Context and session lifecycle | Policy and authorized scenarios |
| Tool dispatch and approval UI | Evidence archive and working view |
| Repository edits | Detector, intervention, and receipt |

The host decides what action to request. Keiko decides whether the request is
authorized, records what actually happened, and reports whether the evidence
passed, failed, remained inconclusive, or was blocked.

## The proof loop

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

Full HTTP, TCP, database, and test output stays in an evidence archive. The
model receives a short, typed working view with a receipt reference instead of
the same raw logs on every turn.

## Planned interfaces

Every interface will call the same application service and return the same
result schema.

| Interface | Consumer | Role |
|---|---|---|
| `keiko` CLI | Engineers and CI | Human-readable output and automation |
| Keiko MCP server | Coding-agent harnesses | Typed tools and compact results |
| Receipt files | CI and reviewers | Revision-bound evidence and audit history |

Keiko core will not call a language model to summarize evidence or decide
whether a proof passed.

## First vertical slice

The first implementation will prove one narrow path:

1. Read one FastAPI workspace.
2. Find one route and its request and response schemas.
3. Produce a compact backend map.
4. Run one HTTP proof against localhost.
5. Archive the full transcript.
6. Return a receipt tied to the workspace hash.

Database, authorization, migrations, outbound APIs, and TCP fault injection
remain later proof packs. They are part of the architecture, not current
features.

## Architecture

- [Harness contract](docs/architecture/harness-contract.md)
- [Interactive architecture diagram](docs/architecture/harness.html)
- [Archify diagram source](docs/architecture/harness.architecture.json)

## License

[MIT](LICENSE)
