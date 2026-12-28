#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

mode=${1:-model}
everystate=$(scripts/install-everystate.sh)

check_model() {
  local cfg=$1
  local tla=$2
  "$everystate" -json -config "$cfg" "$tla"
}

check_broken() {
  local cfg=$1
  local tla=$2
  local allowed_json=$3
  local label=$4

  local status=0
  local result
  result=$(check_model "$cfg" "$tla") || status=$?
  if [[ $status != 12 ]]; then
    echo "Expected broken $label model to violate an invariant, got status $status: $result" >&2
    exit 1
  fi

  python3 -c "
import json, sys
failure = json.load(sys.stdin)
allowed = set($allowed_json)
if failure['status'] != 'invariant' or failure['name'] not in allowed:
    sys.exit(f'Unexpected counterexample for $label: {failure}')
name = failure['name']
print(f'Broken $label model violated {name} as expected')
" <<< "$result"
}

run_model_checks() {
  check_model verification/review-engine/ReviewAnchorLifecycle.cfg \
    verification/review-engine/ReviewAnchorLifecycle.tla
  check_broken verification/review-engine/ReviewAnchorLifecycleBroken.cfg \
    verification/review-engine/ReviewAnchorLifecycle.tla \
    '["NoLeakedRefsAfterRollbackOrTombstone", "NoPrematureRefRelease", "RefBlobMatchesCatalogWhenResting"]' \
    "ReviewAnchorLifecycle"

  check_model verification/review-engine/ReviewStoryGeneration.cfg \
    verification/review-engine/ReviewStoryGeneration.tla
  check_broken verification/review-engine/ReviewStoryGenerationBroken.cfg \
    verification/review-engine/ReviewStoryGeneration.tla \
    '["NoCrossHeadComposition"]' \
    "ReviewStoryGeneration"
}

run_conformance() {
  local rust_driver=${VTB_RUST_DRIVER:-forge}
  local traces_dir="$repo_root/target/verification/traces/review-engine"
  mkdir -p "$traces_dir"
  VTB_REVIEW_ENGINE_TRACES="$traces_dir" "$rust_driver" test --locked -p vertebrae-review-engine --test lifecycle_conformance
  for scenario in anchor_capture_follow_edit_tombstone_release anchor_capture_rollback anchor_tombstone_racing_follow_edit; do
    "$everystate" conform \
      -config verification/review-engine/ReviewAnchorLifecycle.cfg \
      -trace "$traces_dir/$scenario.jsonl" \
      verification/review-engine/ReviewAnchorLifecycle.tla
  done
  for scenario in story_happy_path story_push_mid_generation_aborts_and_regenerates; do
    "$everystate" conform \
      -config verification/review-engine/ReviewStoryGeneration.cfg \
      -trace "$traces_dir/$scenario.jsonl" \
      verification/review-engine/ReviewStoryGeneration.tla
  done
}

case "$mode" in
  model) run_model_checks ;;
  --conform) run_conformance ;;
  --all) run_model_checks; run_conformance ;;
  *) echo "Usage: $0 [model|--conform|--all]" >&2; exit 2 ;;
esac
