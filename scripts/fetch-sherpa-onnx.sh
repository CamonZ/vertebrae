#!/bin/bash
# Downloads the sherpa-onnx libraries that the desktop app links for dictation,
# checks them and prints their folder, for SHERPA_ONNX_ARCHIVE_DIR. Without that
# variable the sherpa-onnx-sys build script downloads the same file unchecked.
set -euo pipefail

target=${1:?expected a target triple}
folder=${2:?expected a folder for the archive}
# The version in crates/dictation/Cargo.toml.
version=2.0.4
case "$target" in
  aarch64-apple-darwin)
    platform=osx-arm64
    checksum=9ad41dac6b0dec78a6750a494eb596c9eadce91e0f232bfe1b361b1ced7cd25e
    ;;
  x86_64-apple-darwin)
    platform=osx-x64
    checksum=70a47de34c8a1708d80720940b3f197fefef690fd6837e1cbb1772527041a9a2
    ;;
  *)
    echo "The app does not link sherpa-onnx on $target" >&2
    exit 1
    ;;
esac

archive="sherpa-onnx-v$version-$platform-static-lib.tar.bz2"
mkdir -p "$folder"
folder=$(cd "$folder" && pwd -P)
curl --fail --silent --show-error --location --retry 3 --output "$folder/$archive" \
  "https://github.com/k2-fsa/sherpa-onnx/releases/download/v$version/$archive"
if ! shasum -a 256 --check --status <<< "$checksum  $folder/$archive"; then
  rm -f "$folder/$archive"
  echo "$archive does not match its pinned checksum" >&2
  exit 1
fi
echo "$folder"
