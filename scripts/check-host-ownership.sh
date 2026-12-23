#!/usr/bin/env bash
set -euo pipefail

cd crates/daemon/model
config=$(mktemp)
trap 'rm -f "$config"' EXIT

run_everystate() {
  if command -v everystate >/dev/null 2>&1; then
    everystate -json -config "$1" HostOwnership.tla
  else
    npx --yes everystate@0.4.13 -json -config "$1" HostOwnership.tla
  fi
}

echo "==> Checking HostOwnership.tla (valid config)"
run_everystate HostOwnership.cfg

assert_violation() {
  local sed_expr=$1
  local expected_invariant=$2
  sed "$sed_expr" HostOwnership.cfg > "$config"
  local status=0
  local result
  result=$(run_everystate "$config") || status=$?
  if [[ $status != 12 ]]; then
    echo "Expected broken config ($sed_expr) to violate $expected_invariant, got status $status: $result" >&2
    exit 1
  fi
  python3 -c '
import json, sys
expected = sys.argv[1]
failure = json.load(sys.stdin)
if failure["status"] != "invariant" or failure["name"] != expected:
    sys.exit(f"Expected invariant {expected}, got: {failure}")
print(f"Broken config violated {expected} as expected")
' "$expected_invariant" <<< "$result"
}

assert_violation 's/LockGuard = TRUE/LockGuard = FALSE/' SingleWriter
assert_violation 's/RetireKillsLocalHost = FALSE/RetireKillsLocalHost = TRUE/' ChatSurvivesWorkflowRetirement
assert_violation 's/AllowWorkflowAfterRetire = FALSE/AllowWorkflowAfterRetire = TRUE/' NoWorkflowAfterRetirement
