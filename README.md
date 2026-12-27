<!-- rikai-logo -->
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/keiko-dark.svg">
    <img src="assets/keiko.svg" alt="Keiko" width="96" height="96">
  </picture>
</p>

# Keiko

Keiko checks whether a server fix passes the same tests that exposed the bug.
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
