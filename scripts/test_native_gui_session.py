import os
from pathlib import Path
import subprocess
import sys
import unittest


SESSION = Path(__file__).with_name("native-gui-session.py")


@unittest.skipUnless(sys.platform == "darwin", "requires launchd")
class NativeGuiSession(unittest.TestCase):
    def test_isolated_launch_forwards_context_output_and_status(self):
        result = subprocess.run(
            [sys.executable, SESSION, sys.executable, "-c",
             "import os, sys; print(os.getppid(), os.getcwd(), os.environ['VTB_TEST']); "
             "print(sys.argv[1], file=sys.stderr); sys.exit(7)", "argument with spaces"],
            env={**os.environ, "VTB_TEST": "test value"},
            capture_output=True, text=True, timeout=25,
        )
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assertIn(f"{os.getcwd()} test value", result.stdout)
        self.assertIn("argument with spaces", result.stdout)

    def test_stopping_one_launch_leaves_another_running(self):
        command = [sys.executable, SESSION, sys.executable, "-u", "-c",
                   "import os, time; print(os.getpid()); time.sleep(30)"]
        jobs = []
        try:
            for _ in range(2):
                job = subprocess.Popen(command, stdout=subprocess.PIPE, text=True)
                jobs.append(job)
            first, second = [int(job.stdout.readline()) for job in jobs]
            jobs[0].terminate()
            jobs[0].wait(timeout=10)
            os.kill(second, 0)
            for _ in range(50):
                try:
                    os.kill(first, 0)
                except ProcessLookupError:
                    break
                import time
                time.sleep(0.1)
            else:
                self.fail("development child survived launcher shutdown")
        finally:
            for job in jobs:
                job.terminate()
                job.communicate(timeout=10)
