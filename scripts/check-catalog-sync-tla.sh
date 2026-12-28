#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

mode=${1:-model}
everystate=$(scripts/install-everystate.sh)

check_model() {
  "$everystate" -json -config "$1" verification/catalog-sync/CatalogSync.tla
}

run_model_checks() {
  check_model verification/catalog-sync/CatalogSync.cfg

  local status=0
  local result
  result=$(check_model verification/catalog-sync/CatalogSyncBroken.cfg) || status=$?
  if [[ $status != 12 ]]; then
    echo "Expected the broken model to violate TombstoneMonotonic, got status $status: $result" >&2
    exit 1
  fi

  python3 -c '
import json, sys
failure = json.load(sys.stdin)
if failure["status"] != "invariant" or failure["name"] != "TombstoneMonotonic":
    sys.exit(f"Unexpected counterexample: {failure}")
print("Broken CatalogSync model violated TombstoneMonotonic as expected")
' <<< "$result"
}

run_conformance() {
  local rust_driver=${VTB_RUST_DRIVER:-forge}
  local trace_file="$repo_root/target/verification/traces/catalog-sync-trace.jsonl"
  mkdir -p "$(dirname "$trace_file")"
  VTB_CATALOG_SYNC_TRACE="$trace_file" "$rust_driver" test --locked -p vertebrae-chat-runtime --test stream_and_catalog_conformance catalog_sync_relocation_and_cascading_tombstone_trace
  "$everystate" conform -config verification/catalog-sync/CatalogSync.cfg -trace "$trace_file" verification/catalog-sync/CatalogSync.tla
}

case "$mode" in
  model) run_model_checks ;;
  --conform) run_conformance ;;
  --all) run_model_checks; run_conformance ;;
  *) echo "Usage: $0 [model|--conform|--all]" >&2; exit 2 ;;
esac
