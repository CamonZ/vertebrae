#!/usr/bin/env bash
# Check the project checkout model and a negative control for each guard.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
checker=$(scripts/install-everystate.sh)
cd crates/daemon/model

control=$(mktemp)
trap 'rm -f "$control"' EXIT

"$checker" -json -config ProjectCheckout.cfg ProjectCheckout.tla
echo "ProjectCheckout: ok"

while read -r switch invariant; do
  sed "s/$switch = TRUE/$switch = FALSE/; s/^INVARIANTS .*/INVARIANTS $invariant/" ProjectCheckout.cfg > "$control"

  status=0
  result=$("$checker" -json -config "$control" ProjectCheckout.tla) || status=$?
  if [[ $status != 12 || $result != *"\"name\":\"$invariant\""* ]]; then
    echo "$switch=FALSE: expected a $invariant violation but got $status: $result" >&2
    exit 1
  fi
  echo "$switch=FALSE: violates $invariant"
done <<'CONTROLS'
CheckExecute EveryStepHasACheckout
WaitForSteps NoStepIsAbandoned
CONTROLS
