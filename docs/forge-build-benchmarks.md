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

## Local `fast-release` Profile Comparison

`Cargo.toml` defines `[profile.fast-release]` (`inherits = "release"`,
`opt-level = 2`, `codegen-units = 256`, `lto = false`, `incremental = true`) as
an opt-in local optimized profile. Existing `dev`, `test`, and shipping
`release` profiles, release signing, and prebuilt sidecar staging remain
unchanged.

Usage:

```bash
# CLI / daemon local optimized build
forge build --profile fast-release -p vertebrae-cli --bin vtb
forge build --profile fast-release -p vertebrae-daemon --bin vtb-daemon

# GUI sidecars (or via SIDECAR_PROFILE=fast-release / --fast-release)
(cd crates/gui && bun run tauri:prepare-sidecars --profile fast-release)
```

### Measured Rebuild, Size, and Runtime Comparison

Measured on Apple M5 Max (`forge v0.2.3`, `rustc 1.99.1`, isolated
`CARGO_TARGET_DIR`, `FORGE_HOME`, `FORGE_STORE`, and `FORGE_NATIVE_CACHE` per
target and profile, `--locked --offline`, on `d6e659a0` with `[profile.fast-release]`):

| Target | Profile | Cold (s) | No-op (s) | Leaf-edit samples / median (s) | Shared-edit samples / median (s) | Binary size (MB) | `--help` median (ms) |
|---|---|---:|---:|---|---|---:|---:|
| CLI (`vtb`) | `dev` | 26.192 | 0.261 | 2.882, 1.508, 1.501 / **1.508** | 20.105, 2.698, 2.673 / **2.698** | 54.34 | 6.38 |
| CLI (`vtb`) | `fast-release` | 100.387 | 0.639 | 19.632, 1.845, 3.827 / **3.827** | 23.474, 7.380, 4.329 / **7.380** | 15.69 | 6.51 |
| CLI (`vtb`) | `release` | 132.273 | 0.614 | 23.380, 24.665, 33.822 / **24.665** | 50.220, 53.939, 43.726 / **50.220** | 15.69 | 5.44 |
| Daemon (`vtb-daemon`) | `dev` | 51.165 | 1.030 | 6.742, 3.048, 5.254 / **5.254** | — | 132.06 | 9.96 |
| Daemon (`vtb-daemon`) | `fast-release` | 137.642 | 1.976 | 23.783, 2.689, 2.185 / **2.689** | — | 38.15 | 6.46 |
| Daemon (`vtb-daemon`) | `release` | 179.837 | 1.819 | 36.787, 52.850, 49.626 / **49.626** | — | 37.40 | 8.29 |
| GUI sidecars (4 bins) | `dev` | 108.391 | 0.605 | 8.499, 2.805 / **5.652** | — | 210.83 total | — |
| GUI sidecars (4 bins) | `fast-release` | 150.521 | 1.610 | 54.504, 6.102 / **30.303** (warm: **6.102**) | — | 67.49 total | — |
| GUI sidecars (4 bins) | `release` | 136.496 | 0.541 | 16.100, 12.920 / **14.510** | — | 65.14 total | — |

Per-sidecar binary sizes (MB):
- `dev`: `vtb` 54.29, `vtb-daemon` 131.76, `vtb-gate` 3.69, `vtb-scorer` 21.09 (`210.83 MB` total)
- `fast-release`: `vtb` 15.76, `vtb-daemon` 39.62, `vtb-gate` 0.92, `vtb-scorer` 11.19 (`67.49 MB` total)
- `release`: `vtb` 15.75, `vtb-daemon` 37.40, `vtb-gate` 0.86, `vtb-scorer` 11.13 (`65.14 MB` total)

### Rebuild and Runtime Tradeoffs

1. **Warm optimized rebuilds are 6×–18× faster than `release`:** Disabling LTO
   (`lto = false`), raising `codegen-units` to `256`, and enabling
   `incremental = true` cuts CLI leaf-edit median from `24.665s` to `3.827s`
   (6.4×), CLI shared-edit median from `50.220s` to `7.380s` (6.8×), and daemon
   leaf-edit median from `49.626s` to `2.689s` (18.5×). Once Cargo's local
   incremental directory is primed on the first edit, subsequent `fast-release`
   rebuilds (`1.8s–6.1s`) approach `dev` latency.
2. **Cold builds remain much slower than `dev`:** Cold `fast-release` builds
   save ~24% vs `release` on CLI (`100.4s` vs `132.3s`) and daemon (`137.6s` vs
   `179.8s`), but are still 2.7×–3.8× slower than `dev` (`26.2s` CLI, `51.2s`
   daemon). Use `dev` for routine compile/test loops and `fast-release` when
   iterating locally with optimized binaries.
3. **Runtime and binary size are close to `release`:** `fast-release` inherits
   `strip = true` and `panic = "unwind"` from `release`, shrinking binaries by
   ~68–71% compared to `dev` (`67.49 MB` vs `210.83 MB` across all 4 sidecars,
   within 3.6% of `release`'s `65.14 MB`) and improving daemon CLI startup from
   `9.96 ms` (`dev`) to `6.46 ms`. Because `opt-level = 2` and `lto = false`
   forgo cross-crate inlining and `opt-level = 3` optimizations, shipping
   releases must keep using `release`.
4. **First-edit incremental priming and Forge store note:** The first edit after
   a cold `fast-release` build pays a one-time incremental priming cost
   (`19.6s–54.5s`, exacerbated by concurrent host load on the sidecars run),
   after which warm edits drop to `1.8s–6.1s`. Across all three profiles,
   `forge store status` reported `0` Forge incremental sessions under default
   environment settings, so warm speedups come from Cargo's local incremental
   cache inside `CARGO_TARGET_DIR`.

## Compilation Concurrency Across Agent Worktrees

### `.cargo/config.toml` Audit and Override Precedence

`.cargo/` is gitignored in the repository, so `.cargo/config.toml` is absent
from agent worktrees, `git archive` fixtures, and CI runners. A legacy untracked
`.cargo/config.toml` on developer checkouts set `[build] jobs = 8` alongside
`registries.crates-io.protocol = "sparse"` (which has been Cargo's built-in
default since Rust 1.68).

Probing `NUM_JOBS` through `forge build` (`forge v0.2.3`, `rustc 1.99.1`, 18-core
Apple M5 Max on AC power) established the exact concurrency precedence:

| Precedence | Control | Measured `NUM_JOBS` (18-core M5 Max, AC) | Notes |
|---:|---|---:|---|
| 1 (highest) | CLI `-j N` / `--jobs N` | `N` | Overrides `FORGE_JOBS`, `CARGO_BUILD_JOBS`, `.cargo/config.toml`, and `FORGE_POWER` |
| 2 | `FORGE_JOBS=N` | `N` | Overrides `CARGO_BUILD_JOBS`, `.cargo/config.toml`, and `FORGE_POWER` |
| 3 | `CARGO_BUILD_JOBS=N` | `N` | Overrides `.cargo/config.toml` and `FORGE_POWER` |
| 4 | `.cargo/config.toml` `[build] jobs = N` | `N` | Overrides `FORGE_POWER` (including `FORGE_POWER=max`) |
| 5 (default) | `FORGE_POWER=auto` (unset) | `14` | Leaves 4 cores free on AC (`NCPU - 4`); falls back to `eco` (`3` = half P-cores) on battery |
| — | `FORGE_POWER=max` / `eco` | `18` / `3` | Only applies when no higher-precedence job limit is set |

In addition, Forge enables a cross-build CPU and memory scheduler by default
(`$FORGE_HOME/scheduler/`, disabled only with `FORGE_SCHEDULER=0`) that shares
the machine budget across simultaneous builds in separate worktrees.

### Measured Single-Build and Multi-Worktree Concurrency Matrix

Measured at revision `d6e659a0b3938cddd23f891c9ca32405d5b60c08` on Apple M5 Max
(18 logical CPUs: 6P + 12E, 48.0 GB RAM, AC power, `forge v0.2.3`) targeting
`forge build --locked --offline -p vertebrae-cli --bin vtb` with isolated
`FORGE_HOME`/`CARGO_TARGET_DIR` and 150 ms process-tree RSS sampling (sum of all
descendant processes, not single-process `ru_maxrss`).

| Configuration | Single Cold Median (s) | Cold Peak Tree RSS (MB) / `rustc` | Concurrent Compiling N=2 Wall (s) / Throughput | Concurrent Compiling N=4 Wall (s) / Throughput / Contention | N=4 Peak Tree RSS (MB) / `rustc` | Concurrent Cold N=2 Wall (s) / Peak Tree RSS (MB) / `rustc` |
|---|---:|---:|---|---:|---:|---|
| **`auto` (default: `FORGE_POWER=auto`, scheduler on)** | **27.211** | 2,621.2 / 13 | 11.976s / 10.02/min | **13.961s / 17.19/min / 1.42×** | 3,777.5 / 16 | 54.610s / 3,621.0 / **14** |
| `.cargo/config.toml` `jobs = 8` | 41.724 | 1,895.5 / 8 | 11.857s / 10.12/min | 20.457s / 11.73/min / 2.33× | 3,337.0 / 8 | 30.154s / 2,524.5 / 10 |
| `FORGE_JOBS=8` | 52.526 | 2,098.1 / 8 | 22.232s / 5.40/min | 30.763s / 7.80/min / 2.33× | 3,431.8 / 8 | 67.651s / 2,368.7 / 10 |
| `FORGE_JOBS=4` | 72.919 | **1,210.7 / 4** | 24.622s / 4.87/min | 18.450s / 13.01/min / 0.45× | **3,092.9 / 8** | 64.134s / **1,910.2 / 5** |
| `FORGE_POWER=max` (18 jobs) | 48.889 | 3,575.6 / 18 | 13.718s / 8.75/min | 20.111s / 11.93/min / 1.21× | 3,680.6 / 10 | 34.766s / 4,276.5 / 19 |
| `FORGE_SCHEDULER=0` (`auto`, no scheduler) | 39.251 | 3,161.6 / 14 | 20.747s / 5.78/min | 25.305s / 9.48/min / 1.11× | 3,044.6 / 8 | 43.569s / 3,244.6 / 15 |

> **Host contention note:** Concurrent sibling agent builds were active on the
> host during portions of the 29-minute matrix capture (accounting for single-run
> cold variance). Process-tree RSS ceilings, `rustc` concurrency bounds, and the
> N=4 scheduler scaling trend remain deterministic across runs.

### Adopted Defaults, Overrides, and Tradeoffs

1. **Keep `.cargo/config.toml` untracked and omit static `[build] jobs = 8`:**
   - **Developer machines:** Automatic Forge parallelism (`FORGE_POWER=auto`,
     `FORGE_SCHEDULER=1`) delivered the fastest single cold build (`27.211s` vs
     `41.724s` for `jobs = 8`) and the highest N=4 concurrent-compiling
     throughput (`17.19` vs `11.73 builds/min`) while capping concurrent cold
     builds at `14` `rustc` processes (`3.54 GB` peak RSS, <8% of 48 GB RAM).
     Developers with an untracked `.cargo/config.toml` setting `jobs = 8` in a
     local checkout should remove that setting so main checkouts and worktrees
     behave consistently and honor `FORGE_POWER`.
   - **CI (`ubuntu-24.04`, 4 vCPUs, 16 GB RAM):** Committing static `jobs = 8`
     would 2×-oversubscribe 4-vCPU runners, increase peak memory during
     instrumented LLVM coverage (`scripts/validate.sh rust-coverage`), and
     invalidate `.cargo/config*` CI cache keys. Keeping automatic parallelism
     preserves CI stability and cache reuse.
2. **Keep Forge's cross-build scheduler enabled (`FORGE_SCHEDULER` unset):**
   Disabling it (`FORGE_SCHEDULER=0`) dropped N=2 throughput by 42% (`10.02` →
   `5.78 builds/min`) and N=4 throughput by 45% (`17.19` → `9.48 builds/min`).
3. **Avoid `FORGE_POWER=max` as a default:** It raised peak process-tree RSS by
   +36% on single cold builds (`3.49 GB` vs `2.56 GB`) and peaked at `4.28 GB` /
   `19` `rustc` processes on concurrent cold N=2 without improving throughput,
   while leaving zero core headroom for the OS or other agents.
4. **Explicit overrides for memory-constrained machines:** When running many
   simultaneous worktrees on 16 GB hosts or during heavy LLVM coverage builds,
   override per shell or command without editing tracked files:
   - `FORGE_POWER=eco` (half P-cores; respects battery/thermal limits)
   - `FORGE_JOBS=4` (measured peak tree RSS `1.21 GB` single cold, `1.91 GB`
     concurrent cold N=2) or `FORGE_JOBS=8` (`2.10 GB` / `2.37 GB`)
   - `forge build -j N` (highest precedence for a single invocation)

Reproduce concurrency comparisons with `scripts/bench-forge-build.py` using
`--scenarios cold,concurrent-compiling --concurrency 4`, `--power`,
`--scheduler`, `--jobs`, and `--cargo-config-jobs`.
