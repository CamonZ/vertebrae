#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

mode=${1:-model}
everystate=$(scripts/install-everystate.sh)

check_model() {
  "$everystate" -json -config "$1" verification/stream-cursor/StreamCursor.tla
}

run_model_checks() {
  check_model verification/stream-cursor/StreamCursor.cfg

  local status=0
  local result
  result=$(check_model verification/stream-cursor/StreamCursorBroken.cfg) || status=$?
  if [[ $status != 12 ]]; then
    echo "Expected the broken model to violate OverflowTriggersResnapshot, got status $status: $result" >&2
    exit 1
  fi

  python3 -c '
import json, sys
failure = json.load(sys.stdin)
if failure["status"] != "invariant" or failure["name"] != "OverflowTriggersResnapshot":
    sys.exit(f"Unexpected counterexample: {failure}")
print("Broken StreamCursor model violated OverflowTriggersResnapshot as expected")
' <<< "$result"
}

run_conformance() {
  local rust_driver=${VTB_RUST_DRIVER:-forge}
  local trace_file="$repo_root/target/verification/traces/stream-cursor-trace.jsonl"
  mkdir -p "$(dirname "$trace_file")"
  VTB_STREAM_CURSOR_TRACE="$trace_file" "$rust_driver" test --locked -p vertebrae-chat-runtime --test stream_and_catalog_conformance stream_cursor_overflow_and_epoch_change_trace
  "$everystate" conform -config verification/stream-cursor/StreamCursor.cfg -trace "$trace_file" verification/stream-cursor/StreamCursor.tla
}

case "$mode" in
  model) run_model_checks ;;
  --conform) run_conformance ;;
  --all) run_model_checks; run_conformance ;;
  *) echo "Usage: $0 [model|--conform|--all]" >&2; exit 2 ;;
esac
