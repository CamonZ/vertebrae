#!/usr/bin/env bash
# Build the four command line tools that every release bundle contains.

set -euo pipefail

: "${TARGET:?TARGET is required}"
# Compiled into the tools, so an unset value would ship unidentified binaries.
: "${UPDATE_VERSION:?UPDATE_VERSION is required}"
: "${UPDATE_BUILD:?UPDATE_BUILD is required}"

"${VTB_RUST_DRIVER:-cargo}" build --locked --release --target "$TARGET" -p vertebrae-cli -p vertebrae-daemon -p vtb-gate \
  -p vertebrae-code-scoring-runtime
