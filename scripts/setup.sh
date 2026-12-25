#!/bin/bash
# Setup script for vertebrae development environment
# Configures git hooks and installs dependencies

set -e

echo "Setting up vertebrae development environment..."

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

bun_version=1.4.2
if ! command -v bun >/dev/null || [[ $(bun --version) != "$bun_version" ]]; then
    echo "Install Bun $bun_version from https://bun.sh/docs/installation and rerun setup." >&2
    exit 1
fi

echo "==> Checking Node.js..."
node --version

echo "==> Checking Rust toolchain..."
rustc --version

if [[ ${VTB_RUST_DRIVER:-forge} == forge ]]; then
    export FORGE_HOME="${FORGE_HOME:-$HOME/.forge}"
    scripts/install-forge.sh
    echo "    Add $FORGE_HOME/bin to your shell PATH for local builds."
fi

echo "==> Installing GUI dependencies..."
(cd crates/gui && bun install --frozen-lockfile)

echo "==> Configuring git hooks..."
git config --local core.hooksPath .githooks

# Check for cargo-llvm-cov (optional but needed for coverage)
echo "==> Checking for cargo-llvm-cov..."
if cargo llvm-cov --version &> /dev/null; then
    echo "    cargo-llvm-cov found"
else
    echo "    WARNING: cargo-llvm-cov not found. Install with: cargo install cargo-llvm-cov"
    echo "    (Required for pre-commit coverage checks)"
fi

echo ""
echo "Setup complete! You can now:"
echo "  - Run '${VTB_RUST_DRIVER:-forge} build' to build the project"
echo "  - Run 'cd crates/gui && bun run tauri:dev' to start the GUI"
echo "  - Commits will automatically run tests and linting"
