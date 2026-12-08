#!/usr/bin/env bash
set -euo pipefail

forge_version=v0.1.8
forge_revision=971009de17c8291a6086274a6cd971573eedddd0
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
