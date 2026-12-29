#!/bin/sh
set -eu
bin="${CARGO_TARGET_DIR:-target}/release/keiko"
dest="$HOME/.local/bin"
mkdir -p "$dest"
test ! -d "$dest/keiko"
stage=$(mktemp "$dest/.keiko.XXXXXXXX")
trap 'rm -f "$stage"' EXIT
install -m 755 "$bin" "$stage"
cmp "$bin" "$stage"
mv -f "$stage" "$dest/keiko"
cmp "$bin" "$dest/keiko"
