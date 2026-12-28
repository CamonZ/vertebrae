#!/usr/bin/env bash
# Installs the pinned everystate once per checkout and prints the path to run.
# Every caller uses this script, so this is the only place that names a version.
set -euo pipefail

version=0.4.13
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
dir="$repo_root/target/verification/everystate-$version"
checker="$dir/node_modules/.bin/everystate"

if [[ ! -x "$checker" ]]; then
  mkdir -p "${dir%/*}"
  staging=$(mktemp -d "$dir.XXXXXX")
  trap 'rm -rf "$staging"' EXIT
  npm install --prefix "$staging" --no-audit --no-fund --loglevel=error "everystate@$version" >&2
  # Concurrent callers each write their own copy, and the first rename wins. No
  # caller can run a binary that another is still writing (ETXTBSY on Linux).
  python3 -c 'import os, sys; os.rename(*sys.argv[1:])' "$staging" "$dir" 2>/dev/null || [[ -x "$checker" ]] || {
    echo "everystate was not installed at $checker" >&2
    exit 1
  }
fi
echo "$checker"
