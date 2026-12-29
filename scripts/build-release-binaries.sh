#!/usr/bin/env bash

set -euo pipefail

: "${TARGET:?TARGET is required}"
: "${UPDATE_VERSION:?UPDATE_VERSION is required}"
: "${UPDATE_BUILD:?UPDATE_BUILD is required}"

release_assets_dir="${RELEASE_ASSETS_DIR:-release-assets}"
"${VTB_RUST_DRIVER:-cargo}" build --locked --release --target "$TARGET" -p vertebrae-cli -p vertebrae-daemon -p vtb-gate \
  -p vertebrae-code-scoring-runtime
mkdir -p "$release_assets_dir"

for component in "vtb:vtb" "vtb-daemon:vtb-daemon" "vtb-gate:vtb-gate" "vtb-scorer:vtb-scorer"; do
  name="${component%%:*}"
  source="${component##*:}"
  cp "target/$TARGET/release/$source" \
    "$release_assets_dir/$name-$UPDATE_VERSION-$UPDATE_BUILD-$TARGET"
done

# What the daemon is and can read, to be signed with the release.
"target/$TARGET/release/vtb-daemon" release-info \
  > "$release_assets_dir/daemon-release-$UPDATE_VERSION-$UPDATE_BUILD-$TARGET.json"
