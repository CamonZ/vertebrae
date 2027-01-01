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
  rust-checks    format, clippy, guideline and test timing checks, and GUI Rust tests
  rust-coverage  instrumented workspace tests and the line coverage gate
  gui            sidecar staging, GUI static checks, and GUI tests
  lean           extract and verify all four Lean proofs
  tla            check TLA+ models, negative controls, and GUI chat traces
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
  python3 scripts/check-direct-proptest.py
  python3 scripts/check-test-timing.py
  # The GUI crate is outside coverage; its lib tests, including the Hegel
  # property tests, run here in one invocation so the crate builds once.
  echo "==> GUI Rust tests"
  time "$rust_driver" test --locked -p gui --lib
}

clean_coverage_outputs() {
  local cov_dir=$1
  if [[ -d "$cov_dir" ]]; then
    find "$cov_dir" -maxdepth 2 \( -name '*.profraw' -o -name '*.profdata' \) -delete
  fi
  local dir
  for dir in "$cov_dir/debug" "$cov_dir/debug/deps" "$cov_dir/debug/examples"; do
    if [[ -d "$dir" ]]; then
      # Remove stale binaries and test executables so deleted/renamed tests or
      # excluded crates cannot contribute to llvm-cov report while keeping
      # third-party rlibs and build-script outputs warm across runs.
      find "$dir" -maxdepth 1 -type f -perm -u+x \
        ! -name '*.a' ! -name '*.d' ! -name '*.dylib' \
        ! -name '*.rlib' ! -name '*.rmeta' ! -name '*.so' \
        -delete
    fi
  done
}

acquire_coverage_lock() {
  local lock_dir=$1
  if mkdir "$lock_dir" 2>/dev/null; then
    printf '%s\n' "$$" > "$lock_dir/pid"
    return 0
  fi
  if [[ -f "$lock_dir/pid" ]]; then
    local holder
    holder=$(cat "$lock_dir/pid" 2>/dev/null || true)
    if [[ -n "$holder" ]] && ! kill -0 "$holder" 2>/dev/null; then
      rm -rf "$lock_dir"
      if mkdir "$lock_dir" 2>/dev/null; then
        printf '%s\n' "$$" > "$lock_dir/pid"
        return 0
      fi
    fi
  fi
  return 1
}

run_rust_coverage() (
  local packages=(--workspace --exclude gui --exclude acceptance --exclude gui-acceptance --exclude daemon-acceptance)
  if [[ $rust_driver == cargo ]]; then
    time cargo llvm-cov "${packages[@]}" --fail-under-lines 75
    return
  fi

  # Use a stable, isolated coverage target directory so Forge store keys and
  # native compiler caches hit across runs, while purging stale profiles and
  # test executables before every invocation. Fall back to a disposable temp
  # directory if another coverage run holds the lock in the same checkout.
  local target_parent=${CARGO_TARGET_DIR:-"$repo_root/target"}
  mkdir -p "$target_parent"
  local target_parent_abs
  target_parent_abs=$(cd "$target_parent" && pwd)
  local stable_dir="$target_parent_abs/llvm-cov"
  local lock_dir="$stable_dir.lock"

  if [[ "${VTB_COVERAGE_ISOLATED_TEMP:-0}" != "1" ]] && acquire_coverage_lock "$lock_dir"; then
    CARGO_TARGET_DIR="$stable_dir"
    mkdir -p "$CARGO_TARGET_DIR"
    trap 'rm -rf "$lock_dir"' EXIT
    clean_coverage_outputs "$CARGO_TARGET_DIR"
  else
    CARGO_TARGET_DIR=$(mktemp -d "$target_parent_abs/coverage.XXXXXXXX")
    trap 'rm -rf "$CARGO_TARGET_DIR"' EXIT
  fi
  export CARGO_TARGET_DIR

  # Disable incremental compilation (enables Forge store reuse of workspace
  # units) and DWARF debuginfo (LLVM source-based coverage uses covmap/covfun
  # sections directly, cutting link time, report time, and cache size).
  export CARGO_INCREMENTAL=0
  export CARGO_PROFILE_DEV_DEBUG=0
  export CARGO_PROFILE_TEST_DEBUG=0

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
  local everystate
  everystate=$(scripts/install-everystate.sh)
  for scenario in cold adopted interrupted; do
    "$everystate" conform -config verification/turn-delivery/Lifecycle.cfg \
      -trace "$traces/$scenario.jsonl" verification/turn-delivery/Lifecycle.tla
  done
  bash scripts/check-stream-cursor-tla.sh --conform
  bash scripts/check-catalog-sync-tla.sh --conform
  python3 verification/catalog-outbox/check.py --conform
  python3 verification/dictation/check.py --conform
  python3 verification/parakeet-install/check.py --conform
  python3 verification/schema-migration/check.py --conform
  python3 verification/project-registry/check.py --conform
  bash scripts/check-local-backend-tla.sh --conform
  bash scripts/check-chat-intelligence-tla.sh --conform
  bash scripts/check-review-engine-tla.sh --conform
  bash scripts/check-sacrum-realtime-tla.sh --conform
  bash scripts/check-local-server-tla.sh --conform
  bash verification/updater/conform.sh
}

run_formal() {
  bash scripts/check-history-window.sh
  bash scripts/check-gui-chat-tla.sh
  bash scripts/check-project-cache-tla.sh
  bash scripts/check-registration-retry-tla.sh
  bash scripts/check-turn-delivery-tla.sh
  python3 verification/updater/check.py
  bash scripts/check-host-ownership.sh
  bash scripts/check-spawn-busy-tla.sh
  bash scripts/check-account-switch-tla.sh
  bash scripts/check-project-checkout-tla.sh
  bash scripts/check-daemon-replies-tla.sh
  bash scripts/check-integration-fetch-tla.sh
  bash scripts/check-workspaces-tla.sh
  bash scripts/check-resource-admission-tla.sh
  bash scripts/check-checkout-discovery-tla.sh
  bash scripts/check-checkout-reports-tla.sh
  bash scripts/check-local-server-tla.sh
  bash scripts/check-stream-cursor-tla.sh
  bash scripts/check-catalog-sync-tla.sh
  python3 verification/catalog-outbox/check.py
  python3 verification/dictation/check.py
  python3 verification/dictation/check.py --composer
  python3 verification/parakeet-install/check.py
  python3 verification/schema-migration/check.py
  python3 verification/integration-lab/check.py
  python3 verification/gate-answer/check.py
  python3 verification/project-registry/check.py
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
    bash scripts/check-gui-chat-tla.sh
    bash scripts/check-project-cache-tla.sh
    bash scripts/check-turn-delivery-tla.sh
    python3 verification/updater/check.py
    bash scripts/check-host-ownership.sh
    bash scripts/check-spawn-busy-tla.sh
    bash scripts/check-account-switch-tla.sh
    bash scripts/check-project-checkout-tla.sh
    bash scripts/check-daemon-replies-tla.sh
    bash scripts/check-integration-fetch-tla.sh
    bash scripts/check-workspaces-tla.sh
    bash scripts/check-resource-admission-tla.sh
    bash scripts/check-checkout-discovery-tla.sh
    bash scripts/check-checkout-reports-tla.sh
    bash scripts/check-local-server-tla.sh
    bash scripts/check-stream-cursor-tla.sh
    bash scripts/check-catalog-sync-tla.sh
    python3 verification/catalog-outbox/check.py
    python3 verification/dictation/check.py
    python3 verification/dictation/check.py --composer
    python3 verification/parakeet-install/check.py
    python3 verification/schema-migration/check.py
    python3 verification/integration-lab/check.py
    python3 verification/gate-answer/check.py
    python3 verification/project-registry/check.py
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
