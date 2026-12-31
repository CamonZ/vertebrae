#!/usr/bin/env bash
# Check the registration retry model, its negative controls, and the traces
# that the GUI tests record from production TypeScript.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../crates/gui/src/machineSetup/model"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

checker=$(../../../../../scripts/install-everystate.sh)

"$checker" -json -config RegistrationRetry.cfg RegistrationRetry.tla
echo "RegistrationRetry: ok"

while read -r switch invariant; do
  config="$work/$switch.cfg"
  sed "s/$switch = TRUE/$switch = FALSE/; s/^INVARIANTS .*/INVARIANTS $invariant/" RegistrationRetry.cfg > "$config"

  status=0
  result=$("$checker" -json -config "$config" RegistrationRetry.tla) || status=$?
  if [[ $status != 12 || $result != *"\"name\":\"$invariant\""* ]]; then
    echo "$switch=FALSE: expected a $invariant violation but got $status: $result" >&2
    exit 1
  fi
  echo "$switch=FALSE: violates $invariant"
done <<'CONTROLS'
Track Retried
Compare AtMostOne
Hold NotNeedless
Recheck Honest
CONTROLS

for trace in traces/*.jsonl; do
  "$checker" conform -json -config RegistrationRetry.cfg -trace "$trace" RegistrationRetry.tla
  echo "$trace: ok"
done

# Recorded from production with the Recheck guard removed.
status=0
result=$("$checker" conform -json -config RegistrationRetry.cfg \
  -trace counterexamples/token-replaced-while-registering.jsonl RegistrationRetry.tla) || status=$?
if [[ $status != 20 ]]; then
  echo "counterexample: expected no match but got $status: $result" >&2
  exit 1
fi
echo "counterexample: rejected"
