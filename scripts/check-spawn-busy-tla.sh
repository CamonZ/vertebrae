#!/usr/bin/env bash
set -euo pipefail

everystate=$(scripts/install-everystate.sh)
cd crates/daemon/model

echo "==> Checking SpawnBusy.tla (cores launch the built binary)"
"$everystate" -json -config SpawnBusy.cfg SpawnBusy.tla

copying=$(mktemp)
trap 'rm -f "$copying"' EXIT
sed 's/Copies = FALSE/Copies = TRUE/' SpawnBusy.cfg > "$copying"

status=0
result=$("$everystate" -json -config "$copying" SpawnBusy.tla) || status=$?
if [[ $status != 12 ]]; then
  echo "Expected launched copies to violate NoLaunchIsBusy, got status $status: $result" >&2
  exit 1
fi

python3 -c '
import json, sys
failure = json.load(sys.stdin)
if failure["status"] != "invariant" or failure["name"] != "NoLaunchIsBusy":
    sys.exit(f"Unexpected counterexample: {failure}")
print("Launched copies violated NoLaunchIsBusy as expected")
' <<< "$result"
