#!/usr/bin/env bash
set -euo pipefail

forge_version=v0.2.3
forge_revision=1a743bd24ca2e8a974fd0e7007f985ef19d27873
export FORGE_HOME="${FORGE_HOME:-$HOME/.forge}"
export PATH="$FORGE_HOME/bin:$PATH"

if ! "$FORGE_HOME/bin/forge" --forge-version 2>/dev/null | grep "^forge $forge_version " >/dev/null; then
    installer=$(mktemp)
    trap 'rm -f "$installer"' EXIT
    curl -q --proto '=https' --tlsv1.2 -fsSL \
        "https://raw.githubusercontent.com/0xtlt/forge/$forge_revision/install.sh" -o "$installer"
    sh "$installer" --version "$forge_version"
fi

"$FORGE_HOME/bin/forge" doctor
