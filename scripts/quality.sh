#!/bin/sh
set -eu
if find . -name .git -prune -o -name target -prune -o \( -name '*.py' -o -name '*.pyc' -o -name pyproject.toml -o -name uv.lock \) -print | grep .; then
    echo "Keep the native distribution free of Python sources and packaging." >&2
    exit 1
fi
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
if grep -En '(^|[^[:alnum:]_])(sorry|admit|axiom)([^[:alnum:]_]|$)' proof/Completion.lean; then
    echo "Complete the proof before release." >&2
    exit 1
fi
PATH="$HOME/.elan/bin:$PATH" lean -DwarningAsError=true proof/Completion.lean
cargo build --locked --release
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bin="${CARGO_TARGET_DIR:-target}/release/keiko"
"$bin" self-check --run-dir "$work/fixture" --json
test -s "$work/fixture/session.json"
contract=.keiko/rules/health.json
code=0
"$bin" http-runtime --json --contract "$contract" --trace "$work/before.json" \
    --command "$bin" demo-server || code=$?
if [ "$code" != 1 ]; then
    echo "The unhealthy demo must fail the committed health rule with exit 1." >&2
    exit 1
fi
"$bin" http-runtime --json --contract "$contract" --require-fix "$work/before.json" \
    --trace "$work/after.json" --command "$bin" demo-server --healthy
"$bin" verify-fix --json "$work/before.json" "$work/after.json"
