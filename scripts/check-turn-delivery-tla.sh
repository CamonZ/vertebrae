#!/usr/bin/env bash
set -euo pipefail

everystate=$(scripts/install-everystate.sh)
cd verification/turn-delivery

check_model() {
  "$everystate" -json -config "$1" TurnDelivery.tla
}

check_model TurnDelivery.cfg

status=0
result=$(check_model TurnDeliveryBroken.cfg) || status=$?
if [[ $status != 12 ]]; then
  echo "Expected the broken model to violate DispatchedAtMostOnce, got status $status: $result" >&2
  exit 1
fi

python3 -c '
import json, sys

failure = json.load(sys.stdin)
if failure["status"] != "invariant" or failure["name"] != "DispatchedAtMostOnce":
    sys.exit(f"Unexpected counterexample: {failure}")
print("Broken TurnDelivery model violated DispatchedAtMostOnce as expected")
' <<< "$result"
python3 ../../scripts/check-lifecycle.py

status=0
result=$(check_model TurnDeliveryStuck.cfg) || status=$?
[[ $status == 13 ]]
python3 -c '
import json, sys
failure = json.load(sys.stdin)
if failure["status"] != "liveness" or failure["name"] != "Progress" or not failure["trace"]:
    sys.exit(f"Unexpected counterexample: {failure}")
print("Disabling recovery violated Progress as expected")
' <<< "$result"
