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

## Instrumented Rust Coverage Profiling (`edaf8990`)

Profiled `scripts/validate.sh rust-coverage` and `.github/workflows/ci.yml`
(`Rust coverage`) across cold and warm runs, separating cache transfer,
compilation/linking, test execution, and `llvm-cov report`:

- **CI baseline (`master` cold `51824258630` vs warm PR `51825931072`):**
  - Cold: `0.3s` restore, `365.6s` compile+link (`0/536` Forge hits; `llama-cpp-sys-2` `226.7s`), `131.6s` test exec, `20.8s` report (`518.1s` coverage step; `6.8s` save).
  - Warm PR (no Rust changes): `14.1s` restore (`835 MB`), `484.1s` compile+link (`204/536` Forge hits, `332` compiled; `llama-cpp-sys-2` `336.0s` due to `ccache` hashing random `coverage.XXXXXXXX` paths), `160.5s` test exec, `27.8s` report (`672.4s` coverage step).
- **Local macOS before vs after (isolated `FORGE_STORE`, Apple M5 Max):**
  - **Baseline (`coverage.XXXXXXXX`, default flags):**
    - Cold: `121.56s` compile+link, `237.54s` test exec, `86.49s` report (`445.60s` total; `858.4 MB` store; `11,038.4 MB` target).
    - Warm: `123.38s` compile+link (`181/329` Forge hits, `90.1s` skipped; `359/700` C/C++ hits; `91` incremental misses + `148` path-key misses), `237.79s` test exec, `82.82s` report (`443.99s` total; `884.1 MB` store).
  - **After (`target/llvm-cov` with stale executable/profraw purge + `CARGO_INCREMENTAL=0` + `CARGO_PROFILE_{DEV,TEST}_DEBUG=0`):**
    - Cold: `93.52s` compile+link (**-23.1%**; `702.1 MB` store **-18.2%**; `4,876.7 MB` target **-55.8%**).
    - Warm fresh target (simulating CI): `332/332` storable Forge hits (**100%**, `279.4s` skipped — **3.1x** baseline) and `679/679` C/C++ hits (**100%**).
    - Local warm (reusing `target/llvm-cov` after deleting stale test executables and `.profraw`): `28.20s` compile+link (**-77.1%** / **4.4x faster**), `198.11s` test exec, `44.55s` report (**-46.2%**), `270.86s` total (**-39.0%**), preserving exact workspace counts (`126,387` lines, `87.22%` >= 75%).
- **Tradeoffs:**
  - Disabling DWARF debuginfo (`CARGO_PROFILE_{DEV,TEST}_DEBUG=0`) during coverage preserves exact LLVM source-based coverage (`__llvm_covmap`/`__llvm_covfun`), halves `llvm-cov report` time and target disk usage, and shrinks the Forge store by ~20%, at the cost of omitting line numbers in panic backtraces during coverage runs.
  - Retaining compiled third-party dependencies in `target/llvm-cov` keeps ~4.9 GB under `target/` locally while purging all `.profraw`/`.profdata` files and test executables on every run (falling back to a disposable `coverage.XXXXXXXX` temp directory if a concurrent coverage run holds `target/llvm-cov.lock`).

## `CARGO_INCREMENTAL` and Cross-Worktree Cache Reuse (`forge v0.2.3`)

Measured at fixed revision `d6e659a0b3938cddd23f891c9ca32405d5b60c08` on the
same Apple M5 Max host using `forge v0.2.3 (1a743bd24ca2, stable channel)` and
`rustc 1.99.1`, with isolated `FORGE_HOME`/`FORGE_STORE`/`CARGO_TARGET_DIR`
and `--locked --offline` targeting `forge build -p vertebrae-cli --bin vtb`.

| Metric | `CARGO_INCREMENTAL` unset (adopted default) | `CARGO_INCREMENTAL=0` | `CARGO_INCREMENTAL=1` |
|---|---:|---:|---:|
| Cold build (s) | **16.111** | 22.521 | 38.263 |
| No-op median, 3 runs (s) | **0.337** | 0.320 | 0.709 |
| Leaf edit median, 5 runs (s) | **2.048** | 2.306 | 2.321 |
| Shared edit median, 5 runs (s) | **2.476** | 8.660 | 4.074 |
| Cross-worktree clean build (s) | **5.395** | 7.397 | 12.430 |
| Cross-worktree store reuses | **247 / 247 (100%)** | 247 / 247 (100%) | 242 / 247 (98%) |
| Clean target disk / `incremental/` (MB) | 804.9 / **0.0** | 796.2 / 0.0 | 961.8 / 210.7 |
| Target disk after 10 edits / `incremental/` (MB) | 961.9 / 374.1 | 796.2 / 0.0 | 962.1 / 374.1 |
| `FORGE_STORE` cold → after 10 edits (MB) | **699.9 → 699.9** (`+0` units) | 694.9 → **1,062.2** (`+30` units, `+367.3 MB`) | 556.6 → 556.6 (omits 5 workspace crates) |
| Cross-worktree w/ `CARGO_PROFILE_DEV_DEBUG=0` (s / reuses) | 22.192 / **0 / 247 (0%)** | 32.194 / **0 / 247 (0%)** | 21.097 / **0 / 247 (0%)** |

### Adopted Default and Tradeoffs

- **Adopted default: leave `CARGO_INCREMENTAL` unset** (Forge's default) and
  leave `CARGO_PROFILE_DEV_DEBUG` unset (using `Cargo.toml`'s `[profile.dev]`
  `debug = "line-tables-only"` and `split-debuginfo = "unpacked"`).
- **Why `unset` beats `0`:** `CARGO_INCREMENTAL=0` slows shared-crate edits by
  `3.5×` (`8.660s` vs `2.476s`) and stores every transient local edit variant
  in `FORGE_STORE` (`+367.3 MB` / `+30` units across 10 edits). Leaving it
  unset keeps local incremental compilation fast while still caching all `247`
  clean units for `100%` cross-worktree reuse (`5.395s`, `0.0 MB` incremental
  dir on clean targets). Tradeoff: a checkout with local edits keeps up to
  `~374 MB` under `target/debug/incremental`.
- **Why `unset` beats `1`:** Explicit `CARGO_INCREMENTAL=1` prevents Forge from
  caching the 5 workspace crates (`242` vs `247` stored units), causing every
  separate worktree to recompile them (`12.430s` vs `5.395s`) and write
  `210.7 MB` of incremental state on a clean target.
- **Why `CARGO_PROFILE_DEV_DEBUG=0` was removed from `scripts/gui-macos.sh`:**
  Overriding `debug` from `[profile.dev]`'s `line-tables-only` to `0` broke
  Forge store key matching (`0 / 247` reuses, `22.2s–32.2s` full recompile and
  `2×` store size). Removing the hardcoded override restores `100%` reuse with
  normal `forge build` / `forge test` / `forge clippy` builds.
- **Explicit overrides:** `scripts/gui-macos.sh` preserves caller-supplied
  `CARGO_INCREMENTAL`, `CARGO_PROFILE_DEV_DEBUG`, and `SIDECAR_PROFILE`
  (defaulting only `SIDECAR_PROFILE` to `debug`).
- **Stale-binary verification:** Repeated edits to `crates/cli/src/cli_args.rs`
  verified that `vtb --help` reflects every source change under `unset`, `0`,
  and `1`. `crates/gui/scripts/prepare-sidecars.mjs` now always invokes Forge
  before checking whether staged binaries need recopying and honors
  `CARGO_TARGET_DIR`, so changed Rust inputs never reuse stale staged sidecars.
