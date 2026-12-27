#!/usr/bin/env bash
# One producer per suite; no backend or scenario state is created here.
set -euo pipefail
suite="$1"
export ACCEPTANCE_SUITE="$suite"
source /app/docker/acceptance-timing.sh
mkdir -p /app/test-output

source /app/docker/acceptance-forge.sh

if [ "$suite" = gui ]; then
    (cd /app/crates/gui && acceptance_time bun-install bun install --frozen-lockfile)
    acceptance_time build-sidecars env SIDECAR_PROFILE=debug bun /app/crates/gui/scripts/prepare-sidecars.mjs
    acceptance_time build-gui env VERTEBRAE_BUNDLE_SIDECARS=1 forge build --locked -p gui --bin gui --quiet
    crate=gui-acceptance
    test_name=gui_acceptance
elif [ "$suite" = daemon ] || [ "$suite" = cli ]; then
    components=(--bin vtb --bin vtb-daemon)
    if [ "$suite" = daemon ]; then
        # The daemon starts chats with vtb-gate as their permission prompt.
        components+=(--bin vtb-gate)
        crate=daemon-acceptance
        test_name=daemon_acceptance
    else
        crate=acceptance
        test_name=acceptance
    fi
    acceptance_time build-components forge build --locked --quiet "${components[@]}"
else
    echo "Unknown acceptance suite: $suite" >&2
    exit 2
fi

acceptance_time build-mocks forge build --locked --quiet -p daemon-acceptance --bin mock-claude --bin mock-codex --bin mock-acp
forge test --locked -p "$crate" --test "$test_name" --no-run --message-format=json > /app/test-output/build-tests.jsonl

"$FORGE_HOME/bin/forge" store status || true
if [ -n "${VTB_FORGE_GC_MAX_AGE:-}" ]; then
    "$FORGE_HOME/bin/forge" store gc --older-than "$VTB_FORGE_GC_MAX_AGE"
elif [ -n "${VTB_FORGE_GC_MAX_SIZE:-}" ]; then
    "$FORGE_HOME/bin/forge" store gc --max-size "$VTB_FORGE_GC_MAX_SIZE"
fi
