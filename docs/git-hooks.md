# Git Hooks

## Setup

Run the setup script to configure git hooks and install dependencies:

```bash
./scripts/setup.sh
```

This script:
- Configures git to use the hooks in `.githooks/`
- Installs GUI dependencies with Bun (required for pre-commit tests)
- Verifies Rust toolchain and `cargo-llvm-cov`

### Manual Setup

```bash
git config --local core.hooksPath .githooks
cd crates/gui && bun install --frozen-lockfile
```

Linked worktrees share this setting. Keep `.githooks` relative so each commit
runs the hook from its own checkout. To repair an old absolute setting, rerun
the Git command above. From the worktree root, `git rev-parse --git-path hooks/pre-commit`
should print `.githooks/pre-commit`.

## Pre-commit Hook

The `.githooks/pre-commit` script runs these checks:

**Rust:**
1. `forge fmt --check` — code formatting
2. `forge clippy --quiet -- -D warnings` — no linting warnings
3. `scripts/validate.sh rust-coverage` — tests pass with >= 75% line coverage (via `forge test --llvm` + `forge llvm-cov`)

**GUI (React):**
4. `bun run lint:css` (in `crates/gui`) runs Biome and verifies that CSS color literals and font sizes live in `src/styles/tokens.css`, and that TypeScript sources use the type-scale size classes.
5. `bun run lint`, `bun run typecheck` and `bun run typecheck:strict` (in `crates/gui`) run ESLint and tsc under the strict lint ratchet; see [Strict lint ratchet](testing.md#strict-lint-ratchet).
6. `bun run test` (in `crates/gui`) runs the React and TypeScript tests.

## Bypassing Hooks

In emergencies only:

```bash
git commit --no-verify -m "emergency fix"
```
