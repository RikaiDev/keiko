# VS-002 — Verify a local HTTP fix

| Milestone | Status | Boundary |
|---|---|---|
| VS-002 | Implemented | Local HTTP verification and regression rules |

## Save a regression rule

Run the [local example](../../README.md#try-it) to produce two receipts.
In your own project, use a contract with one to 32 uniquely named cases.

```json
{"cases":[{"name":"health","method":"GET","path":"/health","status":200}]}
```

Run this command in the project where you want to enforce the rule.

```sh
keiko verify-fix before.json after.json --save-rule availability
```

Keiko checks that the first run failed and the second passed every original case in order.
The second receipt must reference the first receipt's hash.
Keiko saves only the previously failing cases to `.keiko/rules/availability.json`.
Review and commit that file. Keiko refuses to overwrite existing rules or receipts.

## Enforce the rule

Every `http-runtime` run loads all JSON rules under the selected workspace's `.keiko/rules` directory.
The workspace defaults to the current directory. Use `--cwd` to select another one.
Changing a required name, method, path or status blocks startup.
Use `--require-fix` to pin the complete ordered contract for a particular correction.

Pass a trusted server command last. Keiko supplies `HOST=127.0.0.1`, `PORT` and `PATH`.
The server runs with your operating system permissions.
Keiko waits up to five seconds for startup and checks each response header within two seconds.
The checks compare status codes only.

## Interpret the result

| Exit | Meaning |
|---|---|
| 0 | Every required check passed |
| 1 | At least one HTTP status differed |
| 2 | Input, execution or evidence blocked verification |

Use `--json` before `--command` for compact output.
Each receipt records the ordered cases, observed statuses, optional source hash and a SHA-256 checksum.
Keep the original receipts in trusted storage. A checksum alone cannot authenticate the author.

## Acceptance

The native tests reject missing cases, weaker expectations, edited receipts and unrelated successful runs.
The project rule in [health.json](../../.keiko/rules/health.json) also guards Keiko's own example.
