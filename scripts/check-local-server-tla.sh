#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
mode=${1:-model}

run_everystate() {
  if command -v everystate >/dev/null 2>&1; then
    everystate "$@"
  else
    npx --yes everystate@0.4.13 "$@"
  fi
}

run_model_checks() {
  cd "$repo_root/crates/daemon/model"
  config=$(mktemp)
  trap 'rm -f "${config:-}"' EXIT

  echo "==> Checking LocalServerAuth.tla (valid config)"
  run_everystate -json -config LocalServerAuth.cfg LocalServerAuth.tla

  assert_violation() {
    local sed_expr=$1
    local expected_invariant=$2
    sed "$sed_expr" LocalServerAuth.cfg > "$config"
    local status=0
    local result
    result=$(run_everystate -json -config "$config" LocalServerAuth.tla) || status=$?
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

  assert_violation 's/RequireBearerAuth = TRUE/RequireBearerAuth = FALSE/' NoUnauthAccess
  assert_violation 's/RequireOriginCheck = TRUE/RequireOriginCheck = FALSE/' NoCrossOriginAccess
  assert_violation 's/ClearConnsOnShutdown = TRUE/ClearConnsOnShutdown = FALSE/' NoDeliveryAfterShutdown
}

run_conformance() {
  local rust_driver=${VTB_RUST_DRIVER:-forge}
  local traces_dir="$repo_root/target/verification/traces/local-server"
  mkdir -p "$traces_dir"
  VTB_LOCAL_SERVER_TRACES="$traces_dir" "$rust_driver" test --locked -p vertebrae-daemon --test local_server_conformance
  for scenario in authenticated_multiplex_and_shutdown rejects_stale_token_and_bad_origin live_server_http_and_ws_trace_conforms_to_model; do
    run_everystate conform \
      -config "$repo_root/crates/daemon/model/LocalServerAuth.cfg" \
      -trace "$traces_dir/$scenario.jsonl" \
      "$repo_root/crates/daemon/model/LocalServerAuth.tla"
  done
}

case "$mode" in
  model) run_model_checks ;;
  --conform) run_conformance ;;
  --all) run_model_checks; run_conformance ;;
  *) echo "Usage: $0 [model|--conform|--all]" >&2; exit 2 ;;
esac
