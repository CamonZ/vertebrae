import importlib.util
import pathlib
import sys
import tempfile
import unittest

SCRIPT_PATH = pathlib.Path(__file__).resolve().parents[1] / "bench-forge-build.py"
SPEC = importlib.util.spec_from_file_location("bench_forge_build", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
bench = importlib.util.module_from_spec(SPEC)
sys.modules["bench_forge_build"] = bench
SPEC.loader.exec_module(bench)


class BenchForgeBuildTests(unittest.TestCase):
    def test_compute_stats_odd_and_even_samples(self) -> None:
        stats = bench.compute_stats([10.0, 2.0, 4.0, 6.0, 8.0])
        self.assertEqual(stats.count, 5)
        self.assertEqual(stats.median_s, 6.0)
        self.assertEqual(stats.min_s, 2.0)
        self.assertEqual(stats.max_s, 10.0)
        self.assertEqual(stats.spread_s, 8.0)
        self.assertGreater(stats.stdev_s, 0.0)

        single = bench.compute_stats([3.14159])
        self.assertEqual(single.median_s, 3.142)
        self.assertEqual(single.spread_s, 0.0)
        self.assertEqual(single.stdev_s, 0.0)

        with self.assertRaises(ValueError):
            bench.compute_stats([])

    def test_parse_forge_store_status(self) -> None:
        raw = """store            /tmp/iso-forge/store (FORGE_STORE)
compiled units   412 (2.1 MB of manifests)
files            820 (310.5 MB; 120 compressed, 42.1 MB)
incremental      12.3 MB / 25.0 MB (3 sessions)
reused           195 times, 48.7 s of rustc skipped
space saved      1.20 GB cloned into target dirs instead of rebuilt and stored again
C/C++ objects    44 (18.2 MB), reused 12 times, 3.5 s of compilation skipped
"""
        parsed = bench.parse_forge_store_status(raw)
        self.assertEqual(parsed.store_path, "/tmp/iso-forge/store")
        self.assertEqual(parsed.compiled_units, 412)
        self.assertEqual(parsed.files, 820)
        self.assertEqual(parsed.incremental_sessions, 3)
        self.assertEqual(parsed.reused_times, 195)
        self.assertEqual(parsed.rustc_skipped_s, 48.7)
        self.assertEqual(parsed.c_cpp_objects, 44)
        self.assertEqual(parsed.c_cpp_reused_times, 12)

    def test_parse_max_rss_mb_macos_and_linux(self) -> None:
        mac_stderr = "        1.23 real         2.00 user         0.50 sys\n" "          536870912  maximum resident set size\n"
        self.assertEqual(bench.parse_max_rss_mb(mac_stderr, "Darwin"), 512.0)

        linux_stderr = "\tMaximum resident set size (kbytes): 262144\n"
        self.assertEqual(bench.parse_max_rss_mb(linux_stderr, "Linux"), 256.0)

        self.assertIsNone(bench.parse_max_rss_mb("no rss here", "Darwin"))

    def test_create_isolated_forge_home_preserves_developer_store(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            dev_home = root / "dev-forge"
            (dev_home / "bin").mkdir(parents=True)
            (dev_home / "backend").mkdir(parents=True)
            (dev_home / "store").mkdir(parents=True)
            (dev_home / "native-cache").mkdir(parents=True)
            (dev_home / "manifest.json").write_text("{}", encoding="utf-8")
            (dev_home / "store" / "sentinel").write_text("do-not-touch", encoding="utf-8")

            iso_home = root / "iso-forge"
            iso_store = bench.create_isolated_forge_home(dev_home, iso_home)

            self.assertTrue((iso_home / "bin").is_symlink())
            self.assertTrue((iso_home / "backend").is_symlink())
            self.assertTrue((iso_home / "manifest.json").is_symlink())
            self.assertFalse(iso_store.is_symlink())
            self.assertFalse((iso_home / "native-cache").is_symlink())
            self.assertEqual(list(iso_store.iterdir()), [])

            env = bench.build_isolated_env(
                {
                    "PATH": "/usr/bin",
                    "CARGO_INCREMENTAL": "1",
                    "CARGO_BUILD_JOBS": "8",
                    "FORGE_POWER": "max",
                    "FORGE_SCHEDULER": "0",
                },
                isolated_forge_home=iso_home,
                target_dir=root / "iso-target",
                cargo_incremental="unset",
                forge_jobs=4,
            )
            self.assertEqual(env["FORGE_HOME"], str(iso_home))
            self.assertEqual(env["FORGE_STORE"], str(iso_store))
            self.assertEqual(env["CARGO_TARGET_DIR"], str(root / "iso-target"))
            self.assertNotIn("CARGO_INCREMENTAL", env)
            self.assertNotIn("CARGO_BUILD_JOBS", env)
            self.assertNotIn("FORGE_POWER", env)
            self.assertNotIn("FORGE_SCHEDULER", env)
            self.assertEqual(env["FORGE_JOBS"], "4")
            self.assertEqual((dev_home / "store" / "sentinel").read_text(encoding="utf-8"), "do-not-touch")

            env_power = bench.build_isolated_env(
                {"PATH": "/usr/bin", "FORGE_JOBS": "8"},
                isolated_forge_home=iso_home,
                target_dir=root / "iso-target",
                forge_power="eco",
                forge_scheduler="0",
            )
            self.assertNotIn("FORGE_JOBS", env_power)
            self.assertEqual(env_power["FORGE_POWER"], "eco")
            self.assertEqual(env_power["FORGE_SCHEDULER"], "0")

    def test_apply_cargo_config_jobs_creates_and_removes_config(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            checkout = pathlib.Path(tmp) / "checkout"
            checkout.mkdir()
            cfg = checkout / ".cargo" / "config.toml"

            bench.apply_cargo_config_jobs(checkout, 8)
            self.assertTrue(cfg.is_file())
            self.assertEqual(cfg.read_text(encoding="utf-8"), "[build]\njobs = 8\n")

            bench.apply_cargo_config_jobs(checkout, None)
            self.assertFalse(cfg.exists())

    def test_parse_ps_tree_snapshot_sums_descendant_rss_and_rustc_procs(self) -> None:
        ps_output = "\n".join(
            [
                "100 1 51200 python3",
                "101 100 10240 forge",
                "102 101 20480 cargo",
                "103 102 102400 /usr/bin/rustc",
                "104 102 204800 rustc",
                "105 100 2048 ps",
                "200 1 999999 rustc",
            ]
        )
        rss_mb, rustc_count = bench.parse_ps_tree_snapshot(ps_output, 100)
        # Descendants of 100 excluding `ps`: 10240 + 20480 + 102400 + 204800 = 337920 KB = 330.0 MB
        self.assertEqual(rss_mb, 330.0)
        self.assertEqual(rustc_count, 2)

    def test_apply_and_strip_bench_marker(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = pathlib.Path(tmp) / "lib.rs"
            original = "pub fn hello() -> u32 { 1 }\n"
            src.write_text(original, encoding="utf-8")

            bench.apply_bench_marker(src, 1, "leaf")
            first = src.read_text(encoding="utf-8")
            self.assertIn("fn __forge_bench_leaf_marker() -> u64 { 1 }", first)

            bench.apply_bench_marker(src, 2, "leaf")
            second = src.read_text(encoding="utf-8")
            self.assertIn("fn __forge_bench_leaf_marker() -> u64 { 2 }", second)
            self.assertEqual(second.count(bench.MARKER_BEGIN), 1)

            bench.strip_bench_marker(src, original)
            self.assertEqual(src.read_text(encoding="utf-8"), original)

    def test_analyze_ci_run_identifies_critical_path(self) -> None:
        sample_run = {
            "databaseId": 12345,
            "headSha": "cc9ac40faaa3d15f6999e6d58222029c990b0be5",
            "event": "push",
            "status": "completed",
            "conclusion": "success",
            "url": "https://example.invalid/runs/12345",
            "createdAt": "2026-12-25T12:00:00Z",
            "updatedAt": "2026-12-25T12:15:00Z",
            "jobs": [
                {
                    "name": "Rust checks",
                    "conclusion": "success",
                    "startedAt": "2026-12-25T12:00:05Z",
                    "completedAt": "2026-12-25T12:07:05Z",
                    "steps": [
                        {
                            "name": "Run Rust checks",
                            "conclusion": "success",
                            "startedAt": "2026-12-25T12:02:00Z",
                            "completedAt": "2026-12-25T12:06:30Z",
                        }
                    ],
                },
                {
                    "name": "Rust coverage",
                    "conclusion": "success",
                    "startedAt": "2026-12-25T12:00:05Z",
                    "completedAt": "2026-12-25T12:11:35Z",
                    "steps": [],
                },
                {
                    "name": "Build Lean proof dependencies",
                    "conclusion": "success",
                    "startedAt": "2026-12-25T12:00:05Z",
                    "completedAt": "2026-12-25T12:09:00Z",
                    "steps": [],
                },
                {
                    "name": "Lean proof (replay)",
                    "conclusion": "success",
                    "startedAt": "2026-12-25T12:09:02Z",
                    "completedAt": "2026-12-25T12:14:55Z",
                    "steps": [],
                },
                {
                    "name": "Check & Test",
                    "conclusion": "success",
                    "startedAt": "2026-12-25T12:14:56Z",
                    "completedAt": "2026-12-25T12:15:00Z",
                    "steps": [],
                },
            ],
        }
        analysis = bench.analyze_ci_run(sample_run)
        self.assertEqual(analysis["total_wall_s"], 900.0)
        self.assertEqual(analysis["critical_path"]["branch"], "Lean verification")
        self.assertEqual(
            analysis["critical_path"]["jobs"],
            ["Build Lean proof dependencies", "Lean proof (replay)", "Check & Test"],
        )
        self.assertEqual(analysis["critical_path"]["duration_s"], 892.0)

    def test_render_markdown_contains_required_sections(self) -> None:
        report = {
            "schema_version": 1,
            "generated_at_utc": "2026-12-25T16:00:00+00:00",
            "revision": "c114d350156156f8bd054285ecc95dc4c8dbd183",
            "profile": "dev",
            "build_args": ["-p", "vertebrae-cli", "--bin", "vtb"],
            "machine": {
                "os": "Darwin",
                "os_version": "27.4",
                "cpu_model": "Apple M5 Max",
                "logical_cpus": 18,
                "performance_cores": 6,
                "efficiency_cores": 12,
                "ram_gb": 48.0,
                "forge_version": "forge v0.2.3",
                "cargo_version": "cargo 1.99.1",
                "rustc_version": "rustc 1.99.1",
            },
            "scenarios": {
                "noop": {
                    "stats": {
                        "count": 3,
                        "samples_s": [0.11, 0.12, 0.13],
                        "median_s": 0.12,
                        "min_s": 0.11,
                        "max_s": 0.13,
                        "spread_s": 0.02,
                    },
                    "peak_rss_mb_max": 120.5,
                    "cache_before": {"compiled_units": 100, "reused_times": 0},
                    "cache_after": {"compiled_units": 100, "reused_times": 0, "c_cpp_objects": 5},
                }
            },
            "ci_runs": [],
        }
        md = bench.render_markdown(report)
        self.assertIn("`noop`", md)
        self.assertIn("Apple M5 Max", md)
        self.assertIn("forge v0.2.3", md)
        self.assertIn("Isolated Cache State", md)


if __name__ == "__main__":
    unittest.main()
