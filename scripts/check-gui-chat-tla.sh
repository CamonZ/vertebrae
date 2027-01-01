#!/usr/bin/env bash
# Checks the GUI chat models, their negative controls, and whether runs of the
# production store and hooks are behaviours of those models.
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
models="$repo_root/crates/gui/src/chat/model"
traces="$repo_root/target/verification/traces/gui-chat"
config=$(mktemp)
trap 'rm -f "$config"' EXIT

checker=$("$repo_root/scripts/install-everystate.sh")
everystate() {
  "$checker" "$@"
}

expect_violation() {
  local model=$1 guard=$2 invariant=$3 status=0 result
  sed "s/$guard = TRUE/$guard = FALSE/" "$models/$model.cfg" > "$config"
  result=$(everystate -json -config "$config" "$models/$model.tla") || status=$?
  if [[ $status != 12 || $result != *"\"name\":\"$invariant\""* ]]; then
    echo "Expected $model without $guard to violate $invariant, got status $status: $result" >&2
    exit 1
  fi
  echo "$model without $guard violated $invariant as expected"
}

conform() {
  local model=$1 trace=$2
  everystate conform -json -config "$models/$model.cfg" -trace "$trace" "$models/$model.tla"
}

for model in GateResolve GateSync StreamFinal RunNavigation; do
  everystate -json -config "$models/$model.cfg" "$models/$model.tla"
done

expect_violation GateResolve JoinPending ResolveReusesChat
expect_violation GateResolve FenceEvents ClosedStaysClosed
expect_violation GateSync LatestWins SettlesOnRun
expect_violation StreamFinal KeepFirstFinal OneMessagePerItem
expect_violation RunNavigation Replace Landed
expect_violation RunNavigation Exact Selected

rm -rf "$traces"
(cd "$repo_root/crates/gui" && VTB_GUI_TRACES="$traces" bun run --bun test \
  src/hooks/gateResolve.conformance.test.ts \
  src/hooks/gateSync.conformance.test.ts \
  src/chat/streamFinal.conformance.test.tsx \
  src/components/ChatWindow/run/runNavigation.conformance.test.tsx)

for model in GateResolve GateSync StreamFinal RunNavigation; do
  for trace in "$traces/$model"/*.jsonl; do
    echo "$model: $(basename "$trace")"
    conform "$model" "$trace"
  done
done

# Recorded from production with one guard removed. The check must reject each.
for trace in "$models"/violations/*.jsonl; do
  name=$(basename "$trace" .jsonl)
  status=0
  result=$(conform "${name%%-*}" "$trace") || status=$?
  if [[ $status != 20 ]]; then
    echo "Expected $name not to conform, got status $status: $result" >&2
    exit 1
  fi
  echo "$name was rejected as expected"
done
