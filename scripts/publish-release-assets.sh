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

legacy_format="${VTB_LEGACY_MANIFEST_FORMAT:-legacy-four}"
case "$legacy_format" in
  legacy-four|legacy-five) ;;
  *)
    echo "Unsupported legacy manifest format: $legacy_format" >&2
    exit 1
    ;;
esac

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

if [[ "$ARTIFACT_TAG" == "$CHANNEL_TAG" ]]; then
  # The preview channel is both the moving pointer and the artifact store.
  # Asset names include the build identity, so uploads are collision-free while
  # stale assets are pruned after the publish completes.
  ensure_release "$ARTIFACT_TAG" \
    --target "$UPDATE_SHA" \
    --title "$UPDATE_CHANNEL channel" \
    --notes "Signed preview component artifacts"
else
  gh release create "$ARTIFACT_TAG" \
    --target "$UPDATE_SHA" \
    --title "Vertebrae [$release_label] $UPDATE_VERSION ($UPDATE_BUILD)" \
    --notes "Signed immutable component artifacts for the $release_label channel."
fi

existing_assets=""
if [[ "$ARTIFACT_TAG" == "$CHANNEL_TAG" ]]; then
  existing_assets="$(gh release view "$ARTIFACT_TAG" --json assets --jq '.assets[].name')"
fi

keep_assets=()
record_kept_asset() {
  local asset_name="$1"
  keep_assets+=("$asset_name")
}

upload_unique_asset() {
  local artifact="$1"
  local asset_name="${2:-$(basename "$artifact")}"

  # Re-running a master build for the same SHA should not replace an existing
  # signed asset. Stable releases intentionally fail if an asset already exists.
  if [[ "$ARTIFACT_TAG" == "$CHANNEL_TAG" ]] \
    && grep -Fxq "$asset_name" <<<"$existing_assets"; then
    record_kept_asset "$asset_name"
    return
  fi
  gh release upload "$ARTIFACT_TAG" "$artifact#$asset_name" --clobber=false
  record_kept_asset "$asset_name"
  if [[ "$ARTIFACT_TAG" == "$CHANNEL_TAG" ]]; then
    existing_assets+=$'\n'"$asset_name"
  fi
}

# Releases are macOS-only. Name the target explicitly so no other downloaded
# artifact can be published.
target=aarch64-apple-darwin
binaries_dir="release-input/binaries-$target"
for artifact in "$binaries_dir"/*; do
  upload_unique_asset "$artifact"
done

daemon_release="$(find "$binaries_dir" -name 'daemon-release-*.json' -type f | head -1)"
if [[ -z "$daemon_release" ]]; then
  echo "Missing daemon release metadata" >&2
  exit 1
fi
# Updaters that read the older pointers verify a new daemon with their own chat
# protocol and storage schema, and put their old daemon back when either
# differs. Past these versions the older pointers therefore stay on the last
# release such an updater can verify, whose updater can continue from there.
# See docs/update-recovery.md.
bridge_release=false
if [[ "$(jq -r '"\(.chat_protocol) \(.storage_schema)"' "$daemon_release")" == "3 11" ]]; then
  bridge_release=true
fi

mkdir -p gui-assets
copy_gui_asset() {
  local platform="$1"
  local input_dir="$2"
  local pattern="$3"
  local key="${platform//-/_}"
  local artifact
  artifact="$(find "release-input/$input_dir" -type f -name "$pattern" ! -name '*.sig' | head -1)"
  if [[ -z "$artifact" || ! -f "$artifact.sig" ]]; then
    echo "Missing signed GUI artifact for $platform" >&2
    exit 1
  fi

  local suffix
  case "$(basename "$artifact")" in
    *.app.tar.gz) suffix='.app.tar.gz' ;;
    *)
      echo "Unsupported GUI artifact format for $platform: $(basename "$artifact")" >&2
      exit 1
      ;;
  esac
  local asset="vertebrae-gui-$platform-$UPDATE_VERSION-$UPDATE_BUILD$suffix"
  cp "$artifact" "gui-assets/$asset"
  cp "$artifact.sig" "gui-assets/$asset.sig"
  printf '%s_artifact=gui-assets/%s\n' "$key" "$asset" >> gui-assets/paths.env
  printf '%s_signature=gui-assets/%s.sig\n' "$key" "$asset" >> gui-assets/paths.env
  upload_unique_asset "gui-assets/$asset"
  upload_unique_asset "gui-assets/$asset.sig"
}

: > gui-assets/paths.env
copy_gui_asset darwin-aarch64 "gui-$target" '*.app.tar.gz'
source gui-assets/paths.env

bun scripts/create-gui-update-manifest.mjs \
  --version "$UPDATE_VERSION" \
  --build "$UPDATE_BUILD" \
  --base-url "https://github.com/$GITHUB_REPOSITORY/releases/download/$ARTIFACT_TAG" \
  --darwin-aarch64-artifact "$darwin_aarch64_artifact" \
  --darwin-aarch64-signature "$darwin_aarch64_signature" \
  --output gui-assets/gui-latest-v3.json
gui_pointers=(gui-assets/gui-latest-v3.json)
if [[ "$bridge_release" == true ]]; then
  for pointer in gui-latest-v2.json gui-latest.json; do
    cp gui-assets/gui-latest-v3.json "gui-assets/$pointer"
    gui_pointers+=("gui-assets/$pointer")
  done
fi

# The channel release is a mutable pointer to signed metadata. For master it
# is also the artifact release; for stable it remains a separate pointer.
if [[ "$ARTIFACT_TAG" != "$CHANNEL_TAG" ]]; then
  ensure_release "$CHANNEL_TAG" \
    --target "$UPDATE_SHA" \
    --title "$UPDATE_CHANNEL channel" \
    --notes "Signed channel metadata"
fi
mkdir -p manifests
manifest_args=(
  --channel "$UPDATE_CHANNEL"
  --version "$UPDATE_VERSION"
  --build "$UPDATE_BUILD"
  --target "$target"
  --base-url "https://github.com/$GITHUB_REPOSITORY/releases/download/$ARTIFACT_TAG"
  --gui "$darwin_aarch64_artifact"
  --cli "$(find "$binaries_dir" -name "vtb-$UPDATE_VERSION-*" -type f | head -1)"
  --daemon "$(find "$binaries_dir" -name 'vtb-daemon-*' -type f | head -1)"
  --gate "$(find "$binaries_dir" -name 'vtb-gate-*' -type f | head -1)"
  --daemon-release "$daemon_release"
  --scorer "$(find "$binaries_dir" -name 'vtb-scorer-*' -type f | head -1)"
)
bun scripts/create-release-manifest.mjs "${manifest_args[@]}" \
  --format v2 --output "manifests/latest-v3-$target.json"
component_pointers=("manifests/latest-v3-$target.json")
if [[ "$bridge_release" == true ]]; then
  cp "manifests/latest-v3-$target.json" "manifests/latest-v2-$target.json"
  bun scripts/create-release-manifest.mjs "${manifest_args[@]}" \
    --format "$legacy_format" --output "manifests/latest-$target.json"
  component_pointers+=("manifests/latest-v2-$target.json" "manifests/latest-$target.json")
fi

# Keep what the older pointers still refer to on the rolling channel.
keep_last_bridge_release() {
  local pointer referenced
  mkdir -p bridge
  for pointer in "latest-v2-$target.json" "latest-$target.json" gui-latest-v2.json gui-latest.json; do
    grep -Fxq "$pointer" <<<"$existing_assets" || continue
    gh release download "$CHANNEL_TAG" --pattern "$pointer" --dir bridge --clobber
    record_kept_asset "$pointer"
    referenced="$(jq -r '(.components // .platforms)[].url | split("/") | last' "bridge/$pointer")"
    while IFS= read -r asset_name; do
      record_kept_asset "$asset_name"
    done <<< "$referenced"
  done
}
if [[ "$bridge_release" == false && "$ARTIFACT_TAG" == "$CHANNEL_TAG" ]]; then
  keep_last_bridge_release
fi

if [[ "$ARTIFACT_TAG" != "$CHANNEL_TAG" ]]; then
  gh release upload "$ARTIFACT_TAG" "${component_pointers[@]}" --clobber=false
fi
gh release upload "$CHANNEL_TAG" "${component_pointers[@]}" --clobber
gh release upload "$CHANNEL_TAG" "${gui_pointers[@]}" --clobber
if [[ "$ARTIFACT_TAG" == "$CHANNEL_TAG" ]]; then
  for manifest in "${gui_pointers[@]}" "${component_pointers[@]}"; do
    record_kept_asset "$(basename "$manifest")"
  done
fi

if [[ "$UPDATE_CHANNEL" == "master" && "$ARTIFACT_TAG" == "$CHANNEL_TAG" ]]; then
  current_assets="$(gh release view "$ARTIFACT_TAG" --json assets --jq '.assets[].name')"
  while IFS= read -r asset_name; do
    [ -n "$asset_name" ] || continue
    keep=0
    for kept_asset in "${keep_assets[@]}"; do
      if [[ "$asset_name" == "$kept_asset" ]]; then
        keep=1
        break
      fi
    done
    if [ "$keep" -eq 0 ]; then
      gh release delete-asset "$ARTIFACT_TAG" "$asset_name" --yes
    fi
  done <<< "$current_assets"
fi
