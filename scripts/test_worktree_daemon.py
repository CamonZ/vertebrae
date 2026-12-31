from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest


CONTROLLER = Path(__file__).with_name("worktree-daemon.py")


def control(directory, action, *args):
    return subprocess.check_output(
        [sys.executable, CONTROLLER, directory, action, *args],
        text=True,
        stderr=subprocess.PIPE,
        timeout=20,
    ).strip()


class WorktreeDaemon(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        self.homes = [root / "checkout A", root / "checkout B"]
        for home in self.homes:
            self.addCleanup(control, home, "stop")

        self.binary = root / "fake daemon"
        self.build("one")

    def build(self, version):
        self.binary.write_text(
            "#!/bin/sh\n"
            f"echo {version} >> starts\n"
            "exec sleep 120\n"
        )
        self.binary.chmod(0o700)

    def test_isolated_lifecycles(self):
        a, b = self.homes
        expected = {a: [], b: []}
        running = {}

        for home, action, version in [
            (a, "ensure", "one"),
            (b, "ensure", "one"),
            (a, "ensure", "two"),
            (b, "stop", "two"),
            (b, "stop", "two"),
            (b, "ensure", "two"),
            (a, "stop", "two"),
            (a, "ensure", "two"),
        ]:
            with self.subTest(home=home, action=action, version=version):
                self.build(version)
                if action == "ensure":
                    with ThreadPoolExecutor(max_workers=4) as pool:
                        list(pool.map(lambda _: control(home, action, self.binary), range(4)))
                    if home not in running:
                        expected[home].append(version)
                        running[home] = int(control(home, "status"))
                        self.assertGreater(running[home], 0)
                else:
                    control(home, action)
                    running.pop(home, None)

                for directory in self.homes:
                    pid = int(control(directory, "status"))
                    self.assertEqual(pid, running.get(directory, 0))
                    if pid:
                        os.kill(pid, 0)
                    if expected[directory]:
                        observed = (directory / "starts").read_text().splitlines()
                        self.assertEqual(observed, expected[directory])

    def test_restart_replaces_only_its_own_daemon(self):
        a, b = self.homes
        control(b, "ensure", self.binary)
        neighbour = control(b, "status")

        for version in ["stopped", "running", "running again"]:
            with self.subTest(version=version):
                before = int(control(a, "status"))
                self.build(version)
                control(a, "restart", self.binary)

                after = int(control(a, "status"))
                os.kill(after, 0)
                self.assertNotEqual(after, before)
                if before:
                    self.assertRaises(ProcessLookupError, os.kill, before, 0)
                self.assertEqual((a / "starts").read_text().splitlines()[-1], version)

        self.assertEqual(control(b, "status"), neighbour)

    def test_overlapping_restarts_never_run_two_daemons(self):
        home = self.homes[0]
        self.binary.write_text(
            "#!/bin/sh\n"
            "trap 'sleep 0.3; echo exit >> events; exit' TERM\n"
            "echo start >> events\n"
            "while :; do sleep 0.05; done\n"
        )
        actions = ["restart", "ensure", "restart", "ensure", "restart"]
        with ThreadPoolExecutor(max_workers=len(actions)) as pool:
            list(pool.map(lambda action: control(home, action, self.binary), actions))
        control(home, "stop")

        events = (home / "events").read_text().split()
        runs = len(events) // 2
        self.assertEqual(events, ["start", "exit"] * runs)
        self.assertGreaterEqual(runs, actions.count("restart"))

    def test_restart_does_not_wait_for_what_the_daemon_left_behind(self):
        home = self.homes[0]
        self.binary.write_text(
            f"#!{sys.executable}\n"
            "import subprocess, time\n"
            "child = subprocess.Popen(['sleep', '30'], start_new_session=True, close_fds=False)\n"
            "open('child', 'w').write(str(child.pid))\n"
            "time.sleep(120)\n"
        )
        control(home, "ensure", self.binary)
        child = int((home / "child").read_text())
        self.addCleanup(os.kill, child, signal.SIGKILL)

        self.build("next")
        control(home, "restart", self.binary)
        os.kill(child, 0)
        self.assertEqual((home / "starts").read_text(), "next\n")

    def test_failed_launch_releases_lease_for_retry(self):
        home = self.homes[0]
        self.binary.write_text("#!/bin/sh\nexit 1\n")
        with self.assertRaises(subprocess.CalledProcessError):
            control(home, "ensure", self.binary)

        self.assertEqual(control(home, "status"), "0")
        self.build("fixed")
        control(home, "ensure", self.binary)
        self.assertEqual((home / "starts").read_text(), "fixed\n")

    def test_daemon_is_told_its_directory_without_leaking_it(self):
        home = self.homes[0]
        self.binary.write_text(
            "#!/bin/sh\n"
            'printf "%s\\n" "$@" "$VTB_WORKTREE_ROOT" "[$VTB_WORKTREE_DAEMON_DIR]" > seen\n'
            "exec sleep 120\n"
        )
        # Relative to the caller, while the daemon runs inside the directory.
        subprocess.run(
            [sys.executable, CONTROLLER, home.name, "ensure", self.binary],
            cwd=home.parent,
            env={**os.environ, "VTB_WORKTREE_DAEMON_DIR": home.name},
            check=True,
            timeout=20,
        )

        flag, directory, root, override = (home / "seen").read_text().splitlines()
        self.assertEqual(flag, "--data-dir")
        self.assertTrue(Path(directory).is_absolute())
        self.assertTrue(Path(directory).samefile(home))
        self.assertTrue(Path(root).samefile(CONTROLLER.resolve().parents[1]))
        self.assertEqual(override, "[]")

    def test_stale_pid_is_never_signalled(self):
        home = self.homes[0]
        home.mkdir()
        with subprocess.Popen(["sleep", "60"]) as unrelated:
            try:
                (home / "pid").write_text(str(unrelated.pid))
                self.assertEqual(control(home, "status"), "0")
                control(home, "stop")
                control(home, "ensure", self.binary)
                control(home, "stop")
                self.assertIsNone(unrelated.poll())
            finally:
                unrelated.terminate()


if __name__ == "__main__":
    unittest.main()
