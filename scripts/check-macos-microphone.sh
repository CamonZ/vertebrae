#!/bin/bash
# Checks that a packaged app may ask for the microphone. A signed release runs
# with the hardened runtime, where that also needs an entitlement.
set -euo pipefail

app=${1:?expected the packaged app}
if ! plutil -extract NSMicrophoneUsageDescription raw -o - "$app/Contents/Info.plist" | grep -q .; then
  echo "$app does not say why it uses the microphone" >&2
  exit 1
fi
entitlements=$(codesign --display --entitlements - --xml "$app")
if ! plutil -extract 'com\.apple\.security\.device\.audio-input' raw -o - - <<< "$entitlements" | grep -qx true; then
  echo "$app is signed without the microphone entitlement" >&2
  exit 1
fi
