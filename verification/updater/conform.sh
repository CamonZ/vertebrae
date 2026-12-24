#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# Preserve crate-private access without changing the shipped installer.
cp -R ../../crates/installer/src "$tmp/"
cp ../../Cargo.lock "$tmp/"
sed '/^\[lints\]/,$d' ../../crates/installer/Cargo.toml > "$tmp/Cargo.toml"
cp faults.rs "$tmp/src/faults.rs"
printf '\n#[cfg(test)] mod faults;\n' >> "$tmp/src/lib.rs"
(cd "$tmp" && forge test --lib faults::isolated_update_faults -- --exact)
npx --yes everystate@0.4.13 conform -config Trace.cfg -trace "$tmp/incident.jsonl" Incident.tla
