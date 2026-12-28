#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

mode=${1:-model}
everystate=$(scripts/install-everystate.sh)

check_model() {
  "$everystate" -json -config "$1" verification/local-backend/LocalBackendLifecycle.tla
}

run_model_checks() {
  check_model verification/local-backend/LocalBackendLifecycle.cfg

  local status=0
  local result
  result=$(check_model verification/local-backend/LocalBackendLifecycleBroken.cfg) || status=$?
  if [[ $status != 12 ]]; then
    echo "Expected the broken LocalBackendLifecycle model to violate an invariant, got status $status: $result" >&2
    exit 1
  fi

  python3 -c '
import json, sys
failure = json.load(sys.stdin)
allowed = {"NoConcurrentOperations", "NoStorageDeleteDuringStart"}
if failure["status"] != "invariant" or failure["name"] not in allowed:
    sys.exit(f"Unexpected counterexample: {failure}")
name = failure["name"]
print(f"Broken LocalBackendLifecycle model violated {name} as expected")
' <<< "$result"
}

run_conformance() {
  local rust_driver=${VTB_RUST_DRIVER:-forge}
  local traces_dir="$repo_root/target/verification/traces/local-backend"
  mkdir -p "$traces_dir"
  VTB_LOCAL_BACKEND_TRACES="$traces_dir" "$rust_driver" test --locked -p vertebrae-local-backend --test lifecycle_conformance
  for scenario in fresh_boot_and_idempotent_stop legacy_migration_and_reset crash_recovery_and_concurrent_rejection; do
    "$everystate" conform \
      -config verification/local-backend/LocalBackendLifecycle.cfg \
      -trace "$traces_dir/$scenario.jsonl" \
      verification/local-backend/LocalBackendLifecycle.tla
  done
}

case "$mode" in
  model) run_model_checks ;;
  --conform) run_conformance ;;
  --all) run_model_checks; run_conformance ;;
  *) echo "Usage: $0 [model|--conform|--all]" >&2; exit 2 ;;
esac
