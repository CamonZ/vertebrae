# Documentation Index

This index is the source of truth for project documentation entrypoints.

## Start Here

| Document | Use For |
|----------|---------|
| [Project Overview](project-overview.md) | Workspace layout, crates, build commands, dependency summary |
| [Architecture](architecture.md) | Rust crate architecture, session contracts, Sacrum GraphQL client, GUI, daemon |
| [System Overview](system-overview.md) | Full Vertebrae + Sacrum domain model and AI workflow execution loop |
| [vtb Guide](vtb-guide.md) | CLI guide entrypoint with maintained pages for tasks, dependencies, sections, workflows, steps, and runs |
| [Sacrum Config](SACRUM_CONFIG.md) | Global config file, project matching, and environment overrides |
| [GUI Development](gui-development.md) | Tauri + React development, scripts, frontend state, real-time sync |
| [Releases](releases.md) | Desktop and Headless packages, the signed bundle manifest, how a release is made |
| [Update recovery](update-recovery.md) | Readiness probe, signed daemon metadata, when an update may go back, older clients |
| [Testing](testing.md) | Local test commands, coverage, linting, and acceptance-test constraints |
| [Timing in Rust Tests](rust-test-timing.md) | Patterns for waits, cancellation, Tokio time and process cleanup |
| [Rust Test Timing Inventory](rust-test-timing-inventory.md) | What each timing-sensitive Rust test needs and who owns it, with the first-attempt baseline |
| [Rust Coverage Thread Counts](rust-coverage-threads.md) | Speed and failures of the coverage job at 8, 16 and unset test threads on `homelab` |
| [Forge Build Benchmarks](forge-build-benchmarks.md) | Reproducible macOS Forge edit-to-run benchmarks and Ubuntu 24.04 CI critical-path timings |
| [Git Hooks](git-hooks.md) | Pre-commit hook setup and checks |
| [GUI Acceptance Migration Audit](gui-acceptance-migration-audit.md) | Where each of the 117 original GUI scenarios is covered now, measured savings and open gaps |
| [Skills Audit](skills-audit.md) | Installed skill inventory, live-help validation policy, and Sacrum parity findings |
| [Agent Session Contract](agent-session-contract.md) | Assignment scope, authorization, verification, and handoff |
| [Agent Guidelines](agent-guidelines.md) | Selective project-scoped guideline retrieval and provenance |
| [Agent Context](agent-context/index.md) | Progressive-disclosure docs embedded in the GUI; the root index is injected into local chat developer instructions |

## Fast Paths

- Need to understand what the system does: read [System Overview](system-overview.md), then [Architecture](architecture.md).
- Need to run or script `vtb`: read [vtb Guide](vtb-guide.md), then [Sacrum Config](SACRUM_CONFIG.md).
- Need to work on the GUI: read [GUI Development](gui-development.md), then [Architecture](architecture.md).
- Need to verify changes: read [Testing](testing.md) and [Git Hooks](git-hooks.md).
- Need to implement an assigned unit: read [Agent Session Contract](agent-session-contract.md),
  then [Agent Guidelines](agent-guidelines.md).
- Need to work on providers or replay: read [Architecture](architecture.md) and the
  relevant `crates/harness-*` adapter README.
- Need to change what local chat agents know about Vertebrae: edit `docs/agent-context/`
  (keep docs short, add sub-indexes instead of growing a doc); `crates/agent-context`
  embeds it and its tests enforce links, reachability, size, and index hints.
- Need packaging/update behavior: read [Project Overview](project-overview.md),
  [Releases](releases.md), [Update recovery](update-recovery.md) and
  [Signed updates and release runners](vtb://artifact/70fb1fe1-a189-4ba3-b8d5-41bbe0686282).
