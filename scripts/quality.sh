#!/bin/sh
set -eu
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --locked --example agy_review
if grep -En '(^|[^[:alnum:]_])(sorry|admit|axiom)([^[:alnum:]_]|$)' proof/Completion.lean; then
    echo "Complete the proof before release." >&2
    exit 1
fi
PATH="$HOME/.elan/bin:$PATH" lean -DwarningAsError=true proof/Completion.lean
cargo build --locked --release
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bin="${CARGO_TARGET_DIR:-target}/release/keiko"
"$bin" check --require-rule native --json
"$bin" self-check --run-dir "$work/fixture" --json
test -s "$work/fixture/trace/session.json"
for phase in 001 002 003 004; do
    test -s "$work/fixture/trace/call-$phase.jsonl"
done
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
code=0
echo 'Minor gap. 4.00% -> 4.87% exceeded Gate 8 <= 0.50 pp. 3/30 to 0/27.' |
    "$bin" audit-report --json > "$work/screen.json" || code=$?
test "$code" = 2
grep -q 'reported_limit_exceeded' "$work/screen.json"
grep -q 'possible_post_selection' "$work/screen.json"
