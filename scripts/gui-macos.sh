#!/usr/bin/env bash
set -euo pipefail

usage="Usage: $0 {start [--use-host-logins]|status|logs|shell|stop}"
host_logins=false
(( $# <= 2 )) || { echo "$usage" >&2; exit 2; }
case "${1:-}:${2:-}" in
    start:--use-host-logins) host_logins=true ;;
    start:|status:|logs:|shell:|stop:) ;;
    *) echo "$usage" >&2; exit 2 ;;
esac

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
if [[ $(uname -s) != Darwin ]]; then
    echo "Run this launcher on macOS." >&2
    exit 1
fi
hash_key() { printf '%s' "$1" | shasum -a 256 | cut -c1-16; }
key=$(hash_key "$root")
app_home="$root/test-output/macos-gui-home"
short_home="/tmp/vtb-home-$key"
# Another script can run the backend and name its URL and a separate app home
# inside this checkout. This launcher then only manages the app and its daemon.
if [[ -n ${VTB_GUI_BACKEND_URL:-} ]]; then
    app_home="${VTB_GUI_APP_HOME:?Set VTB_GUI_APP_HOME with VTB_GUI_BACKEND_URL}"
    short_home="/tmp/vtb-home-$(hash_key "$app_home")"
fi
unset VTB_PROJECT_ID VTB_HOST_LOGINS_CHECKOUT
export VTB_WORKTREE_DAEMON_DIR="$app_home/daemon"
worktree_daemon() {
    python3 "$root/scripts/worktree-daemon.py" "$VTB_WORKTREE_DAEMON_DIR" "$@"
}
export SEED_TOKEN="${SEED_TOKEN:-sac_dev-local-token}"
# The Vite dev server port; set another to run beside a checkout holding 1420.
port="${GUI_DEV_PORT:-1420}"
[[ $port =~ ^[0-9]+$ ]] || { echo "GUI_DEV_PORT must be a port number." >&2; exit 2; }
if [[ -n ${VTB_GUI_BACKEND_URL:-} ]]; then
    compose() { echo "Backend is managed elsewhere: $VTB_GUI_BACKEND_URL" >&2; }
    backend_url() { printf '%s' "$VTB_GUI_BACKEND_URL"; }
else
    context=$(docker context show)
    case "$context" in
        colima|colima-*) ;;
        *) echo "Select a running Colima Docker context with DOCKER_CONTEXT." >&2; exit 1 ;;
    esac
    compose() {
        docker --context "$context" compose -p "vtb-macos-$key" \
            -f "$root/docker-compose.dev.yml" -f - "$@" <<'YAML'
services:
  postgres:
    image: public.ecr.aws/docker/library/postgres:17-alpine
  sacrum:
    ports: !override
      - "127.0.0.1::4000"
YAML
    }
    backend_url() {
        local binding
        binding=$(compose port sacrum 4000) || return
        printf 'http://localhost:%s' "${binding##*:}"
    }
fi

case "$1" in
    start)
        if lsof -nP -iTCP:"$port" -sTCP:LISTEN >/dev/null; then
            echo "Port $port is already in use by a host process; set GUI_DEV_PORT to another." >&2
            exit 1
        fi
        compose up -d --wait postgres sacrum
        compose run --rm -T --no-deps seeder
        url=$(backend_url)
        config="$app_home/Library/Application Support/vertebrae"
        mkdir -p "$config"
        if [[ ! -e "$config/config.toml" ]]; then
            (umask 077; export url; export config_path="$config/config.toml"; python3 - <<'PYTHON'
import json
import os

with open(os.environ["config_path"], "x") as config:
    config.write("[sacrum]\n")
    config.write("url = " + json.dumps(os.environ["url"]) + "\n")
    config.write("token = " + json.dumps(os.environ["SEED_TOKEN"]) + "\n")
PYTHON
            )
        fi
        printf 'Worktree: %s\nBackend: %s\n' "$root" "$url"
        cd "$root/crates/gui"
        # Forge's backend and store live in the host home even when Tauri
        # and its subprocesses use the isolated application home.
        export FORGE_HOME="${FORGE_HOME:-$HOME/.forge}"
        export PATH="$FORGE_HOME/bin:$PATH"
        # Install dependencies with the normal host home. Scope app processes
        # to the worktree home once Bun starts Tauri.
        bun install --frozen-lockfile
        node_bin=$(node -p 'process.execPath')
        bun_bin=$(bun -e 'console.log(process.execPath)')
        export PATH="$(dirname "$node_bin"):$(dirname "$bun_bin"):$PATH"
        export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
        # Claude and Codex keep their state, history and logins in the app
        # home by default. With --use-host-logins they share the host's:
        # Claude reads its token from the login Keychain, which resolves
        # through $HOME, and Codex uses its real home so token refreshes stay
        # shared. Either way Codex's home stays short enough for the Unix
        # socket length limit.
        mkdir -p "$app_home/Library" "$app_home/.local"
        if [[ -L "$app_home/.local/bin" ]]; then
            unlink "$app_home/.local/bin"
        fi
        for entry in Library/Keychains .claude .claude.json; do
            if [[ $host_logins == true ]]; then
                if [[ -e "$HOME/$entry" && ! -e "$app_home/$entry" ]]; then
                    ln -s "$HOME/$entry" "$app_home/$entry"
                fi
            elif [[ -L "$app_home/$entry" ]]; then
                # Drop links left by an earlier --use-host-logins run.
                rm "$app_home/$entry"
            fi
        done
        if [[ $host_logins == true ]]; then
            export VTB_HOST_LOGINS_CHECKOUT="$root"
            export CODEX_HOME="${CODEX_HOME:-$HOME/.codex}"
        else
            export CODEX_HOME="/tmp/vtb-codex-$key"
            mkdir -p -m 700 "$CODEX_HOME"
        fi
        # The tool binaries hold no credentials; use the host installs.
        for tool in claude:CLAUDE_CODE_PATH codex:CODEX_PATH; do
            if path=$(command -v "${tool%%:*}"); then export "${tool#*:}=$path"; fi
        done
        if [[ -n ${VTB_GUI_BACKEND_URL:-} ]]; then
            # Codex's detached server would outlive the app home and keep the
            # daemon's lease. An app that only observes does without Codex.
            export CODEX_PATH="$app_home/no-codex"
        fi
        # The scorer's socket lives under the app's data directory; reach
        # the app home through a short link so it fits the socket length limit.
        ln -sfn "$app_home" "$short_home"
        export HOME="$short_home" VTB_URL="$url" VTB_TOKEN="$SEED_TOKEN"
        # Leave CARGO_INCREMENTAL and CARGO_PROFILE_DEV_DEBUG unset by default
        # so Forge keeps local incremental compilation fast while reusing
        # [profile.dev] store units across worktrees; explicit overrides pass through.
        export SIDECAR_PROFILE="${SIDECAR_PROFILE:-debug}"
        export GUI_DEV_PORT="$port"
        export PATH="$root/target/debug:$HOME/.local/bin:$PATH"
        exec bun run tauri:dev ${VTB_GUI_FEATURES:+--features "$VTB_GUI_FEATURES"}
        ;;
    status)
        pid=$(worktree_daemon status)
        if [[ $pid == 0 ]]; then
            echo "Worktree daemon stopped"
        else
            echo "Worktree daemon PID $pid"
        fi
        compose ps --all
        ;;
    logs) compose logs --follow --tail 80 sacrum postgres ;;
    shell)
        url=$(backend_url)
        # Match the default app's Codex home, for provider sign-in.
        export CODEX_HOME="/tmp/vtb-codex-$key"
        mkdir -p -m 700 "$CODEX_HOME"
        export HOME="$app_home" VTB_URL="$url" VTB_TOKEN="$SEED_TOKEN"
        export PATH="$root/target/debug:$HOME/.local/bin:$PATH"
        cd "$root"
        exec "${SHELL:-/bin/bash}"
        ;;
    stop)
        worktree_daemon stop || { echo "Backend left running." >&2; exit 1; }
        compose down
        ;;
esac
