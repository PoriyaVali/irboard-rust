#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --release --locked
export BIN=target/release/irboard-rust
for suite in smoke native admin nodes email_flow telegram cards rewards catalog products admin_ui store_ui migration; do
    python3 "tests/$suite.py" -v
done
