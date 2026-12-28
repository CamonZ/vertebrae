#!/usr/bin/env bash
set -euo pipefail

everystate=$(scripts/install-everystate.sh)
cd crates/gui/src/chat/model
config=$(mktemp)
trap 'rm -f "$config"' EXIT

check_window() {
  "$everystate" -json -config "$1" HistoryWindow.tla
}

check_window HistoryWindow.cfg

sed 's/Guard = TRUE/Guard = FALSE/' HistoryWindow.cfg > "$config"
status=0
result=$(check_window "$config") || status=$?
if [[ $status != 12 ]]; then
  echo "Expected the unguarded model to violate Fresh, got status $status: $result" >&2
  exit 1
fi

python3 -c '
import json, sys

failure = json.load(sys.stdin)
if failure["status"] != "invariant" or failure["name"] != "Fresh":
    sys.exit(f"Unexpected counterexample: {failure}")
print("Unguarded model violated Fresh as expected")
' <<< "$result"
