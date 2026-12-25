# Forge Build Performance Benchmarks

This document records the reproducible baseline measurements for the local macOS
edit-to-run loop and the Ubuntu 24.04 GitHub Actions CI critical path, referencing
[`scripts/validate.sh`](../scripts/validate.sh) and
[`.github/workflows/ci.yml`](../.github/workflows/ci.yml).

All Rust builds in the harness invoke `forge` exclusively. Source fixtures are
extracted with `git archive` into disposable temporary directories, and each run
uses an isolated `FORGE_HOME`, `FORGE_STORE`, `FORGE_NATIVE_CACHE`, and
`CARGO_TARGET_DIR` (with `--locked --offline`) so neither the working tree nor
the developer's `~/.forge/store` is modified.

## Reproducing the Benchmark

```bash
python3 scripts/bench-forge-build.py \
  --rev c114d350156156f8bd054285ecc95dc4c8dbd183 \
  --cold-iterations 3 \
  --warm-iterations 5 \
  --concurrent-iterations 3 \
  --concurrency 2 \
  --ci-run-id 51784981623 \
  --ci-run-id 51791109595 \
  --json-out /tmp/forge-bench.json \
  --markdown-out /tmp/forge-bench.md
```

Downstream optimization work can reuse the same harness with `--profile`,
`--cargo-incremental`, `--jobs`, `--concurrency`, and repeatable `--build-arg`
flags.

## Environment and Fixed Revision

| Field | Value |
|---|---|
| Benchmark revision | `c114d350156156f8bd054285ecc95dc4c8dbd183` |
| Target command | `forge build --locked --offline -p vertebrae-cli --bin vtb` |
| Profile | `dev` (`opt-level = 0`, `debug = "line-tables-only"`, `split-debuginfo = "unpacked"`) |
| Local Forge version | `forge v0.2.3 (1a743bd24ca2, stable channel)` |
| CI Forge version (`scripts/install-forge.sh`) | `v0.1.8` (`971009de17c8291a6086274a6cd971573eedddd0`) |
| Rustc / Cargo | `rustc 1.99.1 (58cf8f9c3 2026-10-13)` / `cargo 1.99.1 (5f94df478 2026-08-27)` |
| Host machine | Apple M5 Max, 18 logical CPUs (6P + 12E), 48.0 GB RAM, macOS 27.4 (`26D5036g`) |
| Isolation | `git archive` checkout, temp `FORGE_HOME`/`FORGE_STORE`/`CARGO_TARGET_DIR`, `--offline` |
| Measurement date (UTC) | `2026-12-25T16:35:49Z` |

> **Contention note:** Parallel agent worktrees were active on the same host
> during this baseline capture, which accounts for the wider spread on `cold`
> (`26.217s–51.429s`) and one outlier sample in `shared-edit` (`7.965s`). When
> comparing before/after changes, run on an idle machine or pair repeated runs
> under matching host load.

## Local macOS Edit-to-Run Scenarios

| Scenario | Description | Runs | Samples (s) | Median (s) | Min (s) | Max (s) | Spread (s) | Peak RSS (MB) |
|---|---|---:|---|---:|---:|---:|---:|---:|
| `cold` | Empty `CARGO_TARGET_DIR` and empty isolated `FORGE_STORE` | 3 | 26.217, 43.259, 51.429 | **43.259** | 26.217 | 51.429 | 25.212 | 573.5 |
| `noop` | Warm isolated target and Forge store, no source changes | 5 | 0.746, 0.335, 0.563, 1.142, 0.905 | **0.746** | 0.335 | 1.142 | 0.807 | 142.7 |
| `leaf-edit` | Warm edit to private marker in `crates/cli/src/lib.rs` | 5 | 5.532, 3.408, 3.075, 2.506, 2.025 | **3.075** | 2.025 | 5.532 | 3.507 | 352.5 |
| `shared-edit` | Warm edit to private marker in `crates/core/src/lib.rs` | 5 | 4.126, 3.041, 2.986, 3.198, 7.965 | **3.198** | 2.986 | 7.965 | 4.979 | 445.4 |
| `concurrent` | 2 parallel clean-target checkouts sharing warm isolated `FORGE_STORE` | 3 | 8.816, 6.233, 6.875 | **6.875** | 6.233 | 8.816 | 2.583 | 290.4 (combined) |

For `concurrent`, individual worker build times across all 6 builds were
`8.766s, 8.809s, 6.173s, 6.233s, 6.840s, 6.874s` (median `6.857s`, spread
`2.636s`, aggregate throughput **17.45 builds/min**).

### Isolated Forge Cache State

| Scenario | Compiled Units (before → after) | Store Reuses (before → after) | Incremental Sessions | C/C++ Objects (after) |
|---|---:|---:|---:|---:|
| `cold` | 0 → 247 (1,915 files, 727.3 MB) | 0 → 0 | 0 | 310 (81.5 MB, 9 reuses) |
| `noop` | 247 → 247 | 0 → 0 | 0 | 310 |
| `leaf-edit` | 247 → 247 | 0 → 0 | 0 | 310 |
| `shared-edit` | 247 → 247 | 0 → 0 | 0 | 310 |
| `concurrent` | 247 → 247 | 0 → 1,482 (`1,417.2s` rustc skipped, `4.36 GB` cloned) | 0 | 315 (1,915 reuses, `278.3s` skipped) |

Key observations:
- **Cross-worktree reuse works at 100% hit rate for clean targets:** `247` units
  × `6` concurrent clean-target builds = `1,482` exact store reuses, cutting two
  parallel fresh-target builds from `43.259s` (cold) to `6.875s` wall time.
- **Incremental sessions remained 0:** Under default environment settings,
  `leaf-edit` (`3.075s`) and `shared-edit` (`3.198s`) recorded `0` Forge
  incremental sessions. Evaluating `CARGO_INCREMENTAL` (`unset` / `0` / `1`) is
  the direct next step for incremental optimization.

## Ubuntu 24.04 CI Stage Durations and Critical Path

Measured from GitHub Actions workflow `CI` (`.github/workflows/ci.yml`) on two
fixed `master` commits:
- **All-green baseline:** run `51784981623` on `cc9ac40faaa3d15f6999e6d58222029c990b0be5` (total wall time **915.0s** / 15m 15s).
- **HEAD revision:** run `51791109595` on `c114d350156156f8bd054285ecc95dc4c8dbd183` (total wall time **714.0s** / 11m 54s; `Rust coverage` failed at `575.0s` inside instrumented tests, skipping TLA+ conformance and cache save).

### Branch Critical-Path Comparison

| CI Branch | Green Run `51784981623` (`cc9ac40faaa3`) | HEAD Run `51791109595` (`c114d3501561`) |
|---|---:|---:|
| **Lean verification** (`Build Lean proof dependencies` → slowest `Lean proof (*)` → `Check & Test`) | **904.0s** (critical path) | **704.0s** (critical path) |
| **Rust coverage** (`Rust coverage` → `Check & Test`) | 696.0s | 644.0s (failed) |
| **Rust checks** (`Rust checks` → `Check & Test`) | 431.0s | 446.0s |
| **GUI tests** (slowest of 4 shards → `Check & Test`) | 175.0s | 154.0s |
| **GUI static checks** → `Check & Test` | 128.0s | 98.0s |
| **History window model** → `Check & Test` | 45.0s | 50.0s |

### Job and Step Breakdown (Green Run `51784981623`, `cc9ac40faaa3`)

| Job | Conclusion | Queue (s) | Duration (s) | Key Stage Breakdown |
|---|---|---:|---:|---|
| `Rust coverage` | success | 5.0 | **691.0** | Instrumented tests + 75% gate: `513.0s`; TLA+ trace conform: `71.0s`; cache restore: `32.0s`; ccache setup: `30.0s`; cache save: `13.0s`; Forge install: `12.0s`; Rust install: `10.0s` |
| `Build Lean proof dependencies` | success | 4.0 | **535.0** | Extract Rust + compile Lean/Mathlib: `436.0s`; remove Android SDK: `69.0s`; upload artifact: `22.0s` |
| `Rust checks` | success | 3.0 | **426.0** | `scripts/validate.sh rust-checks`: `261.0s`; cache restore: `49.0s`; container init: `30.0s`; cache save: `29.0s`; chown: `11.0s`; Forge install: `10.0s`; stop containers: `10.0s` |
| `Lean proof (replay)` | success | 542.0 | **364.0** | Download artifact: `229.0s`; remove Android SDK: `75.0s`; verify proof: `51.0s` |
| `Lean proof (review-anchors)` | success | 542.0 | **263.0** | Download + extract + verify proof |
| `Lean proof (catalog-sync)` | success | 542.0 | **238.0** | Download artifact: `104.0s`; remove Android SDK: `74.0s`; verify proof: `51.0s` |
| `GUI tests (3/4)` | success | 4.0 | **170.0** | Slowest Vitest shard |
| `Lean proof (turn-delivery)` | success | 541.0 | **156.0** | Download + extract + verify proof |
| `GUI tests (2/4)` | success | 4.0 | **143.0** | Vitest shard |
| `Lean proof (stream-cursor)` | success | 541.0 | **138.0** | Download + extract + verify proof |
| `GUI tests (4/4)` | success | 4.0 | **124.0** | Vitest shard |
| `GUI static checks` | success | 4.0 | **123.0** | Bun static checks + Python acceptance tests |
| `GUI tests (1/4)` | success | 4.0 | **113.0** | Vitest shard |
| `History window model` | success | 4.0 | **40.0** | TLA+ model checks |
| `Check & Test` | success | 909.0 | **5.0** | Aggregate gate |

## Measured Tradeoffs and Takeaways

1. **CI critical path is Lean (`904s`), followed by `Rust coverage` (`691s`).**
   Shortening Lean alone exposes `Rust coverage` as the next bottleneck; both
   must improve to reduce PR wall time below 10 minutes.
2. **Instrumented coverage dominates Rust CI (`513s–575s` vs `261s–284s` for `Rust checks`).**
   `scripts/validate.sh rust-coverage` runs `forge test --llvm` into a fresh
   temporary `CARGO_TARGET_DIR` every time, relying on `FORGE_STORE` + `ccache`.
3. **Local vs CI Forge version skew:** Local macOS runs `forge v0.2.3`, whereas
   CI pins `v0.1.8` in `scripts/install-forge.sh`. Aligning versions is required
   before generalizing local Forge cache behavior directly to CI.
4. **Harness isolation tradeoff:** Using `git archive` plus a fresh
   `FORGE_HOME` guarantees zero developer cache mutation and deterministic cold
   measurements, at the cost of ~43s per cold iteration.
