#!/usr/bin/env bash
# One producer per suite; no backend or scenario state is created here.
set -euo pipefail
suite="$1"
export ACCEPTANCE_SUITE="$suite"
source /app/docker/acceptance-timing.sh
mkdir -p /app/test-output

rust_driver=${VTB_RUST_DRIVER:-cargo}
if [ "$rust_driver" = forge ]; then
    export FORGE_HOME="${FORGE_HOME:-$HOME/.forge}"
    export FORGE_NATIVE_CACHE="${FORGE_NATIVE_CACHE:-1}"
    mkdir -p "$FORGE_HOME"
    if [ "$(id -u)" -eq 0 ]; then
        chown 0:0 "$FORGE_HOME"
    fi
    export PATH="$FORGE_HOME/bin:$PATH"
    rustup component add llvm-tools-preview
    /app/scripts/install-forge.sh
fi

if [ "$suite" = gui ]; then
    if [ "$rust_driver" = forge ]; then
        (cd /app/crates/gui && BUN_INSTALL_CACHE_DIR=/npm-cache/bun acceptance_time bun-install bun install --frozen-lockfile)
    else
        (cd /app/crates/gui && acceptance_time npm-install npm ci --prefer-offline)
    fi
    acceptance_time build-sidecars env SIDECAR_PROFILE=debug node /app/crates/gui/scripts/prepare-sidecars.mjs
    acceptance_time build-gui env VERTEBRAE_BUNDLE_SIDECARS=1 "$rust_driver" build --locked -p gui --bin gui --quiet
    crate=gui-acceptance
    test_name=gui_acceptance
elif [ "$suite" = daemon ] || [ "$suite" = cli ]; then
    acceptance_time build-components "$rust_driver" build --locked --quiet --bin vtb --bin vtb-daemon
    if [ "$suite" = daemon ]; then
        crate=daemon-acceptance
        test_name=daemon_acceptance
    else
        crate=acceptance
        test_name=acceptance
    fi
else
    echo "Unknown acceptance suite: $suite" >&2
    exit 2
fi

acceptance_time build-mocks "$rust_driver" build --locked --quiet -p daemon-acceptance --bin mock-claude --bin mock-codex
"$rust_driver" test --locked -p "$crate" --test "$test_name" --no-run --message-format=json > /app/test-output/build-tests.jsonl

if [ "$rust_driver" = forge ]; then
    "$FORGE_HOME/bin/forge" store status || true
    if [ -n "${VTB_FORGE_GC_MAX_SIZE:-}" ]; then
        "$FORGE_HOME/bin/forge" store gc --max-size "$VTB_FORGE_GC_MAX_SIZE"
    fi
fi
