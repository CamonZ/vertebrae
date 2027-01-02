#!/usr/bin/env python3
"""A real Mac and a Linux machine with a part of a project's repositories.

Needs a running integration lab (`scripts/integration-lab.py up`) and a daemon and
provider mocks for this Mac (`forge build -p vertebrae-daemon -p daemon-acceptance --bins`).
Takes about two minutes.

An epic runs over both machines. Linux, which lacks one repository, gets the ticket
that needs Linux, and the Mac the one that needs the other repository. A ticket of
the Mac depends on the one from Linux, and waits until its commit was published and
fetched. Meanwhile the daemon of the Mac is killed, and Linux loses its connection
to Sacrum during a build.

`--mac-daemon` takes an older daemon. One that does not report readable commits
proves only the commit that is checked out, so the check checks it out then.
See docs/testing.md, "Mac and Linux fleet".
"""

import argparse
from contextlib import contextmanager
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import uuid

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("integration_lab", ROOT / "scripts/integration-lab.py")
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)

BUILT = ROOT / "target/debug"
LINUX = "builder-b"
OWN, SIBLING = "market_processor", "trade_gateway"
WAIT_SECONDS = 120
# Sacrum retries waiting tickets every five seconds, so one that could start would have.
RETRIED_SECONDS = 7

# Each build leaves a line per attempt beside the checkouts, and holds until it may end.
# One that needs a commit fails if it cannot read it.
BUILD = """
set -eu
log=../fleet-log
mkdir -p "$log"
uname -s >> "$log/$1.attempts"
[ ! -e "$log/$1.needs" ] || git -C market_processor show "$(cat "$log/$1.needs"):result.txt" > "$log/$1.input"
while [ ! -e "$log/$1.open" ]; do sleep 0.1; done
echo "built on $(uname -s) by $1"
"""

BUILD_STEP = """
let build = vtb::cmd::run("sh", ["-c", %s, "build", task.id], #{});
if build.exit_code != 0 { throw build.stderr; }
let said = build.stdout;
said.trim();
#{ said: said }
""" % json.dumps(BUILD)

GIT = ["git", "-c", "user.name=Fleet", "-c", "user.email=fleet@example.test", "-c", "commit.gpgsign=false"]


class Mac:
    """This Mac with a home of its own, which its daemon takes for the user's."""

    name = "the Mac"

    def __init__(self, directory, binary):
        # Run from a checkout, the daemon would share the home of that checkout's app.
        self.home, self.binary = directory / "home", directory / "vtb-daemon"
        shutil.copy(binary, self.binary)
        self.daemon = self.id = None
        self.root = directory / "fleet"
        for path in (self.home, self.root):
            path.mkdir()

    def environment(self):
        kept = {name: value for name, value in os.environ.items()
                if not name.startswith(("VTB_", "SEED_", "GIT_", "XDG_"))}
        # Sacrum gives no work to a daemon without providers, and a real Codex would leave a
        # server running in this home.
        mocks = {"CLAUDE_CODE_PATH": str(BUILT / "mock-claude"), "CODEX_PATH": str(BUILT / "mock-codex")}
        return kept | mocks | {"HOME": str(self.home), "RUST_LOG": "info"}

    def run(self, *command, stdin=None):
        result = subprocess.run(command, cwd=self.root, env=self.environment(), input=stdin, capture_output=True)
        if result.returncode:
            raise lab.LabError(f"{command[0]} failed on the Mac: {result.stderr.decode(errors='replace').strip()}")
        return result.stdout.decode().strip()

    def enroll(self, facts, project):
        created = lab.mutate(facts, """
            mutation($name: String) { createDaemon(name: $name) { daemon { id } enrollment_token } }
            """, {"name": f"fleet-mac-{project[:8]}"})
        self.id = created["daemon"]["id"]
        config = self.home / "Library/Application Support/vertebrae/config.toml"
        config.parent.mkdir(parents=True, mode=0o700)
        config.write_text(f'[projects.fleet]\nid = {json.dumps(project)}\npath = {json.dumps(str(self.root))}\n')
        self.run(self.binary, "enroll", "--endpoint", facts["url"], "--daemon-id", self.id, "--token-stdin",
                 "--bind-location", stdin=created["enrollment_token"].encode())

    def start(self):
        with (self.home / "daemon.log").open("a") as log:
            self.daemon = subprocess.Popen([self.binary], cwd=self.root, env=self.environment(),
                                           stdout=log, stderr=log)

    def kill(self):
        if self.daemon:
            self.daemon.kill()
            self.daemon.wait()
            self.daemon = None

    def leave(self, facts):
        self.kill()
        if self.id:
            lab.mutate(facts, "mutation($id: Uuid4!) { unregisterDaemon(id: $id) { id } }", {"id": self.id})


class Linux:
    name = LINUX

    def __init__(self, facts):
        self.facts, self.id, self.project = facts, facts["daemons"][LINUX], None
        self.root = f"/home/lab/{uuid.uuid4().hex[:8]}/fleet"
        lab.compose(facts, "exec", "-T", LINUX, "mkdir", "-p", self.root)

    def run(self, *command, stdin=None):
        return lab.compose(self.facts, "exec", "-T", "-w", self.root, LINUX, *command, stdin=stdin).strip()

    def register(self, project):
        self.run("vtb", "checkout", "add", f"fleet-{project[:8]}", project, self.root)
        self.project = project

    def leave(self):
        if self.project:
            self.run("vtb", "checkout", "remove", f"fleet-{self.project[:8]}")

    def network(self, verb):
        container = lab.compose(self.facts, "ps", "--quiet", LINUX).strip()
        network = f"{lab.PROJECT}_{LINUX}"
        lab.output(["docker", "network", verb, network, container], self.facts)


def clone(machine, repository):
    """A repository with one commit, the same on every machine."""
    dates = ["env", "GIT_AUTHOR_DATE=2027-01-01T00:00:00Z", "GIT_COMMITTER_DATE=2027-01-01T00:00:00Z"]
    machine.run("git", "init", "-q", "-b", "master", repository)
    machine.run("git", "-C", repository, "remote", "add", "origin", remote(repository))
    machine.run(*dates, *GIT, "-C", repository, "commit", "-q", "--allow-empty", "-m", "Start")


def remote(repository):
    return f"https://git.test/team/{repository}.git"


def refs(machine):
    return machine.run("git", "-C", OWN, "for-each-ref", "--format=%(refname) %(objectname)")


class Fleet:
    def __init__(self, facts, mac, linux):
        # Commands of the lab's account, for a project of this run only.
        project = lab.mutate(facts, """
            mutation($name: String!, $slug: String!) {
                createProject(name: $name, slug: $slug, codexInstalled: false, claudeInstalled: true) { id }
            }""", {"name": f"Fleet {uuid.uuid4().hex[:8]}", "slug": f"fleet-{uuid.uuid4().hex[:8]}"})["id"]
        self.facts = facts | {"project_id": project}
        self.project, self.mac, self.linux = project, mac, linux

    def vtb(self, *args):
        return lab.vtb(self.facts, *args)

    def set_up(self):
        for repository in (OWN, SIBLING):
            clone(self.mac, repository)
        clone(self.linux, OWN)
        self.mac.enroll(self.facts, self.project)
        self.linux.register(self.project)

        self.vtb("location", "origin", self.project, remote(OWN))
        for repository in (OWN, SIBLING):
            self.vtb("requirements", "repository", "declare", self.project, repository, remote(repository))
        self.vtb("requirements", "set", self.project, "--enforce-locations", "on", "--enforce-capabilities", "on",
                 "--save")
        for machine in (self.mac, self.linux):
            self.vtb("location", "enable", self.project, machine.id)
        self.mac.start()

    def remove(self):
        lab.mutate(self.facts, "mutation($id: Uuid4!) { deleteProject(id: $id) { id } }", {"id": self.project})

    def workflows(self):
        ticket = self.vtb("workflow", "add", f"Fleet ticket {self.project[:8]}")["workflow_id"]
        finish = self.step(ticket, "finish", "finish", 1)
        self.step(ticket, "build", "execute", 0, "--script", BUILD_STEP, "--output-schema", '{"type":"object"}',
                  "--transition-to", finish)
        epic = self.vtb("workflow", "add", f"Fleet epic {self.project[:8]}")["workflow_id"]
        finish = self.step(epic, "finish", "finish", 1)
        self.step(epic, "wait", "wait_children", 0, "--transition-to", finish)
        return epic, ticket

    def step(self, workflow, name, kind, order, *more):
        harness = [] if kind == "execute" else ["--harness", "claude"]
        return self.vtb("step", "add", name, "--workflow", workflow, "--step-type", kind, "--order", str(order),
                        *harness, *more)["step_id"]

    def add(self, title, level, workflow, *more):
        return self.vtb("add", title, "--level", level, "--workflow", workflow, *more)["task_id"]

    def decision(self, ticket, machine):
        """Why the ticket cannot start at the machine now, if so, and what is missing."""
        answer = lab.graphql(self.facts, """
            query($id: Uuid4!) { placementDecisions(taskId: $id) { daemonId reason unmet } }""", {"id": ticket})
        if answer.get("errors"):
            raise lab.LabError(f"Sacrum did not explain a placement: {answer['errors']}")
        decisions = {row["daemonId"]: (row["reason"], row["unmet"]) for row in answer["data"]["placementDecisions"]}
        return decisions.get(machine.id)

    def until_decided(self, ticket, machine, reason, text=""):
        def probe():
            decision = self.decision(ticket, machine)
            reached = decision and decision[0] == reason and any(text in each for each in decision[1] or [""])
            return reached, decision
        return lab.wait_until(f"{reason or 'eligibility'} at {machine.name}", WAIT_SECONDS, probe)

    def attempts(self, ticket):
        """What each machine's own files show."""
        script = f'cat "../fleet-log/{ticket}.attempts" 2>/dev/null || true'
        return {machine.name: machine.run("sh", "-c", script).split() for machine in (self.mac, self.linux)}

    def until_built(self, ticket, machine):
        lab.wait_until(f"a build at {machine.name}", WAIT_SECONDS,
                       lambda: (self.attempts(ticket)[machine.name], "no attempt"))

    def let_finish(self, ticket, machine):
        machine.run("sh", "-c", f'mkdir -p ../fleet-log; touch "../fleet-log/{ticket}.open"')

    def until_completed(self, task):
        def probe():
            shown = self.vtb("show", task)
            return shown["completed_at"] is not None, shown["run_history"]
        lab.wait_until("completion", WAIT_SECONDS, probe)

    def check_built_once(self, ticket, machine, system, what):
        expected = {self.mac.name: [], self.linux.name: []} | {machine.name: [system]}
        runs = self.vtb("show", ticket)["run_history"]
        lab.check(self.attempts(ticket) == expected and len(runs) == 1,
                  f"{what} ran once, only at {machine.name}")

    def has_not_started(self, ticket):
        lab.time.sleep(RETRIED_SECONDS)
        return not any(self.attempts(ticket).values())


def validate(fleet, reports_commits):
    mac, linux = fleet.mac, fleet.linux
    epic_workflow, ticket_workflow = fleet.workflows()
    epic = fleet.add("Fleet epic", "epic", epic_workflow)
    produce, sibling, consume = (fleet.add(title, "ticket", ticket_workflow, "--parent", epic)
                                 for title in ("Linux work", "Needs the sibling", "Builds on Linux work"))
    fleet.vtb("requirements", "set", "--ticket", produce, "--require", "os:linux", "--save")
    fleet.vtb("requirements", "set", "--ticket", sibling, "--repository", SIBLING, "--save")
    fleet.vtb("depend", consume, "--on", produce)
    fleet.vtb("place", consume, "--at", mac.id)

    fleet.until_decided(produce, linux, None)
    fleet.until_decided(sibling, mac, None)
    lab.check(fleet.decision(produce, mac) == ("placement_policy_unmet", ["os:linux (found macos)"]),
              "the Mac is refused the ticket that needs Linux")
    lab.check(fleet.decision(sibling, linux) == ("placement_policy_unmet", [f"repository:{SIBLING} (absent)"]),
              "only Linux is refused the ticket that needs the repository it lacks")

    fleet.vtb("start-taskrun", epic)
    fleet.until_built(produce, linux)
    fleet.let_finish(sibling, mac)
    fleet.until_completed(sibling)
    lab.check(fleet.has_not_started(consume), "the independent ticket finished while the dependent one waits")

    linux.network("disconnect")
    try:
        fleet.let_finish(produce, linux)
        lab.check(fleet.has_not_started(consume), "nothing starts while Linux is disconnected")
    finally:
        linux.network("connect")
    fleet.until_completed(produce)

    fleet.until_decided(consume, mac, "dependency_inputs_unavailable", "unpublished work")
    mac.kill()
    mac.start()
    fleet.until_decided(consume, mac, "dependency_inputs_unavailable", "unpublished work")
    lab.check(fleet.has_not_started(consume), "unpublished work keeps its dependent waiting, also after a restart")

    before = refs(mac)
    commit = publish(fleet, produce)
    problem = "(missing)" if reports_commits else "(not reported)"
    fleet.until_decided(consume, mac, "dependency_inputs_unavailable", f"revision:{commit} {problem}")
    lab.check(refs(mac) == before and fleet.has_not_started(consume), "a commit that is not on the Mac is not fetched")

    mac.run("sh", "-c", f'echo {commit} > "../fleet-log/{consume}.needs"')
    fleet.let_finish(consume, mac)
    mac.run("git", "-C", OWN, "fetch", "-q", str(mac.home / "published.bundle"), "HEAD:refs/heads/published")
    if not reports_commits:
        lab.check(fleet.has_not_started(consume), "an older daemon does not prove a commit it only fetched")
        mac.run("git", "-C", OWN, "checkout", "-q", "published")
    fleet.until_completed(epic)

    fleet.check_built_once(produce, linux, "Linux", "the ticket that needs Linux")
    fleet.check_built_once(sibling, mac, "Darwin", "the ticket that needs the sibling")
    fleet.check_built_once(consume, mac, "Darwin", "the dependent ticket")
    lab.check(mac.run("cat", f"../fleet-log/{consume}.input") == f"work of {produce}",
              "the dependent ticket read the work from Linux")


def publish(fleet, ticket):
    """What an owner does: commit on Linux, hand the commit over, and state it."""
    linux, mac = fleet.linux, fleet.mac
    linux.run("sh", "-c", f'echo "work of {ticket}" > {OWN}/result.txt')
    linux.run("git", "-C", OWN, "add", "result.txt")
    linux.run(*GIT, "-C", OWN, "commit", "-q", "-m", "Work")
    commit = linux.run("git", "-C", OWN, "rev-parse", "HEAD")
    bundle = lab.output([*lab.COMPOSE, "exec", "-T", "-w", f"{linux.root}/{OWN}", LINUX,
                         "git", "bundle", "create", "-q", "-", "HEAD"], fleet.facts)
    (mac.home / "published.bundle").write_bytes(bundle)
    lab.mutate(fleet.facts, """
        mutation($id: Uuid4!, $revisions: [String!]!) {
            setTaskPublishedRevisions(taskId: $id, revisions: $revisions) { id }
        }""", {"id": ticket, "revisions": [commit]})
    return commit


@contextmanager
def machines(facts, binary):
    # Short, because the path of the daemon's socket is limited.
    directory = Path(tempfile.mkdtemp(prefix="vtb-fleet-", dir="/tmp")).resolve()
    mac = Mac(directory, binary)
    try:
        yield mac, Linux(facts)
    except BaseException:
        mac.kill()
        lab.LOGS.mkdir(parents=True, exist_ok=True)
        if (mac.home / "daemon.log").exists():
            shutil.copy(mac.home / "daemon.log", lab.LOGS / "fleet-mac.log")
            print(f"The Mac's daemon log is {lab.LOGS / 'fleet-mac.log'}", file=sys.stderr)
        raise
    finally:
        mac.kill()
        shutil.rmtree(directory)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--mac-daemon", type=Path, default=BUILT / "vtb-daemon")
    parser.add_argument("--without-commit-reports", action="store_true",
                        help="the daemon is older and does not report readable commits")
    args = parser.parse_args()
    if sys.platform != "darwin":
        raise lab.LabError("This check needs a Mac. distributed_execution.feature and others run on Linux.")
    binary = args.mac_daemon.resolve()
    for needed in (binary, BUILT / "mock-claude", BUILT / "mock-codex"):
        if not needed.exists():
            raise lab.LabError(f"{needed} does not exist. Build it as described in --help.")

    facts = lab.load()
    with lab.exclusive(), machines(facts, binary) as (mac, linux):
        fleet = Fleet(facts, mac, linux)
        try:
            fleet.set_up()
            validate(fleet, not args.without_commit_reports)
        finally:
            # The lab is as it was before. Tasks of the project would keep the Mac registered.
            mac.kill()
            linux.leave()
            fleet.remove()
            mac.leave(facts)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except lab.LabError as error:
        sys.exit(f"fleet-validation: {error}")
