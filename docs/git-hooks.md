# Git Hooks

## Setup

Run the setup script to configure git hooks and install dependencies:

```bash
./scripts/setup.sh
```

This script:
- Configures git to use the hooks in `.githooks/`
- Installs GUI npm dependencies (required for pre-commit tests)
- Verifies Rust toolchain and `cargo-llvm-cov`

### Manual Setup

```bash
git config core.hooksPath .githooks
cd crates/gui && npm install
```

## Pre-commit Hook

The `.githooks/pre-commit` script runs these checks:

**Rust:**
1. `cargo fmt --check` — code formatting
2. `cargo clippy --quiet -- -D warnings` — no linting warnings
3. `cargo llvm-cov --quiet --workspace --exclude acceptance --exclude gui-acceptance --exclude daemon-acceptance --fail-under-lines 75` — tests pass with >= 75% line coverage

**GUI (React):**
4. `npm run lint:css` (in `crates/gui`) runs Biome and verifies that CSS color literals and font sizes live in `src/styles/tokens.css`, and that TypeScript sources use the type-scale size classes.
5. `npm run lint`, `npm run typecheck` and `npm run typecheck:strict` (in `crates/gui`) run ESLint and tsc under the strict lint ratchet; see [Strict lint ratchet](testing.md#strict-lint-ratchet).
6. `npm run test` (in `crates/gui`) runs the React and TypeScript tests.

## Bypassing Hooks

In emergencies only:

```bash
git commit --no-verify -m "emergency fix"
```
