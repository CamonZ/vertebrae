#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

mode=${1:-model}
everystate=$(scripts/install-everystate.sh)

check_model() {
  "$everystate" -json -config "$1" verification/sacrum-realtime/RealtimeReconnect.tla
}

run_model_checks() {
  check_model verification/sacrum-realtime/RealtimeReconnect.cfg

  local status=0
  local result
  result=$(check_model verification/sacrum-realtime/RealtimeReconnectBroken.cfg) || status=$?
  if [[ $status != 12 ]]; then
    echo "Expected the broken RealtimeReconnect model to violate an invariant, got status $status: $result" >&2
    exit 1
  fi

  python3 -c '
import json, sys
failure = json.load(sys.stdin)
allowed = {"NoStaleEventLeak"}
if failure["status"] != "invariant" or failure["name"] not in allowed:
    sys.exit(f"Unexpected counterexample: {failure}")
name = failure["name"]
print(f"Broken RealtimeReconnect model violated {name} as expected")
' <<< "$result"
}

run_conformance() {
  local rust_driver=${VTB_RUST_DRIVER:-forge}
  local traces_dir="$repo_root/target/verification/traces/sacrum-realtime"
  mkdir -p "$traces_dir"
  VTB_REALTIME_TRACES="$traces_dir" "$rust_driver" test --locked -p vertebrae-sacrum-realtime --test reconnect_conformance
  for scenario in project_switch_drops_stale_frame disconnect_reconnect_resync bounded_backoff_and_shutdown; do
    "$everystate" conform \
      -config verification/sacrum-realtime/RealtimeReconnect.cfg \
      -trace "$traces_dir/$scenario.jsonl" \
      verification/sacrum-realtime/RealtimeReconnect.tla
  done
}

case "$mode" in
  model) run_model_checks ;;
  --conform) run_conformance ;;
  --all) run_model_checks; run_conformance ;;
  *) echo "Usage: $0 [model|--conform|--all]" >&2; exit 2 ;;
esac
