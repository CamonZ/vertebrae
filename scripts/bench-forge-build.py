#!/usr/bin/env python3
"""Reproducible Forge build performance benchmark harness.

Measures isolated cold, no-op, leaf-edit, shared-edit, and concurrent-checkout
edit-to-run scenarios using Forge exclusively, without mutating the working
tree or developer Forge/Cargo caches. Also collects GitHub Actions CI stage
durations and critical-path analysis for a fixed revision.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import dataclasses
import datetime as dt
import json
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_REPO = "CamonZ/vertebrae"
DEFAULT_SCENARIOS = ("cold", "noop", "leaf-edit", "shared-edit", "concurrent")
ALL_SCENARIOS = (*DEFAULT_SCENARIOS, "concurrent-compiling")
CONCURRENCY_ENV_KEYS = (
    "FORGE_JOBS",
    "CARGO_BUILD_JOBS",
    "FORGE_POWER",
    "FORGE_SCHEDULER",
    "FORGE_THREADS",
    "FORGE_CODEGEN_THREADS",
)
DEFAULT_BUILD_ARGS = ("-p", "vertebrae-cli", "--bin", "vtb")
DEFAULT_LEAF_FILE = "crates/cli/src/lib.rs"
DEFAULT_SHARED_FILE = "crates/core/src/lib.rs"

MARKER_BEGIN = "// __FORGE_BENCH_MARKER_BEGIN__"
MARKER_END = "// __FORGE_BENCH_MARKER_END__"


@dataclasses.dataclass(frozen=True)
class StoreStatus:
    store_path: str
    compiled_units: int | None
    files: int | None
    reused_times: int | None
    rustc_skipped_s: float | None
    incremental_sessions: int | None
    c_cpp_objects: int | None
    c_cpp_reused_times: int | None
    raw: str


@dataclasses.dataclass(frozen=True)
class SummaryStats:
    count: int
    samples_s: list[float]
    median_s: float
    min_s: float
    max_s: float
    spread_s: float
    iqr_s: float
    stdev_s: float


def compute_stats(samples: list[float]) -> SummaryStats:
    if not samples:
        raise ValueError("compute_stats requires at least one sample")
    ordered = sorted(samples)
    med = statistics.median(ordered)
    min_v = ordered[0]
    max_v = ordered[-1]
    spread = max_v - min_v
    if len(ordered) >= 4:
        quantiles = statistics.quantiles(ordered, n=4, method="inclusive")
        iqr = quantiles[2] - quantiles[0]
    elif len(ordered) >= 2:
        iqr = spread
    else:
        iqr = 0.0
    stdev = statistics.stdev(ordered) if len(ordered) >= 2 else 0.0
    return SummaryStats(
        count=len(samples),
        samples_s=[round(v, 3) for v in samples],
        median_s=round(med, 3),
        min_s=round(min_v, 3),
        max_s=round(max_v, 3),
        spread_s=round(spread, 3),
        iqr_s=round(iqr, 3),
        stdev_s=round(stdev, 3),
    )


def parse_forge_store_status(raw: str) -> StoreStatus:
    def _int_match(pattern: str) -> int | None:
        m = re.search(pattern, raw, re.MULTILINE)
        return int(m.group(1)) if m else None

    def _float_match(pattern: str) -> float | None:
        m = re.search(pattern, raw, re.MULTILINE)
        return float(m.group(1)) if m else None

    path_match = re.search(r"^store\s+(\S+)", raw, re.MULTILINE)
    store_path = path_match.group(1) if path_match else ""

    return StoreStatus(
        store_path=store_path,
        compiled_units=_int_match(r"^compiled units\s+(\d+)"),
        files=_int_match(r"^files\s+(\d+)"),
        reused_times=_int_match(r"^reused\s+(\d+)\s+times"),
        rustc_skipped_s=_float_match(r"^reused\s+\d+\s+times,\s+([0-9.]+)\s+s\s+of\s+rustc"),
        incremental_sessions=_int_match(r"^incremental\s+.*\((\d+)\s+sessions?\)"),
        c_cpp_objects=_int_match(r"^C/C\+\+ objects\s+(\d+)"),
        c_cpp_reused_times=_int_match(r"^C/C\+\+ objects\s+.*reused\s+(\d+)\s+times"),
        raw=raw.strip(),
    )


def parse_max_rss_mb(stderr: str, system_name: str | None = None) -> float | None:
    """Parse maximum resident set size from `/usr/bin/time` output."""
    sys_name = system_name or platform.system()
    if sys_name == "Darwin":
        m = re.search(r"^\s*(\d+)\s+maximum resident set size", stderr, re.MULTILINE)
        if m:
            return round(int(m.group(1)) / (1024 * 1024), 1)
    else:
        m = re.search(r"Maximum resident set size \(kbytes\):\s*(\d+)", stderr)
        if m:
            return round(int(m.group(1)) / 1024.0, 1)
    return None


def _run_text(
    cmd: list[str],
    *,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    check: bool = True,
) -> str:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        env=env,
        text=True,
        capture_output=True,
        check=False,
    )
    if check and proc.returncode != 0:
        raise RuntimeError(
            f"command failed ({proc.returncode}): {' '.join(cmd)}\n"
            f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    return proc.stdout


def resolve_revision(repo_root: Path, rev: str) -> str:
    return _run_text(["git", "rev-parse", "--verify", f"{rev}^{{commit}}"], cwd=repo_root).strip()


def extract_fixture(repo_root: Path, rev: str, dest: Path) -> None:
    """Extract a clean, isolated tree for `rev` using `git archive`."""
    dest.mkdir(parents=True, exist_ok=True)
    archive = subprocess.run(
        ["git", "archive", "--format=tar", rev],
        cwd=str(repo_root),
        capture_output=True,
        check=False,
    )
    if archive.returncode != 0:
        raise RuntimeError(
            f"git archive failed ({archive.returncode}): {archive.stderr.decode(errors='replace')}"
        )
    with tempfile.NamedTemporaryFile(suffix=".tar") as tmp_tar:
        tmp_tar.write(archive.stdout)
        tmp_tar.flush()
        with tarfile.open(tmp_tar.name, "r") as tf:
            tf.extractall(dest, filter="data")


def create_isolated_forge_home(
    source_forge_home: Path,
    isolated_forge_home: Path,
) -> Path:
    """Create a disposable FORGE_HOME with symlinks to installed binaries/backends
    and fresh empty directories for store, native-cache, cache, and scheduler.
    """
    isolated_forge_home.mkdir(parents=True, exist_ok=True)
    for readonly_entry in ("bin", "backend", "manifest.json"):
        src = source_forge_home / readonly_entry
        dst = isolated_forge_home / readonly_entry
        if src.exists() and not dst.exists():
            dst.symlink_to(src.resolve())

    for fresh_dir in ("store", "native-cache", "cache", "scheduler"):
        (isolated_forge_home / fresh_dir).mkdir(parents=True, exist_ok=True)

    return isolated_forge_home / "store"


def build_isolated_env(
    base_env: dict[str, str],
    *,
    isolated_forge_home: Path,
    target_dir: Path,
    cargo_incremental: str | None = None,
    forge_jobs: int | None = None,
    forge_power: str | None = None,
    forge_scheduler: str | None = None,
) -> dict[str, str]:
    env = dict(base_env)
    for key in CONCURRENCY_ENV_KEYS:
        env.pop(key, None)
    store_dir = isolated_forge_home / "store"
    env["FORGE_HOME"] = str(isolated_forge_home)
    env["FORGE_STORE"] = str(store_dir)
    env["FORGE_NATIVE_CACHE"] = "1"
    env["CARGO_TARGET_DIR"] = str(target_dir)
    env["PATH"] = f"{isolated_forge_home / 'bin'}:{env.get('PATH', '')}"
    if cargo_incremental is not None:
        if cargo_incremental == "unset":
            env.pop("CARGO_INCREMENTAL", None)
        else:
            env["CARGO_INCREMENTAL"] = cargo_incremental
    if forge_jobs is not None:
        env["FORGE_JOBS"] = str(forge_jobs)
    if forge_power is not None:
        env["FORGE_POWER"] = forge_power
    if forge_scheduler is not None:
        env["FORGE_SCHEDULER"] = forge_scheduler
    return env


def apply_cargo_config_jobs(checkout: Path, jobs: int | None) -> None:
    """Write or remove an isolated `.cargo/config.toml` `[build] jobs` override."""
    cfg_dir = checkout / ".cargo"
    cfg_file = cfg_dir / "config.toml"
    if jobs is None:
        if cfg_file.exists():
            cfg_file.unlink()
        return
    cfg_dir.mkdir(exist_ok=True)
    cfg_file.write_text(f"[build]\njobs = {jobs}\n", encoding="utf-8")


def parse_ps_tree_snapshot(ps_output: str, root_pid: int) -> tuple[float, int]:
    """Sum RSS (MB) and count `rustc` processes across all descendants of `root_pid`."""
    children: dict[int, list[int]] = {}
    info: dict[int, tuple[int, str]] = {}
    for line in ps_output.splitlines():
        parts = line.strip().split(None, 3)
        if len(parts) < 4:
            continue
        try:
            pid = int(parts[0])
            ppid = int(parts[1])
            rss_kb = int(parts[2])
        except ValueError:
            continue
        children.setdefault(ppid, []).append(pid)
        info[pid] = (rss_kb, parts[3])

    stack = list(children.get(root_pid, []))
    visited: set[int] = set()
    rss_kb_sum = 0
    rustc_count = 0
    while stack:
        cur = stack.pop()
        if cur in visited:
            continue
        visited.add(cur)
        rss_kb, comm = info.get(cur, (0, ""))
        base = os.path.basename(comm)
        if base != "ps":
            rss_kb_sum += rss_kb
            if "rustc" in base:
                rustc_count += 1
        stack.extend(children.get(cur, []))
    return round(rss_kb_sum / 1024.0, 1), rustc_count


class ProcessTreeSampler:
    """Periodically samples aggregate descendant RSS (MB) and concurrent `rustc` count."""

    def __init__(self, root_pid: int, interval_s: float = 0.15) -> None:
        self.root_pid = root_pid
        self.interval_s = interval_s
        self._stop_event = threading.Event()
        self.peak_tree_rss_mb = 0.0
        self.peak_rustc_procs = 0
        self._thread = threading.Thread(target=self._run, daemon=True)

    def start(self) -> None:
        self._thread.start()

    def stop(self) -> dict[str, Any]:
        self._stop_event.set()
        self._thread.join(timeout=2.0)
        return {
            "peak_tree_rss_mb": round(self.peak_tree_rss_mb, 1),
            "peak_rustc_procs": self.peak_rustc_procs,
        }

    def _run(self) -> None:
        while not self._stop_event.is_set():
            proc = subprocess.run(
                ["ps", "-axo", "pid=,ppid=,rss=,comm="],
                text=True,
                capture_output=True,
                check=False,
            )
            if proc.returncode == 0:
                rss_mb, rustc_count = parse_ps_tree_snapshot(proc.stdout, self.root_pid)
                if rss_mb > self.peak_tree_rss_mb:
                    self.peak_tree_rss_mb = rss_mb
                if rustc_count > self.peak_rustc_procs:
                    self.peak_rustc_procs = rustc_count
            self._stop_event.wait(self.interval_s)


def apply_bench_marker(file_path: Path, iteration: int, label: str) -> str:
    """Append or replace an isolated private benchmark marker in a Rust source file.
    Returns the original content on first call (caller manages restoration).
    """
    original = file_path.read_text(encoding="utf-8")
    snippet = (
        f"\n{MARKER_BEGIN}\n"
        f"#[allow(dead_code)]\n"
        f"fn __forge_bench_{label}_marker() -> u64 {{ {iteration} }}\n"
        f"{MARKER_END}\n"
    )
    pattern = re.compile(
        rf"\n?{re.escape(MARKER_BEGIN)}.*?{re.escape(MARKER_END)}\n?",
        re.DOTALL,
    )
    if pattern.search(original):
        updated = pattern.sub(snippet, original)
    else:
        updated = original.rstrip("\n") + "\n" + snippet
    file_path.write_text(updated, encoding="utf-8")
    return original


def strip_bench_marker(file_path: Path, original_content: str) -> None:
    file_path.write_text(original_content, encoding="utf-8")


def query_store_status(forge_bin: str, env: dict[str, str]) -> StoreStatus:
    out = _run_text([forge_bin, "store", "status"], env=env, check=False)
    return parse_forge_store_status(out)


def collect_machine_details(forge_bin: str) -> dict[str, Any]:
    sys_name = platform.system()
    details: dict[str, Any] = {
        "os": sys_name,
        "arch": platform.machine(),
        "platform": platform.platform(),
        "logical_cpus": os.cpu_count(),
    }
    if sys_name == "Darwin":
        details["os_version"] = _run_text(["sw_vers", "-productVersion"], check=False).strip()
        details["os_build"] = _run_text(["sw_vers", "-buildVersion"], check=False).strip()
        details["cpu_model"] = _run_text(
            ["sysctl", "-n", "machdep.cpu.brand_string"], check=False
        ).strip()
        perf_cpus = _run_text(["sysctl", "-n", "hw.perflevel0.physicalcpu"], check=False).strip()
        eff_cpus = _run_text(["sysctl", "-n", "hw.perflevel1.physicalcpu"], check=False).strip()
        mem_bytes = _run_text(["sysctl", "-n", "hw.memsize"], check=False).strip()
        if perf_cpus.isdigit():
            details["performance_cores"] = int(perf_cpus)
        if eff_cpus.isdigit():
            details["efficiency_cores"] = int(eff_cpus)
        if mem_bytes.isdigit():
            details["ram_gb"] = round(int(mem_bytes) / (1024**3), 1)
    else:
        try:
            meminfo = Path("/proc/meminfo").read_text(encoding="utf-8")
            m = re.search(r"^MemTotal:\s+(\d+)\s+kB", meminfo, re.MULTILINE)
            if m:
                details["ram_gb"] = round(int(m.group(1)) / (1024**2), 1)
        except OSError:
            pass

    forge_ver = _run_text([forge_bin, "--version"], check=False).strip().splitlines()
    details["forge_version"] = forge_ver[0] if forge_ver else ""
    details["cargo_version"] = forge_ver[1] if len(forge_ver) > 1 else ""
    details["forge_version_full"] = _run_text(
        [forge_bin, "--forge-version"], check=False
    ).strip()
    details["rustc_version"] = _run_text(["rustc", "--version"], check=False).strip()
    return details


def run_timed_forge_build(
    forge_bin: str,
    build_args: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    offline: bool,
) -> dict[str, Any]:
    cmd = [forge_bin, "build", "--locked"]
    if offline:
        cmd.append("--offline")
    cmd.extend(build_args)

    time_bin = Path("/usr/bin/time")
    wrapped_cmd = cmd
    use_time = time_bin.is_file()
    if use_time:
        flag = "-l" if platform.system() == "Darwin" else "-v"
        wrapped_cmd = [str(time_bin), flag, *cmd]

    start = time.perf_counter()
    proc = subprocess.run(
        wrapped_cmd,
        cwd=str(cwd),
        env=env,
        text=True,
        capture_output=True,
        check=False,
    )
    elapsed = time.perf_counter() - start
    if proc.returncode != 0:
        raise RuntimeError(
            f"forge build failed ({proc.returncode}) in {cwd}:\n"
            f"cmd: {' '.join(cmd)}\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    peak_rss_mb = parse_max_rss_mb(proc.stderr) if use_time else None
    return {
        "elapsed_s": round(elapsed, 3),
        "peak_rss_mb": peak_rss_mb,
        "command": " ".join(cmd),
    }


def _parse_iso(ts: str | None) -> dt.datetime | None:
    if not ts:
        return None
    return dt.datetime.fromisoformat(ts.replace("Z", "+00:00"))


def _duration_s(started: str | None, completed: str | None) -> float | None:
    s = _parse_iso(started)
    c = _parse_iso(completed)
    if s is None or c is None:
        return None
    return round((c - s).total_seconds(), 1)


def analyze_ci_run(run_data: dict[str, Any]) -> dict[str, Any]:
    """Compute per-job, per-step, and critical-path durations from `gh run view --json`."""
    run_start = _parse_iso(run_data.get("createdAt"))
    run_end = _parse_iso(run_data.get("updatedAt"))
    jobs_out: list[dict[str, Any]] = []

    for job in run_data.get("jobs", []):
        job_dur = _duration_s(job.get("startedAt"), job.get("completedAt"))
        job_start = _parse_iso(job.get("startedAt"))
        queue_s = (
            round((job_start - run_start).total_seconds(), 1)
            if (run_start and job_start)
            else None
        )
        steps_out = []
        for step in job.get("steps", []):
            step_dur = _duration_s(step.get("startedAt"), step.get("completedAt"))
            steps_out.append(
                {
                    "name": step.get("name", ""),
                    "conclusion": step.get("conclusion", ""),
                    "duration_s": step_dur,
                }
            )
        jobs_out.append(
            {
                "name": job.get("name", ""),
                "conclusion": job.get("conclusion", ""),
                "started_at": job.get("startedAt", ""),
                "completed_at": job.get("completedAt", ""),
                "queue_s": queue_s,
                "duration_s": job_dur,
                "steps": steps_out,
            }
        )

    jobs_by_name = {j["name"]: j for j in jobs_out}

    # Build critical path chains matching .github/workflows/ci.yml dependencies.
    lean_build = jobs_by_name.get("Build Lean proof dependencies")
    lean_proofs = [j for j in jobs_out if j["name"].startswith("Lean proof (")]
    longest_lean_proof = max(
        lean_proofs,
        key=lambda j: j["duration_s"] or 0.0,
        default=None,
    )
    check_and_test = jobs_by_name.get("Check & Test")

    chains: list[dict[str, Any]] = []
    if lean_build and longest_lean_proof:
        lean_chain_jobs = [lean_build["name"], longest_lean_proof["name"]]
        lean_chain_s = (lean_build["duration_s"] or 0.0) + (
            longest_lean_proof["duration_s"] or 0.0
        )
        if check_and_test:
            lean_chain_jobs.append(check_and_test["name"])
            lean_chain_s += check_and_test["duration_s"] or 0.0
        chains.append(
            {
                "branch": "Lean verification",
                "jobs": lean_chain_jobs,
                "duration_s": round(lean_chain_s, 1),
            }
        )

    for single_name in (
        "Rust coverage",
        "Rust checks",
        "GUI static checks",
        "History window model",
    ):
        j = jobs_by_name.get(single_name)
        if j:
            chain_jobs = [single_name]
            chain_s = j["duration_s"] or 0.0
            if check_and_test:
                chain_jobs.append(check_and_test["name"])
                chain_s += check_and_test["duration_s"] or 0.0
            chains.append(
                {
                    "branch": single_name,
                    "jobs": chain_jobs,
                    "duration_s": round(chain_s, 1),
                }
            )

    gui_shards = [j for j in jobs_out if j["name"].startswith("GUI tests (")]
    if gui_shards:
        slowest_shard = max(gui_shards, key=lambda j: j["duration_s"] or 0.0)
        chain_jobs = [slowest_shard["name"]]
        chain_s = slowest_shard["duration_s"] or 0.0
        if check_and_test:
            chain_jobs.append(check_and_test["name"])
            chain_s += check_and_test["duration_s"] or 0.0
        chains.append(
            {
                "branch": "GUI tests (slowest shard)",
                "jobs": chain_jobs,
                "duration_s": round(chain_s, 1),
            }
        )

    chains.sort(key=lambda c: c["duration_s"], reverse=True)
    critical_path = chains[0] if chains else None

    total_wall_s = (
        round((run_end - run_start).total_seconds(), 1) if (run_start and run_end) else None
    )

    return {
        "run_id": run_data.get("databaseId"),
        "head_sha": run_data.get("headSha", ""),
        "event": run_data.get("event", ""),
        "status": run_data.get("status", ""),
        "conclusion": run_data.get("conclusion", ""),
        "url": run_data.get("url", ""),
        "created_at": run_data.get("createdAt", ""),
        "updated_at": run_data.get("updatedAt", ""),
        "total_wall_s": total_wall_s,
        "critical_path": critical_path,
        "branch_durations": chains,
        "jobs": sorted(jobs_out, key=lambda j: j["duration_s"] or 0.0, reverse=True),
    }


def fetch_ci_run(repo: str, run_id: str | None, rev: str | None) -> dict[str, Any]:
    fields = "databaseId,headSha,status,conclusion,createdAt,updatedAt,event,url,jobs"
    target_id = run_id
    if not target_id:
        list_raw = _run_text(
            [
                "gh",
                "run",
                "list",
                "-R",
                repo,
                "-w",
                "CI",
                "-L",
                "20",
                "--json",
                "databaseId,headSha,status,conclusion",
            ]
        )
        runs = json.loads(list_raw)
        if rev:
            for r in runs:
                if r.get("headSha", "").startswith(rev):
                    target_id = str(r["databaseId"])
                    break
        if not target_id:
            for r in runs:
                if r.get("conclusion") == "success":
                    target_id = str(r["databaseId"])
                    break
        if not target_id and runs:
            target_id = str(runs[0]["databaseId"])
        if not target_id:
            raise RuntimeError(f"no CI runs found for {repo}")

    raw = _run_text(["gh", "run", "view", str(target_id), "-R", repo, "--json", fields])
    return analyze_ci_run(json.loads(raw))


def run_scenarios(args: argparse.Namespace) -> dict[str, Any]:
    repo_root = Path(args.repo_root).resolve()
    revision = resolve_revision(repo_root, args.rev)
    source_forge_home = Path(os.environ.get("FORGE_HOME", Path.home() / ".forge")).resolve()
    forge_bin = shutil.which("forge") or str(source_forge_home / "bin" / "forge")
    if not Path(forge_bin).is_file():
        raise RuntimeError(f"forge binary not found at {forge_bin}")

    machine = collect_machine_details(forge_bin)
    developer_store_before = query_store_status(forge_bin, dict(os.environ))
    build_args = list(args.build_arg) if args.build_arg else list(DEFAULT_BUILD_ARGS)
    if args.profile:
        build_args.extend(["--profile", args.profile])

    scenarios_requested = [s.strip() for s in args.scenarios.split(",") if s.strip()]
    for s in scenarios_requested:
        if s not in ALL_SCENARIOS:
            raise ValueError(f"unknown scenario: {s} (expected subset of {ALL_SCENARIOS})")

    results: dict[str, Any] = {}
    with tempfile.TemporaryDirectory(prefix="forge-bench-") as tmp:
        tmp_root = Path(tmp).resolve()
        warm_checkout = tmp_root / "warm-checkout"
        warm_forge_home = tmp_root / "warm-forge-home"
        warm_target = tmp_root / "warm-target"
        warm_ready = False
        warm_env: dict[str, str] | None = None

        def ensure_warm_fixture() -> tuple[Path, dict[str, str]]:
            nonlocal warm_ready, warm_env
            if warm_ready and warm_env is not None:
                return warm_checkout, warm_env
            extract_fixture(repo_root, revision, warm_checkout)
            apply_cargo_config_jobs(warm_checkout, args.cargo_config_jobs)
            create_isolated_forge_home(source_forge_home, warm_forge_home)
            warm_env = build_isolated_env(
                dict(os.environ),
                isolated_forge_home=warm_forge_home,
                target_dir=warm_target,
                cargo_incremental=args.cargo_incremental,
                forge_jobs=args.jobs,
                forge_power=args.power,
                forge_scheduler=args.scheduler,
            )
            run_timed_forge_build(
                forge_bin,
                build_args,
                cwd=warm_checkout,
                env=warm_env,
                offline=not args.online,
            )
            warm_ready = True
            return warm_checkout, warm_env

        if "cold" in scenarios_requested:
            cold_samples: list[float] = []
            cold_rss: list[float] = []
            cold_tree_rss: list[float] = []
            cold_rustc_procs: list[int] = []
            cold_iters = args.cold_iterations
            last_store_before: StoreStatus | None = None
            last_store_after: StoreStatus | None = None
            cold_cmd = ""

            for i in range(1, cold_iters + 1):
                iter_root = tmp_root / f"cold-{i}"
                iter_checkout = iter_root / "checkout"
                iter_forge_home = iter_root / "forge-home"
                iter_target = iter_root / "target"
                extract_fixture(repo_root, revision, iter_checkout)
                apply_cargo_config_jobs(iter_checkout, args.cargo_config_jobs)
                create_isolated_forge_home(source_forge_home, iter_forge_home)
                iter_env = build_isolated_env(
                    dict(os.environ),
                    isolated_forge_home=iter_forge_home,
                    target_dir=iter_target,
                    cargo_incremental=args.cargo_incremental,
                    forge_jobs=args.jobs,
                    forge_power=args.power,
                    forge_scheduler=args.scheduler,
                )
                last_store_before = query_store_status(forge_bin, iter_env)
                sampler = ProcessTreeSampler(os.getpid())
                sampler.start()
                run_res = run_timed_forge_build(
                    forge_bin,
                    build_args,
                    cwd=iter_checkout,
                    env=iter_env,
                    offline=not args.online,
                )
                tree_mem = sampler.stop()
                run_res.update(tree_mem)
                last_store_after = query_store_status(forge_bin, iter_env)
                cold_samples.append(run_res["elapsed_s"])
                cold_cmd = run_res["command"]
                if run_res["peak_rss_mb"] is not None:
                    cold_rss.append(run_res["peak_rss_mb"])
                cold_tree_rss.append(run_res["peak_tree_rss_mb"])
                cold_rustc_procs.append(run_res["peak_rustc_procs"])

                if i == cold_iters:
                    # Reuse the final cold fixture as the warm fixture for subsequent scenarios.
                    warm_checkout = iter_checkout
                    warm_forge_home = iter_forge_home
                    warm_target = iter_target
                    warm_env = iter_env
                    warm_ready = True
                else:
                    shutil.rmtree(iter_root, ignore_errors=True)

            results["cold"] = {
                "description": "Empty CARGO_TARGET_DIR and empty isolated FORGE_STORE",
                "command": cold_cmd,
                "stats": dataclasses.asdict(compute_stats(cold_samples)),
                "peak_rss_mb_max": max(cold_rss) if cold_rss else None,
                "peak_tree_rss_mb_max": max(cold_tree_rss) if cold_tree_rss else None,
                "peak_rustc_procs_max": max(cold_rustc_procs) if cold_rustc_procs else None,
                "cache_before": dataclasses.asdict(last_store_before) if last_store_before else None,
                "cache_after": dataclasses.asdict(last_store_after) if last_store_after else None,
            }

        if "noop" in scenarios_requested:
            checkout, env = ensure_warm_fixture()
            store_before = query_store_status(forge_bin, env)
            samples: list[float] = []
            rss: list[float] = []
            cmd_str = ""
            for _ in range(args.warm_iterations):
                run_res = run_timed_forge_build(
                    forge_bin,
                    build_args,
                    cwd=checkout,
                    env=env,
                    offline=not args.online,
                )
                samples.append(run_res["elapsed_s"])
                cmd_str = run_res["command"]
                if run_res["peak_rss_mb"] is not None:
                    rss.append(run_res["peak_rss_mb"])
            store_after = query_store_status(forge_bin, env)
            results["noop"] = {
                "description": "Warm isolated target and Forge store with no source changes",
                "command": cmd_str,
                "stats": dataclasses.asdict(compute_stats(samples)),
                "peak_rss_mb_max": max(rss) if rss else None,
                "cache_before": dataclasses.asdict(store_before),
                "cache_after": dataclasses.asdict(store_after),
            }

        if "leaf-edit" in scenarios_requested:
            checkout, env = ensure_warm_fixture()
            target_file = checkout / args.leaf_file
            original_text = target_file.read_text(encoding="utf-8")
            store_before = query_store_status(forge_bin, env)
            samples = []
            rss = []
            cmd_str = ""
            try:
                for i in range(1, args.warm_iterations + 1):
                    apply_bench_marker(target_file, i, "leaf")
                    run_res = run_timed_forge_build(
                        forge_bin,
                        build_args,
                        cwd=checkout,
                        env=env,
                        offline=not args.online,
                    )
                    samples.append(run_res["elapsed_s"])
                    cmd_str = run_res["command"]
                    if run_res["peak_rss_mb"] is not None:
                        rss.append(run_res["peak_rss_mb"])
            finally:
                strip_bench_marker(target_file, original_text)
            store_after = query_store_status(forge_bin, env)
            results["leaf-edit"] = {
                "description": f"Warm edit to leaf crate ({args.leaf_file})",
                "edited_file": args.leaf_file,
                "command": cmd_str,
                "stats": dataclasses.asdict(compute_stats(samples)),
                "peak_rss_mb_max": max(rss) if rss else None,
                "cache_before": dataclasses.asdict(store_before),
                "cache_after": dataclasses.asdict(store_after),
            }

        if "shared-edit" in scenarios_requested:
            checkout, env = ensure_warm_fixture()
            target_file = checkout / args.shared_file
            original_text = target_file.read_text(encoding="utf-8")
            store_before = query_store_status(forge_bin, env)
            samples = []
            rss = []
            cmd_str = ""
            try:
                for i in range(1, args.warm_iterations + 1):
                    apply_bench_marker(target_file, i, "shared")
                    run_res = run_timed_forge_build(
                        forge_bin,
                        build_args,
                        cwd=checkout,
                        env=env,
                        offline=not args.online,
                    )
                    samples.append(run_res["elapsed_s"])
                    cmd_str = run_res["command"]
                    if run_res["peak_rss_mb"] is not None:
                        rss.append(run_res["peak_rss_mb"])
            finally:
                strip_bench_marker(target_file, original_text)
            store_after = query_store_status(forge_bin, env)
            results["shared-edit"] = {
                "description": f"Warm edit to shared crate ({args.shared_file})",
                "edited_file": args.shared_file,
                "command": cmd_str,
                "stats": dataclasses.asdict(compute_stats(samples)),
                "peak_rss_mb_max": max(rss) if rss else None,
                "cache_before": dataclasses.asdict(store_before),
                "cache_after": dataclasses.asdict(store_after),
            }

        if "concurrent" in scenarios_requested:
            # Warm the isolated shared store once so concurrent checkouts measure
            # fresh-target worktree builds contending on a shared warm Forge store.
            _, shared_env = ensure_warm_fixture()
            shared_forge_home = Path(shared_env["FORGE_HOME"])
            concurrency = args.concurrency
            worker_checkouts = []
            for w in range(1, concurrency + 1):
                w_checkout = tmp_root / f"concurrent-checkout-{w}"
                extract_fixture(repo_root, revision, w_checkout)
                apply_cargo_config_jobs(w_checkout, args.cargo_config_jobs)
                worker_checkouts.append(w_checkout)

            store_before = query_store_status(forge_bin, shared_env)
            wall_samples: list[float] = []
            worker_samples: list[float] = []
            rss_sums: list[float] = []
            cmd_str = ""

            for i in range(1, args.concurrent_iterations + 1):
                barrier = threading.Barrier(concurrency)
                worker_targets = []
                for w in range(1, concurrency + 1):
                    wt = tmp_root / f"concurrent-target-{i}-{w}"
                    wt.mkdir(parents=True, exist_ok=True)
                    worker_targets.append(wt)

                def _worker(idx: int) -> dict[str, Any]:
                    w_env = build_isolated_env(
                        dict(os.environ),
                        isolated_forge_home=shared_forge_home,
                        target_dir=worker_targets[idx],
                        cargo_incremental=args.cargo_incremental,
                        forge_jobs=args.jobs,
                        forge_power=args.power,
                        forge_scheduler=args.scheduler,
                    )
                    barrier.wait()
                    return run_timed_forge_build(
                        forge_bin,
                        build_args,
                        cwd=worker_checkouts[idx],
                        env=w_env,
                        offline=not args.online,
                    )

                wall_start = time.perf_counter()
                with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as pool:
                    futs = [pool.submit(_worker, idx) for idx in range(concurrency)]
                    worker_res = [f.result() for f in futs]
                wall_elapsed = round(time.perf_counter() - wall_start, 3)
                wall_samples.append(wall_elapsed)
                for r in worker_res:
                    worker_samples.append(r["elapsed_s"])
                    cmd_str = r["command"]
                rss_vals = [r["peak_rss_mb"] for r in worker_res if r["peak_rss_mb"] is not None]
                if len(rss_vals) == concurrency:
                    rss_sums.append(round(sum(rss_vals), 1))

                for wt in worker_targets:
                    shutil.rmtree(wt, ignore_errors=True)

            store_after = query_store_status(forge_bin, shared_env)
            wall_stats = compute_stats(wall_samples)
            reused_delta = (
                (store_after.reused_times - store_before.reused_times)
                if (
                    store_after.reused_times is not None
                    and store_before.reused_times is not None
                )
                else None
            )
            results["concurrent"] = {
                "description": (
                    f"{concurrency} parallel clean-target checkouts sharing an isolated warm FORGE_STORE"
                ),
                "concurrency": concurrency,
                "command": cmd_str,
                "stats": dataclasses.asdict(wall_stats),
                "worker_stats": dataclasses.asdict(compute_stats(worker_samples)),
                "throughput_builds_per_min": round(
                    (concurrency / wall_stats.median_s) * 60.0, 2
                )
                if wall_stats.median_s > 0
                else None,
                "combined_peak_rss_mb_max": max(rss_sums) if rss_sums else None,
                "store_reused_delta": reused_delta,
                "cache_before": dataclasses.asdict(store_before),
                "cache_after": dataclasses.asdict(store_after),
            }

        if "concurrent-compiling" in scenarios_requested:
            # Warm the isolated shared dependency store once, then edit `shared_file`
            # with a unique marker per checkout/iteration so every worker actively
            # compiles workspace crates in parallel under the shared Forge scheduler.
            _, shared_env = ensure_warm_fixture()
            shared_forge_home = Path(shared_env["FORGE_HOME"])
            concurrency = args.concurrency
            worker_checkouts = []
            for w in range(1, concurrency + 1):
                w_checkout = tmp_root / f"concurrent-compiling-checkout-{w}"
                extract_fixture(repo_root, revision, w_checkout)
                apply_cargo_config_jobs(w_checkout, args.cargo_config_jobs)
                worker_checkouts.append(w_checkout)

            store_before = query_store_status(forge_bin, shared_env)
            wall_samples = []
            worker_samples = []
            tree_rss_peaks: list[float] = []
            rustc_peaks: list[int] = []
            cmd_str = ""

            for i in range(1, args.concurrent_iterations + 1):
                barrier = threading.Barrier(concurrency)
                worker_targets = []
                for w in range(1, concurrency + 1):
                    wt = tmp_root / f"concurrent-compiling-target-{i}-{w}"
                    wt.mkdir(parents=True, exist_ok=True)
                    worker_targets.append(wt)
                    apply_bench_marker(
                        worker_checkouts[w - 1] / args.shared_file,
                        i * 100 + w,
                        f"concurrent_{w}",
                    )

                def _compiling_worker(idx: int) -> dict[str, Any]:
                    w_env = build_isolated_env(
                        dict(os.environ),
                        isolated_forge_home=shared_forge_home,
                        target_dir=worker_targets[idx],
                        cargo_incremental=args.cargo_incremental,
                        forge_jobs=args.jobs,
                        forge_power=args.power,
                        forge_scheduler=args.scheduler,
                    )
                    barrier.wait()
                    return run_timed_forge_build(
                        forge_bin,
                        build_args,
                        cwd=worker_checkouts[idx],
                        env=w_env,
                        offline=not args.online,
                    )

                sampler = ProcessTreeSampler(os.getpid())
                sampler.start()
                wall_start = time.perf_counter()
                with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as pool:
                    futs = [pool.submit(_compiling_worker, idx) for idx in range(concurrency)]
                    worker_res = [f.result() for f in futs]
                wall_elapsed = round(time.perf_counter() - wall_start, 3)
                tree_mem = sampler.stop()
                wall_samples.append(wall_elapsed)
                tree_rss_peaks.append(tree_mem["peak_tree_rss_mb"])
                rustc_peaks.append(tree_mem["peak_rustc_procs"])
                for r in worker_res:
                    worker_samples.append(r["elapsed_s"])
                    cmd_str = r["command"]

                for wt in worker_targets:
                    shutil.rmtree(wt, ignore_errors=True)

            store_after = query_store_status(forge_bin, shared_env)
            wall_stats = compute_stats(wall_samples)
            results["concurrent-compiling"] = {
                "description": (
                    f"{concurrency} parallel worktrees with distinct {args.shared_file} edits "
                    "compiling concurrently against a shared warm FORGE_STORE"
                ),
                "concurrency": concurrency,
                "edited_file": args.shared_file,
                "command": cmd_str,
                "stats": dataclasses.asdict(wall_stats),
                "worker_stats": dataclasses.asdict(compute_stats(worker_samples)),
                "throughput_builds_per_min": round(
                    (concurrency / wall_stats.median_s) * 60.0, 2
                )
                if wall_stats.median_s > 0
                else None,
                "peak_tree_rss_mb_max": max(tree_rss_peaks) if tree_rss_peaks else None,
                "peak_rustc_procs_max": max(rustc_peaks) if rustc_peaks else None,
                "cache_before": dataclasses.asdict(store_before),
                "cache_after": dataclasses.asdict(store_after),
            }

    developer_store_after = query_store_status(forge_bin, dict(os.environ))
    ci_results: list[dict[str, Any]] = []
    if args.ci_run_id:
        for run_id in args.ci_run_id:
            ci_results.append(fetch_ci_run(args.github_repo, run_id, None))
    elif args.include_ci:
        ci_results.append(fetch_ci_run(args.github_repo, None, revision))

    return {
        "schema_version": 1,
        "generated_at_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
        "revision": revision,
        "profile": args.profile or "dev",
        "build_args": build_args,
        "cargo_incremental": args.cargo_incremental or "inherited",
        "forge_jobs": args.jobs,
        "forge_power": args.power,
        "forge_scheduler": args.scheduler,
        "cargo_config_jobs": args.cargo_config_jobs,
        "machine": machine,
        "isolation": {
            "source_fixture": "git archive (disposable temp directory)",
            "developer_forge_home": str(source_forge_home),
            "developer_store_path": developer_store_before.store_path,
            "developer_store_units_before": developer_store_before.compiled_units,
            "developer_store_units_after": developer_store_after.compiled_units,
            "developer_store_reused_before": developer_store_before.reused_times,
            "developer_store_reused_after": developer_store_after.reused_times,
            "offline_cargo": not args.online,
        },
        "scenarios": results,
        "ci_runs": ci_results,
    }


def render_markdown(report: dict[str, Any]) -> str:
    m = report["machine"]
    lines = [
        "# Forge Build Performance Benchmark Report",
        "",
        f"- **Revision:** `{report['revision']}`",
        f"- **Generated (UTC):** `{report['generated_at_utc']}`",
        f"- **Profile / Target:** `{report['profile']}` (`{' '.join(report['build_args'])}`)",
        f"- **Forge:** `{m.get('forge_version', '')}`",
        f"- **Rustc / Cargo:** `{m.get('rustc_version', '')}` / `{m.get('cargo_version', '')}`",
        (
            f"- **Machine:** {m.get('cpu_model', m.get('arch', ''))} "
            f"({m.get('logical_cpus', '?')} logical CPUs"
            + (
                f", {m['performance_cores']}P+{m['efficiency_cores']}E"
                if "performance_cores" in m and "efficiency_cores" in m
                else ""
            )
            + f", {m.get('ram_gb', '?')} GB RAM, {m.get('os', '')} {m.get('os_version', '')})"
        ),
        "",
        "## Local Edit-to-Run Scenarios",
        "",
        "| Scenario | Runs | Samples (s) | Median (s) | Min (s) | Max (s) | Spread (s) | Peak RSS (MB) |",
        "|---|---:|---|---:|---:|---:|---:|---:|",
    ]
    for name, data in report.get("scenarios", {}).items():
        st = data["stats"]
        samples_str = ", ".join(f"{s:.3f}" for s in st["samples_s"])
        rss = (
            data.get("peak_tree_rss_mb_max")
            or data.get("peak_rss_mb_max")
            or data.get("combined_peak_rss_mb_max")
        )
        rss_str = f"{rss:.1f}" if isinstance(rss, (int, float)) else "n/a"
        lines.append(
            f"| `{name}` | {st['count']} | {samples_str} | {st['median_s']:.3f} | "
            f"{st['min_s']:.3f} | {st['max_s']:.3f} | {st['spread_s']:.3f} | {rss_str} |"
        )

    lines.extend(["", "### Isolated Cache State", ""])
    lines.append("| Scenario | Units (before → after) | Reused (before → after) | C/C++ Objects (after) |")
    lines.append("|---|---:|---:|---:|")
    for name, data in report.get("scenarios", {}).items():
        cb = data.get("cache_before") or {}
        ca = data.get("cache_after") or {}
        lines.append(
            f"| `{name}` | {cb.get('compiled_units')} → {ca.get('compiled_units')} | "
            f"{cb.get('reused_times')} → {ca.get('reused_times')} | {ca.get('c_cpp_objects')} |"
        )

    for ci in report.get("ci_runs", []):
        lines.extend(
            [
                "",
                f"## CI Stage Durations (Run `{ci['run_id']}`, `{ci['head_sha'][:12]}`, `{ci['conclusion']}`)",
                "",
                f"- **Total Wall Time:** `{ci['total_wall_s']}s`",
            ]
        )
        cp = ci.get("critical_path")
        if cp:
            lines.append(
                f"- **Critical Path:** `{cp['branch']}` ({' → '.join(cp['jobs'])}) = `{cp['duration_s']}s`"
            )
        lines.extend(
            [
                "",
                "| Job | Conclusion | Queue (s) | Duration (s) |",
                "|---|---|---:|---:|",
            ]
        )
        for job in ci.get("jobs", []):
            lines.append(
                f"| {job['name']} | {job['conclusion']} | {job['queue_s']} | {job['duration_s']} |"
            )

    return "\n".join(lines) + "\n"


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Run reproducible isolated Forge build benchmarks and CI timing analysis."
    )
    parser.add_argument(
        "--repo-root",
        default=str(REPO_ROOT),
        help="Repository root to archive fixtures from (default: current repo)",
    )
    parser.add_argument(
        "--rev",
        default="HEAD",
        help="Git revision to benchmark (default: HEAD)",
    )
    parser.add_argument(
        "--scenarios",
        default=",".join(DEFAULT_SCENARIOS),
        help=f"Comma-separated scenarios from {','.join(ALL_SCENARIOS)}",
    )
    parser.add_argument(
        "--cold-iterations",
        type=int,
        default=3,
        help="Number of repeated cold build runs (default: 3)",
    )
    parser.add_argument(
        "--warm-iterations",
        type=int,
        default=5,
        help="Number of repeated noop, leaf-edit, and shared-edit runs (default: 5)",
    )
    parser.add_argument(
        "--concurrent-iterations",
        type=int,
        default=3,
        help="Number of repeated concurrent checkout rounds (default: 3)",
    )
    parser.add_argument(
        "--concurrency",
        type=int,
        default=2,
        help="Number of parallel checkouts in the concurrent scenario (default: 2)",
    )
    parser.add_argument(
        "--profile",
        default=None,
        help="Optional Cargo/Forge profile (e.g. fast-release, release)",
    )
    parser.add_argument(
        "--build-arg",
        action="append",
        default=[],
        help="Repeatable argument passed to `forge build` (replaces default -p vertebrae-cli --bin vtb)",
    )
    parser.add_argument(
        "--leaf-file",
        default=DEFAULT_LEAF_FILE,
        help=f"Relative path to leaf source file (default: {DEFAULT_LEAF_FILE})",
    )
    parser.add_argument(
        "--shared-file",
        default=DEFAULT_SHARED_FILE,
        help=f"Relative path to shared source file (default: {DEFAULT_SHARED_FILE})",
    )
    parser.add_argument(
        "--cargo-incremental",
        default=None,
        help="Optional CARGO_INCREMENTAL value ('0', '1', or 'unset')",
    )
    parser.add_argument(
        "--jobs",
        type=int,
        default=None,
        help="Optional FORGE_JOBS override",
    )
    parser.add_argument(
        "--power",
        choices=("auto", "eco", "max"),
        default=None,
        help="Optional FORGE_POWER override (auto, eco, or max)",
    )
    parser.add_argument(
        "--scheduler",
        choices=("0", "1"),
        default=None,
        help="Optional FORGE_SCHEDULER override (0 disables cross-build CPU/memory sharing)",
    )
    parser.add_argument(
        "--cargo-config-jobs",
        type=int,
        default=None,
        help="Optional [build] jobs = N written into the isolated fixture's .cargo/config.toml",
    )
    parser.add_argument(
        "--online",
        action="store_true",
        help="Allow Cargo network access instead of passing --offline",
    )
    parser.add_argument(
        "--include-ci",
        action="store_true",
        help="Fetch GitHub Actions CI run timings for --rev via `gh`",
    )
    parser.add_argument(
        "--ci-run-id",
        action="append",
        default=[],
        help="Specific GitHub Actions CI run ID(s) to analyze via `gh`",
    )
    parser.add_argument(
        "--github-repo",
        default=DEFAULT_REPO,
        help=f"GitHub repository for CI lookup (default: {DEFAULT_REPO})",
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=None,
        help="Write machine-readable JSON report to this path",
    )
    parser.add_argument(
        "--markdown-out",
        type=Path,
        default=None,
        help="Write Markdown summary report to this path",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    report = run_scenarios(args)
    md = render_markdown(report)
    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if args.markdown_out:
        args.markdown_out.parent.mkdir(parents=True, exist_ok=True)
        args.markdown_out.write_text(md, encoding="utf-8")
    if not args.json_out and not args.markdown_out:
        sys.stdout.write(md)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
