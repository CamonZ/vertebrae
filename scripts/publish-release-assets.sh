#!/usr/bin/env bash

set -euo pipefail

: "${GH_TOKEN:?GH_TOKEN is required}"
: "${VTB_UPDATE_PRIVATE_KEY:?VTB_UPDATE_PRIVATE_KEY is required}"
: "${VTB_UPDATE_PUBLIC_KEY:?VTB_UPDATE_PUBLIC_KEY is required}"
: "${ARTIFACT_TAG:?ARTIFACT_TAG is required}"
: "${UPDATE_SHA:?UPDATE_SHA is required}"
: "${UPDATE_CHANNEL:?UPDATE_CHANNEL is required}"
: "${CHANNEL_TAG:?CHANNEL_TAG is required}"
: "${UPDATE_VERSION:?UPDATE_VERSION is required}"
: "${UPDATE_BUILD:?UPDATE_BUILD is required}"
: "${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}"

case "$UPDATE_CHANNEL" in
  master) release_label=edge ;;
  release) release_label=stable ;;
  *)
    echo "Unsupported update channel: $UPDATE_CHANNEL" >&2
    exit 1
    ;;
esac

ensure_release() {
  local release_tag="$1"
  shift

  # A fixed channel release is expected to exist on reruns. Check first so
  # expected reuse does not emit a release-creation conflict. A missing
  # release is the normal first-publish case; creation failures remain visible.
  if gh release view "$release_tag" >/dev/null 2>&1; then
    return 0
  fi
  gh release create "$release_tag" "$@"
}

# Sign first: an incomplete or inconsistent release must not reach GitHub.
bundles_dir=release-bundles
manifest="bundles-v1.json"
bun scripts/create-bundle-manifest.mjs \
  --channel "$UPDATE_CHANNEL" \
  --version "$UPDATE_VERSION" \
  --build "$UPDATE_BUILD" \
  --input "$bundles_dir" \
  --base-url "https://github.com/$GITHUB_REPOSITORY/releases/download/$ARTIFACT_TAG" \
  --output "$manifest"

bundle_names="$(jq -er '.bundles[].url | split("/") | last' "$manifest")"
kept_assets="$manifest"$'\n'"$bundle_names"
bundles=()
while IFS= read -r name; do
  bundles+=("$bundles_dir/$name")
done <<<"$bundle_names"

if [[ "$ARTIFACT_TAG" != "$CHANNEL_TAG" ]]; then
  # A version is published once. Its channel release only holds the manifest.
  gh release create "$ARTIFACT_TAG" \
    --target "$UPDATE_SHA" \
    --title "Vertebrae [$release_label] $UPDATE_VERSION ($UPDATE_BUILD)" \
    --notes "Desktop and Headless installation packages for the $release_label channel."
  gh release upload "$ARTIFACT_TAG" "${bundles[@]}" "$manifest" --clobber=false

  ensure_release "$CHANNEL_TAG" \
    --target "$UPDATE_SHA" \
    --title "$UPDATE_CHANNEL channel" \
    --notes "Signed channel metadata"
  gh release upload "$CHANNEL_TAG" "$manifest" --clobber
  exit 0
fi

# The rolling channel stores its own packages and replaces them on every publish.
ensure_release "$CHANNEL_TAG" \
  --target "$UPDATE_SHA" \
  --title "$UPDATE_CHANNEL channel" \
  --notes "Desktop and Headless installation packages"

# Installed Desktop updaters read the v3 pointers and cannot install a bundle.
# Leave their last release as it is, with every file the pointers name.
previous_assets="$(gh release view "$CHANNEL_TAG" --json assets --jq '.assets[].name')"
legacy_dir="$(mktemp -d)"
trap 'rm -rf "$legacy_dir"' EXIT
for pointer in gui-latest-v3.json latest-v3-aarch64-apple-darwin.json; do
  if grep -Fxq "$pointer" <<<"$previous_assets"; then
    gh release download "$CHANNEL_TAG" --pattern "$pointer" --dir "$legacy_dir"
    legacy_assets="$(jq -er '(.components // .platforms)[].url | split("/") | last' "$legacy_dir/$pointer")"
    kept_assets+=$'\n'"$pointer"$'\n'"$legacy_assets"
  fi
done

# A retry replaces packages that an interrupted publish of this version left.
gh release upload "$CHANNEL_TAG" "${bundles[@]}" --clobber
gh release upload "$CHANNEL_TAG" "$manifest" --clobber

current_assets="$(gh release view "$CHANNEL_TAG" --json assets --jq '.assets[].name')"
while IFS= read -r asset_name; do
  if [[ -n "$asset_name" ]] && ! grep -Fxq -- "$asset_name" <<<"$kept_assets"; then
    gh release delete-asset "$CHANNEL_TAG" "$asset_name" --yes
  fi
done <<<"$current_assets"
