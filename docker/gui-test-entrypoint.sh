#!/usr/bin/env bash
set -euo pipefail
feature_args=()
if [ -n "${VTB_ACCEPTANCE_FEATURE_GLOB:-}" ]; then
    feature_args=(--input "$VTB_ACCEPTANCE_FEATURE_GLOB")
fi
source /app/docker/acceptance-timing.sh
ACCEPTANCE_SUITE=gui
source /app/docker/acceptance-runtime.sh
cleanup() {
    for process_id in "${TAURI_DRIVER_PID:-}" "${CHAT_DAEMON_PID:-}" "${VITE_PID:-}" "${XVFB_PID:-}"; do
        if [ -n "$process_id" ]; then
            kill "$process_id" 2>/dev/null || true
        fi
    done
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Copy the base config to a writable location — tests need to register/unregister
# per-scenario projects into this file.
cp /root/.config/vertebrae/config.toml.base /root/.config/vertebrae/config.toml

# Start Xvfb manually (xvfb-run's SIGUSR1-based readiness check is unreliable
# in Docker containers). Poll with xdpyinfo instead.
# Clean up any lock left by a previous run first.
pkill -f "Xvfb :99" 2>/dev/null || true
rm -f /tmp/.X99-lock
echo "==> Starting Xvfb on :99..."
Xvfb :99 -screen 0 1280x1024x24 -nolisten tcp &
XVFB_PID=$!
export DISPLAY=:99

for i in $(seq 1 40); do
    if xdpyinfo -display :99 >/dev/null 2>&1; then
        echo "==> Xvfb ready"
        break
    fi
    if [ $i -eq 40 ]; then
        echo "ERROR: Xvfb did not become ready in time"
        exit 1
    fi
    sleep 0.5
done

# Install frontend dependencies
cd /app/crates/gui
if [ "${VTB_ACCEPTANCE_PREBUILT:-0}" != 1 ]; then
    echo "==> Installing frontend dependencies..."
    acceptance_time bun-install bun install --frozen-lockfile
else
    echo "==> Using frontend dependencies from the prebuilt runtime"
fi

# Start Vite dev server in the background — the debug Tauri binary connects to
# localhost:1420 rather than serving embedded assets.
echo "==> Starting Vite dev server on port 1420..."
bun run --bun dev &
VITE_PID=$!

# Wait for Vite to be ready
for i in $(seq 1 30); do
    if curl -sf http://localhost:1420 >/dev/null 2>&1; then
        echo "==> Vite dev server ready"
        break
    fi
    if [ $i -eq 30 ]; then
        echo "ERROR: Vite dev server did not become ready in time"
        exit 1
    fi
    sleep 1
done
cd /app

# Stage the vtb/vtb-daemon/vtb-gate/vtb-scorer sidecars before building the GUI: Tauri's build
# script validates that every `externalBin` declared in tauri.conf.json exists
# for the active target triple, so they must be present first.
if [ "${VTB_ACCEPTANCE_PREBUILT:-0}" != 1 ]; then
    echo "==> Staging vtb/vtb-daemon/vtb-gate/vtb-scorer sidecars (debug)..."
    acceptance_time build-sidecars env SIDECAR_PROFILE=debug bun /app/crates/gui/scripts/prepare-sidecars.mjs

    # Build the Tauri app and mock-claude (debug mode for speed). The sidecars
    # were already built by the sidecar staging step above.
    echo "==> Building Tauri app, mock Claude/Codex binaries..."
    acceptance_time build-gui env VERTEBRAE_BUNDLE_SIDECARS=1 forge build --locked -p gui --bin gui --quiet
    acceptance_time build-mocks forge build --locked -p daemon-acceptance --bin mock-claude --bin mock-codex --quiet

fi

# Install the component binaries that the GUI expects to find on a normal
# machine. The files in data_bin are the managed install; ~/.local/bin contains
# only the user-facing symlinks. This keeps the acceptance precondition aligned
# with installer::installed_at_symlink_path instead of using marker files.
echo "==> Installing prebuilt GUI component binaries..."
GUI_DATA_BIN="/root/.local/share/vertebrae/bin"
GUI_LINK_BIN="/root/.local/bin"
mkdir -p "$GUI_DATA_BIN" "$GUI_LINK_BIN"
export PATH="$GUI_LINK_BIN:$PATH"
for component in vtb vtb-daemon vtb-gate; do
    source_binary="/app/target/debug/$component"
    if [ ! -x "$source_binary" ]; then
        echo "ERROR: expected GUI component binary at $source_binary"
        exit 1
    fi
    install -m 0755 "$source_binary" "$GUI_DATA_BIN/$component"
    rm -f "$GUI_LINK_BIN/$component"
    ln -s "$GUI_DATA_BIN/$component" "$GUI_LINK_BIN/$component"
done

for component in vtb vtb-daemon vtb-gate; do
    test -L "$GUI_LINK_BIN/$component"
    test "$(readlink "$GUI_LINK_BIN/$component")" = "$GUI_DATA_BIN/$component"
    test -x "$GUI_LINK_BIN/$component"
    command -v "$component" >/dev/null
done
echo "==> GUI component prerequisites installed in $GUI_DATA_BIN"

# Install mock-claude where the daemon expects it.
ln -sf /app/target/debug/mock-claude /usr/local/bin/mock-claude
ln -sf /app/target/debug/mock-codex /usr/local/bin/mock-codex
export CLAUDE_CODE_PATH=/usr/local/bin/mock-claude
export CODEX_PATH=/usr/local/bin/mock-codex
mkdir -p /mocks
export MOCK_OUTPUT_DIR=/mocks
export VTB_GUI_ACCEPTANCE_FIXTURE_WRITES=1
# The GUI inherits this from tauri-driver; gate chat scenarios read the mock
# harness launches back from it (gui_acceptance::HARNESS_CAPTURE_DIR).
export MOCK_CAPTURE_DIR=/tmp/gui-acceptance-harness-capture

# Start tauri-driver in the background on port 4444
echo "==> Starting tauri-driver on port 4444..."
# Desktop enrollment must not turn the chat-only daemon into a second
# workflow runner. Only the desktop reads through this link. Both writers
# (the scenario CLI and local-server) share the real config directory.
desktop_config=$(mktemp -d)
mkdir -p "$desktop_config/vertebrae"
ln -s "$HOME/.config/vertebrae/config.toml" "$desktop_config/vertebrae/config.toml"
export GUI_ACCEPTANCE_DESKTOP_CONFIG="$desktop_config/vertebrae"
XDG_CONFIG_HOME="$desktop_config" tauri-driver --port 4444 &
TAURI_DRIVER_PID=$!

# Check the listening socket instead of paying a fixed startup delay.
for i in $(seq 1 100); do
    if (echo > /dev/tcp/127.0.0.1/4444) 2>/dev/null; then
        break
    fi
    if ! kill -0 "$TAURI_DRIVER_PID" 2>/dev/null || [ "$i" -eq 100 ]; then
        echo "ERROR: tauri-driver failed to become ready" >&2
        exit 1
    fi
    sleep 0.1
done

echo "==> Running GUI acceptance tests..."
if [ "${VTB_ACCEPTANCE_PREBUILT:-0}" != 1 ]; then
    acceptance_time build-tests forge test --locked -p gui-acceptance --test gui_acceptance --no-run --message-format=json > /tmp/gui-acceptance-build.jsonl
fi
status=0
if [ "${GUI_ACCEPTANCE_PODMAN_ONLY:-0}" != 1 ]; then
    # Share the container's disposable config directory. Atomic project writes
    # replace config.toml, which would sever a symlink to the individual file.
    vtb-daemon > /tmp/gui-chat-daemon.log 2>&1 &
    CHAT_DAEMON_PID=$!
    for attempt in $(seq 1 100); do
        if [ -S "$HOME/.local/share/vertebrae/ipc/chat-runtime.sock" ]; then break; fi
        if ! kill -0 "$CHAT_DAEMON_PID" 2>/dev/null || [ "$attempt" -eq 100 ]; then
            echo "GUI chat daemon failed to start" >&2
            exit 1
        fi
        sleep 0.1
    done

    if [ "${VTB_ACCEPTANCE_PREBUILT:-0}" = 1 ]; then
        cd /app/crates/gui-acceptance
        acceptance_time scenarios "$VTB_ACCEPTANCE_TEST_BINARY" "${feature_args[@]}" "$@" || status=$?
    else
        acceptance_time scenarios forge test --locked -p gui-acceptance --test gui_acceptance -- "${feature_args[@]}" "$@" || status=$?
    fi
fi
podman_status=0
acceptance_time podman-scenarios /app/docker/gui-podman-entrypoint.sh || podman_status=$?
if [ "$status" -ne 0 ]; then exit "$status"; fi
exit "$podman_status"
