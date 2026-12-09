#!/usr/bin/env bash
# Sourced only by acceptance containers that compile from source.
export VTB_RUST_DRIVER=forge
export FORGE_HOME="${FORGE_HOME:-/forge}"
export FORGE_NATIVE_CACHE=1
export BUN_INSTALL_CACHE_DIR="${BUN_INSTALL_CACHE_DIR:-/npm-cache/bun}"
mkdir -p "$FORGE_HOME"
if [ "$(id -u)" -eq 0 ]; then
    chown 0:0 "$FORGE_HOME"
fi
export PATH="$FORGE_HOME/bin:$PATH"
rustup component add llvm-tools-preview
/app/scripts/install-forge.sh
