#!/usr/bin/env bash
# Collect the installation packages of one target in release-bundles/.
# Run it after build-release-binaries.sh and, on macOS, the Tauri build.

set -euo pipefail

: "${TARGET:?TARGET is required}"
: "${UPDATE_VERSION:?UPDATE_VERSION is required}"
: "${UPDATE_BUILD:?UPDATE_BUILD is required}"

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
built="target/$TARGET/release"
output=release-bundles
identity="$UPDATE_VERSION-$UPDATE_BUILD-$TARGET"

rm -rf "$output"
mkdir -p "$output"

case "$TARGET" in
  aarch64-apple-darwin)
    # Tauri signed and notarized the copies inside the app, so Headless ships those.
    tools="$built/bundle/macos/Vertebrae.app/Contents/MacOS"
    cp "$built/bundle/dmg/Vertebrae_${UPDATE_VERSION}_aarch64.dmg" "$output/vertebrae-desktop-$identity.dmg"
    ;;
  x86_64-unknown-linux-gnu)
    tools="$built"
    ;;
  *)
    echo "No release bundle supports $TARGET" >&2
    exit 1
    ;;
esac

staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT
headless="vertebrae-headless-$identity"

mkdir -p "$staging/$headless/licenses"
for tool in vtb vtb-daemon vtb-gate vtb-scorer; do
  cp "$tools/$tool" "$staging/$headless/$tool"
  chmod 755 "$staging/$headless/$tool"
done
cp "$repo_root/LICENSE" "$staging/$headless/LICENSE"
cp "$repo_root/crates/gui/src-tauri/licenses/llama.cpp-LICENSE" "$staging/$headless/licenses/"

# Without this, macOS tar adds ._ files that hold extended attributes.
COPYFILE_DISABLE=1 tar -czf "$output/$headless.tar.gz" -C "$staging" "$headless"

# What the daemon is and can read, for the signed bundle manifest.
"$tools/vtb-daemon" release-info > "$output/daemon-release-$TARGET.json"
