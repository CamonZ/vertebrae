"""Lifecycle of the integration lab against a Docker that is a folder of files.

Every pair of commands, followed by a last `up` or `down`, runs the production `up` and `remove`, each in
its own process so that a kill is a real one, and is compared with the outcome
that verification/integration-lab/IntegrationLab.tla allows.
"""
import importlib.util
import io
import itertools
import json
import os
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
import shutil
import tempfile
import traceback
import unittest
from unittest.mock import MagicMock, patch

SPEC = importlib.util.spec_from_file_location("integration_lab", Path(__file__).parents[1] / "integration-lab.py")
lab = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(lab)

KINDS = ("container", "network", "volume")
KILLED = 9
FAILED = 1

# (command, the stage or removal after which it fails or is killed)
UP = [("up", None, None)]
FAIL = [("up", "fail", kind) for kind in KINDS]
KILL = [("up", "kill", kind) for kind in KINDS]
DOWN = [("down", None, None)]
KILL_DOWN = [("down", "kill", kind) for kind in KINDS]
EVERY = UP + FAIL + KILL + DOWN + KILL_DOWN


class FakeDocker:
    """Resources are files named after their kind and project."""

    def __init__(self, folder):
        self.folder = folder
        self.kill_after_removing = None

    def create(self, kind, project=lab.PROJECT):
        (self.folder / f"{kind}.{project}.{len(list(self.folder.iterdir()))}").touch()

    def __call__(self, command, _facts, _stdin=None):
        _docker, kind, action, *rest = command
        if action == "rm":
            for name in rest[1:]:
                (self.folder / name).unlink()
            if self.kill_after_removing == kind:
                os._exit(KILLED)
            return b""
        project = rest[-1].removeprefix("label=com.docker.compose.project=")
        return "\n".join(path.name for path in self.folder.glob(f"{kind}.{project}.*")).encode()

    def contents(self):
        return sorted(path.name for path in self.folder.iterdir())


class LifecycleTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        home = self.root / "integration-lab"
        for name, value in {"HOME": home, "STATE": home / "lab.json", "GUI_HOME": home / "gui-home",
                            "LOGS": self.root / "logs", "OBSERVER": self.root / "observer/project"}.items():
            patcher = patch.object(lab, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def reset(self):
        for path in self.root.iterdir():
            shutil.rmtree(path)
        (self.root / "docker").mkdir()
        self.docker = FakeDocker(self.root / "docker")
        for kind in KINDS:
            self.docker.create(kind, "installed")
        self.installed = self.docker.contents()

    def run_command(self, command, fault, at):
        """Run one command in a process of its own and return how it ended."""
        child = os.fork()
        if child:
            return os.waitstatus_to_exitcode(os.waitpid(child, 0)[1])

        def stage(kind):
            def create(facts):
                self.docker.create(kind)
                facts[kind] = facts["token"]
                if (command, fault, at) == ("up", "kill", kind):
                    os._exit(KILLED)
            return create

        if command == "down":
            self.docker.kill_after_removing = at
        status = 2
        try:
            with patch.object(lab, "STAGES", {kind: stage(kind) for kind in KINDS}), \
                    patch.object(lab, "output", self.docker), patch.object(lab, "status"), \
                    patch.object(lab.acceptance, "run", return_value=0):
                if command == "up":
                    lab.up(at)
                else:
                    lab.remove()
            status = 0
        except lab.LabError:
            status = FAILED
        except BaseException:
            traceback.print_exc()
        finally:
            os._exit(status)

    def test_every_history_ends_whole_or_empty_and_spares_other_projects(self):
        tokens = set()
        for history in itertools.product(EVERY, EVERY, UP + DOWN):
            self.reset()
            for command, fault, at in history:
                had = set(self.docker.contents()) - set(self.installed)
                ended = self.run_command(command, fault, at)
                held = set(self.docker.contents()) - set(self.installed)

                with self.subTest(history=history, step=(command, fault, at)):
                    self.assertLessEqual(set(self.installed), set(self.docker.contents()))
                    # Removing a kind that is absent offers no point to be killed at.
                    killed = fault == "kill" and (command == "up" or any(name.startswith(at) for name in had))
                    self.assertEqual(ended, KILLED if killed else FAILED if fault == "fail" else 0)

                    whole = command == "up" and ended == 0
                    self.assertEqual(lab.STATE.exists(), whole)
                    if whole:
                        self.assertEqual(sorted(name.split(".")[0] for name in held), sorted(KINDS))
                        facts = lab.load()
                        self.assertEqual({facts[kind] for kind in KINDS}, {facts["token"]})
                        self.assertNotIn(facts["token"], tokens)
                        tokens.add(facts["token"])
                        self.assertEqual(lab.STATE.stat().st_mode & 0o777, 0o600)
                    elif not killed:
                        self.assertEqual(held, set())
                        self.assertFalse(lab.HOME.exists())

    def test_the_lock_admits_one_command_and_dies_with_it(self):
        with patch.object(lab, "PROJECT", f"vtb-lab-test-{os.getpid()}"):
            ready, started = os.pipe()
            hold, release = os.pipe()
            child = os.fork()
            if child == 0:
                os.close(release)
                with lab.exclusive():
                    os.write(started, b"1")
                    os.read(hold, 1)
                    os._exit(KILLED)
            os.close(hold)
            os.read(ready, 1)
            with self.assertRaisesRegex(lab.LabError, "in use"), lab.exclusive():
                pass
            os.close(release)
            os.waitpid(child, 0)
            with lab.exclusive():
                pass
            os.close(ready)
            os.close(started)


class ForwardedPortTests(unittest.TestCase):
    """The engine reports a port before this host can reach it."""

    def start_backend(self, answers):
        with patch.object(lab, "stream"), patch.object(lab, "compose", return_value="127.0.0.1:4321\n"), \
                patch.object(lab.DIRECT, "open", side_effect=answers) as opened, \
                patch.object(lab.time, "sleep"), patch.object(lab.time, "monotonic", side_effect=itertools.count()):
            facts = {}
            lab.start_backend(facts)
        return facts, opened.call_count

    def test_a_late_port_is_waited_for(self):
        healthy = MagicMock()
        healthy.__enter__.return_value.status = 200
        for refusals in range(5):
            facts, attempts = self.start_backend([ConnectionRefusedError()] * refusals + [healthy])
            self.assertEqual((facts["url"], attempts), ("http://localhost:4321", refusals + 1))

    def test_a_port_that_never_opens_is_named(self):
        with self.assertRaisesRegex(lab.LabError, "http://localhost:4321 to answer on this host.*refused"):
            self.start_backend(itertools.repeat(ConnectionRefusedError("refused")))


class IsolationTests(unittest.TestCase):
    CALLER = {"VTB_TOKEN": "installed", "VTB_URL": "https://installed", "VTB_PROJECT_ID": "installed",
              "COMPOSE_PROJECT_NAME": "installed", "COMPOSE_FILE": "installed", "SEED_TOKEN": "installed"}

    def test_the_callers_account_and_stack_never_reach_the_lab(self):
        with patch.dict(os.environ, self.CALLER):
            self.assertNotIn("installed", {value for name, value in lab.environment({}).items() if name in self.CALLER})
            seen = lab.gui_environment({"url": "http://localhost:1", "token": "lab"})
        self.assertEqual(seen["SEED_TOKEN"], "lab")
        self.assertFalse({"VTB_TOKEN", "VTB_URL", "VTB_PROJECT_ID"} & set(seen))

    def test_status_prints_no_credentials(self):
        secrets = {"token": "secret-token", "password": "secret-password", "secret_key_base": "secret-key"}
        facts = secrets | {"url": "http://localhost:1", "project_id": "p", "daemons": {}, "revisions": {}}
        printed = io.StringIO()
        with patch.object(lab, "load", return_value=facts), patch.object(lab, "compose", return_value=""), \
                redirect_stdout(printed), redirect_stderr(printed):
            lab.status()
        self.assertIn("http://localhost:1", printed.getvalue())
        self.assertNotIn("secret", printed.getvalue())
        json.loads(printed.getvalue())


if __name__ == "__main__":
    unittest.main()
