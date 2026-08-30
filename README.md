# Keiko

<p align="center">
  <img src="assets/logo.svg" width="220" alt="Keiko">
</p>

<p align="center">
  <strong>Practice changes. Prove behavior.</strong>
</p>

Keiko is a backend state harness for coding agents.

A coding agent can read files, edit source code, and run commands. Keiko gives that work a backend-specific proof loop: map the system, identify the required evidence, execute an authorized scenario, and return a receipt tied to the exact workspace revision.

Keiko does not replace Codex, Yuj, Claude Code, or another host harness. It gives those harnesses a shared backend state layer through CLI, MCP, and CI interfaces.

## The Keiko loop

```text
Observe
  -> Plan proof
  -> Authorize
  -> Execute
  -> Record evidence
  -> Render a compact working view
  -> Intervene or finish
```

Full HTTP, TCP, database, and test evidence stays in an archive. The coding agent receives a compact, typed view with a receipt reference instead of repeated raw logs.

## Architecture

- [Harness contract](docs/architecture/harness-contract.md)
- [Interactive architecture diagram](docs/architecture/harness.html)
- [Archify diagram source](docs/architecture/harness.architecture.json)

## Status

Keiko is in architecture definition. The previous Rust prototype has been retired, and no installable implementation is currently provided.

The first planned vertical slice is intentionally narrow:

1. Read one FastAPI workspace.
2. Map one route and its request and response schemas.
3. Run one HTTP proof against localhost.
4. Archive the full transcript.
5. Return a compact receipt.

Database, authorization, migrations, outbound APIs, and TCP fault injection remain later proof packs.

## Name

Keiko comes from the Japanese idea of deliberate practice: repeat an action, observe the result, correct the form, and practice again. The name describes the product loop, not a human assistant persona.

## License

[MIT](LICENSE)
