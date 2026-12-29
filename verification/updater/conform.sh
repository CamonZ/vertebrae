#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
repo_root=$(cd ../.. && pwd)
rust_driver=${VTB_RUST_DRIVER:-forge}
everystate=$("$repo_root/scripts/install-everystate.sh")

# 1. Existing Incident.tla trace conformance against macOS launchd parser/retry/lock paths.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# Keep the relative path to the installer's dev-only path dependency. The copies
# have no workspace, so neither can inherit its lints.
mkdir "$tmp/installer"
cp -R ../../crates/test-executables "$tmp/"
cp -R ../../crates/installer/src "$tmp/installer/"
# Unit tests embed these files.
mkdir "$tmp/installer/tests"
cp -R ../../crates/installer/tests/fixtures "$tmp/installer/tests/"
cp ../../Cargo.lock "$tmp/installer/"
for crate in installer test-executables; do
  sed '/^\[lints\]/,$d' "../../crates/$crate/Cargo.toml" > "$tmp/$crate/Cargo.toml"
done
cp faults.rs "$tmp/installer/src/faults.rs"
printf '\n#[cfg(test)] mod faults;\n' >> "$tmp/installer/src/lib.rs"
(cd "$tmp/installer" && "$rust_driver" test --lib faults::isolated_update_faults -- --exact)
"$everystate" conform -config Trace.cfg -trace "$tmp/installer/incident.jsonl" Incident.tla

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

# 3. Upgrade.tla trace conformance of updates across protocols and schemas,
# with a crash at every instrumented point.
VTB_UPDATER_TRACES="$tmp" "$rust_driver" test --locked -p vertebrae-daemon --test updater_upgrade_conformance
export everystate tmp
count=$(find "$tmp/upgrade" -name '*.jsonl' | wc -l | tr -d ' ')
[[ "$count" -gt 200 ]] || { echo "Only $count upgrade traces" >&2; exit 1; }
find "$tmp/upgrade" -name '*.jsonl' -print0 | xargs -0 -P 8 -n 1 bash -c '
  "$everystate" conform -config Upgrade.cfg -trace "$0" Upgrade.tla > "$0.out" 2>&1 ||
    { echo "$0"; cat "$0.out"; exit 1; }'
echo "$count upgrade traces conform"
