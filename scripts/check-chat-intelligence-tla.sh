#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

mode=${1:-model}
everystate=$(scripts/install-everystate.sh)

check_model() {
  "$everystate" -json -config "$1" verification/chat-intelligence/ClassifierSubscriber.tla
}

run_model_checks() {
  check_model verification/chat-intelligence/ClassifierSubscriber.cfg

  local status=0
  local result
  result=$(check_model verification/chat-intelligence/ClassifierSubscriberBroken.cfg) || status=$?
  if [[ $status != 12 ]]; then
    echo "Expected the broken ClassifierSubscriber model to violate an invariant, got status $status: $result" >&2
    exit 1
  fi

  python3 -c '
import json, sys
failure = json.load(sys.stdin)
allowed = {"NoStaleOverwrite", "NoWriteAfterClose", "BoundedInFlight"}
if failure["status"] != "invariant" or failure["name"] not in allowed:
    sys.exit(f"Unexpected counterexample: {failure}")
name = failure["name"]
print(f"Broken ClassifierSubscriber model violated {name} as expected")
' <<< "$result"
}

run_conformance() {
  local rust_driver=${VTB_RUST_DRIVER:-forge}
  local traces_dir="$repo_root/target/verification/traces/chat-intelligence"
  mkdir -p "$traces_dir"
  VTB_CHAT_INTELLIGENCE_TRACES="$traces_dir" "$rust_driver" test --locked -p vertebrae-chat-intelligence --test classifier_conformance
  for scenario in stale_turn_superseded_and_newer_commits manual_override_fences_in_flight_inference session_close_cancels_with_zero_writes_after_close; do
    "$everystate" conform \
      -config verification/chat-intelligence/ClassifierSubscriber.cfg \
      -trace "$traces_dir/$scenario.jsonl" \
      verification/chat-intelligence/ClassifierSubscriber.tla
  done
}

case "$mode" in
  model) run_model_checks ;;
  --conform) run_conformance ;;
  --all) run_model_checks; run_conformance ;;
  *) echo "Usage: $0 [model|--conform|--all]" >&2; exit 2 ;;
esac
