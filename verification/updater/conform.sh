#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
repo_root=$(cd ../.. && pwd)
rust_driver=${VTB_RUST_DRIVER:-forge}
everystate=$("$repo_root/scripts/install-everystate.sh")

# 1. Existing Incident.tla trace conformance against macOS launchd parser/retry/lock paths.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp -R ../../crates/installer/src "$tmp/"
cp ../../Cargo.lock "$tmp/"
sed '/^\[lints\]/,$d' ../../crates/installer/Cargo.toml > "$tmp/Cargo.toml"
cp faults.rs "$tmp/src/faults.rs"
printf '\n#[cfg(test)] mod faults;\n' >> "$tmp/src/lib.rs"
(cd "$tmp" && "$rust_driver" test --lib faults::isolated_update_faults -- --exact)
"$everystate" conform -config Trace.cfg -trace "$tmp/incident.jsonl" Incident.tla

# 2. Production Recovery.tla trace conformance against crates/installer update state machine.
traces_dir="$repo_root/target/verification/traces/updater"
mkdir -p "$traces_dir"
VTB_UPDATER_TRACES="$traces_dir" "$rust_driver" test --locked -p vertebrae-installer --test recovery_conformance
for scenario in ok lwcr daemon_crash rollback failed_rollback reboot_reserved stale unsigned unapproved active unknown disabled disk production_orchestrator production_orchestrator_rollback; do
  "$everystate" conform \
    -config Recovery.cfg \
    -trace "$traces_dir/$scenario.jsonl" \
    Recovery.tla
done
