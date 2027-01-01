#!/usr/bin/env bash
# Check the contents, architecture and versions of a built installation package.
# It runs the packaged tools, so it needs a machine of the package's target.

set -euo pipefail

usage="usage: check-release-bundle.sh <bundle> <target> <version>"
bundle=${1:?$usage}
target=${2:?$usage}
version=${3:?$usage}
tools=(vtb vtb-daemon vtb-gate vtb-scorer)

fail() {
  echo "$(basename "$bundle"): $*" >&2
  exit 1
}

contents="$(mktemp -d)"
cleanup() {
  if [[ -d "$contents/disk" ]]; then
    hdiutil detach -quiet "$contents/disk" || true
  fi
  rm -rf "$contents"
}
trap cleanup EXIT

case "$(basename "$bundle")" in
  vertebrae-desktop-*.dmg)
    mkdir "$contents/disk"
    hdiutil attach -quiet -nobrowse -readonly -mountpoint "$contents/disk" "$bundle"

    app="$contents/disk/Vertebrae.app/Contents"
    directory="$app/MacOS"
    executables=(gui "${tools[@]}")

    app_version="$(plutil -extract CFBundleShortVersionString raw "$app/Info.plist")"
    [[ "$app_version" == "$version" ]] || fail "the app is $app_version, expected $version"
    ;;
  vertebrae-headless-*.tar.gz)
    name="$(basename "$bundle" .tar.gz)"
    expected="$(printf '%s\n' "$name/LICENSE" "$name/licenses/llama.cpp-LICENSE" "${tools[@]/#/$name/}" | LC_ALL=C sort)"
    actual="$(tar -tzf "$bundle" | grep -v '/$' | LC_ALL=C sort)"
    [[ "$actual" == "$expected" ]] || fail "unexpected contents:"$'\n'"$actual"

    tar -xzf "$bundle" -C "$contents"
    directory="$contents/$name"
    executables=("${tools[@]}")
    ;;
  *) fail "not a release bundle" ;;
esac

case "$target" in
  aarch64-apple-darwin) architecture='^Mach-O 64-bit executable arm64$' ;;
  x86_64-unknown-linux-gnu) architecture='^ELF 64-bit LSB .*executable, x86-64,' ;;
  *) fail "unsupported target $target" ;;
esac

for executable in "${executables[@]}"; do
  [[ -x "$directory/$executable" ]] || fail "$executable is missing or not executable"
  kind="$(file -b "$directory/$executable")"
  [[ "$kind" =~ $architecture ]] || fail "$executable is not built for $target: $kind"
done

for tool in "${tools[@]}"; do
  reported="$("$directory/$tool" --version)"
  [[ "$reported" == "$tool $version" ]] || fail "$tool reports '$reported', expected version $version"
done

echo "$(basename "$bundle"): contents, $target and version $version are correct"
