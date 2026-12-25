#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

# Isolate validation subprocesses from inherited repository-local Git variables
# (such as GIT_DIR and GIT_INDEX_FILE when invoked from a Git hook).
unset_local_git_env() {
  local local_vars
  if local_vars=$(git rev-parse --local-env-vars 2>/dev/null); then
    # shellcheck disable=SC2086
    unset $local_vars
  fi
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR \
    GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES \
    GIT_PREFIX GIT_IMPLICIT_WORK_TREE GIT_GRAFT_FILE \
    GIT_SHALLOW_FILE GIT_NO_REPLACE_OBJECTS GIT_REPLACE_REF_BASE \
    GIT_CONFIG GIT_CONFIG_PARAMETERS GIT_CONFIG_COUNT
}
unset_local_git_env

rust_driver=${VTB_RUST_DRIVER:-forge}

usage() {
  cat <<'EOF'
Usage: scripts/validate.sh [rust|gui|lean|tla|tla-conform|formal|full]

  rust           all Rust checks and workspace coverage
  rust-checks    format, clippy, guideline fixtures, and GUI Rust tests
  rust-coverage  instrumented workspace tests and the line coverage gate
  gui            sidecar staging, GUI static checks, and GUI tests
  lean           extract and verify all four Lean proofs
  tla            check TLA+ models and negative controls
  tla-conform    generate Rust traces and check TLA+ trace conformance
  formal         lean, tla, and tla-conform validation
  full           rust, gui and formal validation (default)
EOF
}

run_rust_checks() {
  "$rust_driver" fmt --check
  echo "==> Clippy"
  time "$rust_driver" clippy --locked --workspace --exclude acceptance --exclude gui-acceptance --exclude daemon-acceptance -- -D warnings
  python3 scripts/check-rust-guidelines.py
  # The GUI crate is outside coverage; its lib tests, including the Hegel
  # property tests, run here in one invocation so the crate builds once.
  echo "==> GUI Rust tests"
  time "$rust_driver" test --locked -p gui --lib
}

run_rust_coverage() (
  local packages=(--workspace --exclude gui --exclude acceptance --exclude gui-acceptance --exclude daemon-acceptance)
  if [[ $rust_driver == cargo ]]; then
    time cargo llvm-cov "${packages[@]}" --fail-under-lines 75
    return
  fi

  # Isolate test executables and profiles so stale binaries cannot affect the gate.
  local target_parent=${CARGO_TARGET_DIR:-"$repo_root/target"}
  mkdir -p "$target_parent"
  CARGO_TARGET_DIR=$(mktemp -d "$(cd "$target_parent" && pwd)/coverage.XXXXXXXX")
  export CARGO_TARGET_DIR
  trap 'rm -rf "$CARGO_TARGET_DIR"' EXIT
  local coverage_env
  coverage_env=$("$rust_driver" llvm-cov show-env --sh --no-rustc-wrapper)
  eval "$coverage_env"
  time "$rust_driver" test --llvm --locked --tests "${packages[@]}"
  # --no-run supports package exclusions in the report.
  "$rust_driver" llvm-cov report --fail-under-lines 75
)

run_rust() {
  run_rust_checks
  run_rust_coverage
}

run_gui() {
  (cd crates/gui && SIDECAR_PROFILE=debug bun run tauri:prepare-sidecars)
  (cd crates/gui && bun run test:sidecars)
  (cd crates/gui && bun run test:cascade)
  (cd crates/gui && bun run test:font-size)
  (cd crates/gui && bun run test:ratchet)
  (cd crates/gui && bun run lint)
  (cd crates/gui && bun run lint:css)
  (cd crates/gui && bun run typecheck)
  (cd crates/gui && bun run typecheck:strict)
  (cd crates/gui && bun run --bun test)
}

run_tla_conform() {
  local traces="$repo_root/target/verification/traces"
  mkdir -p "$traces"
  VTB_LIFECYCLE_TRACES="$traces" "$rust_driver" test --locked -p vertebrae-chat-runtime --lib lifecycle_conformance
  for scenario in cold adopted interrupted; do
    npx --yes everystate@0.4.13 conform -config verification/turn-delivery/Lifecycle.cfg \
      -trace "$traces/$scenario.jsonl" verification/turn-delivery/Lifecycle.tla
  done
  bash scripts/check-stream-cursor-tla.sh --conform
  bash scripts/check-catalog-sync-tla.sh --conform
  bash scripts/check-local-backend-tla.sh --conform
  bash scripts/check-chat-intelligence-tla.sh --conform
  bash scripts/check-review-engine-tla.sh --conform
  bash scripts/check-sacrum-realtime-tla.sh --conform
  bash verification/updater/conform.sh
}

run_formal() {
  bash scripts/check-history-window.sh
  bash scripts/check-turn-delivery-tla.sh
  python3 verification/updater/check.py
  bash scripts/check-host-ownership.sh
  bash scripts/check-stream-cursor-tla.sh
  bash scripts/check-catalog-sync-tla.sh
  bash scripts/check-local-backend-tla.sh
  bash scripts/check-chat-intelligence-tla.sh
  bash scripts/check-review-engine-tla.sh
  bash scripts/check-sacrum-realtime-tla.sh
  run_tla_conform
  python3 scripts/check-lean.py
}

mode=${1:-full}
case "$mode" in
  rust) run_rust ;;
  rust-checks) run_rust_checks ;;
  rust-coverage) run_rust_coverage ;;
  gui) run_gui ;;
  lean) python3 scripts/check-lean.py ;;
  tla)
    bash scripts/check-history-window.sh
    bash scripts/check-turn-delivery-tla.sh
    python3 verification/updater/check.py
    bash scripts/check-host-ownership.sh
    bash scripts/check-stream-cursor-tla.sh
    bash scripts/check-catalog-sync-tla.sh
    bash scripts/check-local-backend-tla.sh
    bash scripts/check-chat-intelligence-tla.sh
    bash scripts/check-review-engine-tla.sh
    bash scripts/check-sacrum-realtime-tla.sh
    ;;
  tla-conform) run_tla_conform ;;
  formal) run_formal ;;
  full) run_rust; run_gui; run_formal ;;
  -h|--help) usage ;;
  *) usage >&2; exit 2 ;;
esac
