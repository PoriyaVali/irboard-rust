#!/usr/bin/env bash
# Assemble a Linux runtime from pinned web assets, without PHP or local data.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked
out=$(realpath -m "${1:-target/irboard-rust-linux.zip}")
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
root="$stage/irboard-rust"
mkdir -p "$root/legacy" "$(dirname "$out")"
install -m755 target/release/irboard-rust "$root/"
install -m755 scripts/panel scripts/inventory-key "$root/"
cp README.md LICENSE guest.example.json "$root/"
cp scripts/export.sql "$root/"
rev=$(git rev-parse HEAD:legacy)
git -C legacy archive "$rev" LICENSE public/fonts public/theme/default/assets resources/rules/default.dm-app.json | tar -xf - -C "$root/legacy"
(cd "$stage" && zip -qr runtime.zip irboard-rust)
unzip -tq "$stage/runtime.zip"
mv "$stage/runtime.zip" "$out"
