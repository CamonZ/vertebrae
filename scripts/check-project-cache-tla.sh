#!/usr/bin/env bash
# Check the project cache, pipeline count, run owner and run history models, their negative controls,
# and the traces that the GUI tests record from production TypeScript.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../crates/gui/src/query/model"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

checker=$(../../../../../scripts/install-everystate.sh)
everystate() {
  "$checker" "$@"
}

# Usage: expect LABEL STATUS NAME COMMAND...
expect() {
  local label=$1 want=$2 name=$3 status=0 result
  shift 3
  result=$("$@") || status=$?
  if [[ $status != "$want" ]] || [[ -n $name && $result != *"\"name\":\"$name\""* ]]; then
    echo "$label: expected status $want ${name:+($name) }but got $status: $result" >&2
    exit 1
  fi
  echo "$label: ${name:+violates }${name:-ok}"
}

check_model() {
  everystate -json -config "$2" "$1.tla"
}

check_trace() {
  everystate conform -json -config "$2" -trace "$3" "$1.tla"
}

# Usage: configure MODEL NAME=VALUE...  Prints the path of the adjusted config.
configure() {
  local model=$1 config="$work/$1" change
  shift
  for change in "$@"; do config+="-$change"; done
  cp "$model.cfg" "$config"
  for change in "$@"; do
    grep -Eq "${change%%=*} = [A-Z0-9]+" "$config" || { echo "No constant ${change%%=*}" >&2; exit 1; }
    sed -E "s/${change%%=*} = [A-Z0-9]+/${change%%=*} = ${change#*=}/" "$config" > "$config.next"
    mv "$config.next" "$config"
  done
  echo "$config"
}

seeded=$(configure ProjectCache Seeds=TRUE)

expect "ProjectCache" 0 "" check_model ProjectCache ProjectCache.cfg
expect "ProjectCache with event-created rows" 0 "" check_model ProjectCache "$seeded"
expect "PipelineCount" 0 "" check_model PipelineCount PipelineCount.cfg
expect "RunOwner" 0 "" check_model RunOwner RunOwner.cfg
expect "RunHistory" 0 "" check_model RunHistory RunHistory.cfg

while read -r model change invariant; do
  config=$(configure "$model" "$change")
  expect "$model $change" 12 "$invariant" check_model "$model" "$config"
done <<'CONTROLS'
ProjectCache Merge=FALSE Fresh
ProjectCache Restart=FALSE Converged
ProjectCache Retire=FALSE Converged
ProjectCache Scoped=FALSE Isolated
PipelineCount Restart=FALSE Converged
PipelineCount Attempts=1 Converged
PipelineCount Ordered=FALSE Converged
PipelineCount Changes=3 Converged
RunOwner AnyStatus=FALSE Owed
RunOwner CarryOver=FALSE Owed
RunOwner RestartHidden=FALSE Owed
RunOwner AskOnce=FALSE Bounded
RunHistory Restart=FALSE Converged
RunHistory Recover=FALSE Converged
RunHistory Atomic=FALSE Whole
CONTROLS

for trace in traces/list/*.jsonl; do
  expect "$trace" 0 "" check_trace ProjectCache ProjectCache.cfg "$trace"
done
for trace in traces/{detail,runs}/*.jsonl; do
  expect "$trace" 0 "" check_trace ProjectCache "$seeded" "$trace"
done
for trace in traces/pipeline/*.jsonl; do
  expect "$trace" 0 "" check_trace PipelineCount PipelineCount.cfg "$trace"
done
for trace in traces/owner/*.jsonl; do
  expect "$trace" 0 "" check_trace RunOwner RunOwner.cfg "$trace"
done
for trace in traces/history/*.jsonl; do
  expect "$trace" 0 "" check_trace RunHistory RunHistory.cfg "$trace"
done

# Recorded from production before the fixes, so the check must reject them.
expect "list counterexample" 20 "" check_trace ProjectCache ProjectCache.cfg \
  counterexamples/list-reconnect-during-first-read.jsonl
for name in runs-reconnect-during-first-read detail-overtaken-read; do
  expect "$name counterexample" 20 "" check_trace ProjectCache "$seeded" "counterexamples/$name.jsonl"
done
for name in owner-missed-executing owner-hidden-list-keeps-its-refetch owner-hidden-list-restarts-its-read; do
  expect "$name counterexample" 20 "" check_trace RunOwner RunOwner.cfg "counterexamples/$name.jsonl"
done
expect "history-change-during-first-read counterexample" 20 "" check_trace RunHistory RunHistory.cfg \
  counterexamples/history-change-during-first-read.jsonl
# Production still does this. Without the Ordered assumption it is a violation.
expect "pipeline gap" 20 "" check_trace PipelineCount PipelineCount.cfg \
  counterexamples/pipeline-event-after-summary.jsonl
expect "pipeline gap without Ordered" 12 "Converged" check_trace PipelineCount \
  "$(configure PipelineCount Ordered=FALSE)" counterexamples/pipeline-event-after-summary.jsonl
