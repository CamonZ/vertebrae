#!/usr/bin/env python3
"""A disposable Sacrum with two headless Linux locations and this checkout's native GUI.

    up       replace this checkout's lab with a new one
    verify   prove that the locations are distinct, authenticated and separate
    gui      run the macOS app as an observer without a checkout
    vtb      run the CLI with the lab account, for example `vtb location list`
    status   show revisions, IDs and containers, without credentials
    down     remove the lab

See docs/testing.md, "Integration lab".
"""

import argparse
from contextlib import contextmanager
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import tomllib
import urllib.error
import urllib.request
import uuid

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("acceptance", ROOT / "scripts/acceptance.py")
acceptance = importlib.util.module_from_spec(spec)
spec.loader.exec_module(acceptance)

KEY = hashlib.sha256(os.fsencode(ROOT)).hexdigest()[:16]
PROJECT = f"vtb-lab-{KEY}"
IMAGE = f"vtb-lab:{KEY}"
HOME = ROOT / "test-output/integration-lab"
LOGS = ROOT / "test-output/integration-lab-logs"
STATE = HOME / "lab.json"
GUI_HOME = HOME / "gui-home"
# Outside the checkout, where Git would find this repository.
OBSERVER = Path("/tmp") / PROJECT / "lab-fixture"

COMPOSE = ["docker", "compose", "-p", PROJECT,
           "-f", str(ROOT / "docker-compose.dev.yml"), "-f", str(ROOT / "docker/integration-lab.yml")]
BUILDERS = ("builder-a", "builder-b")
CHECKOUT = "/home/lab/project"
READY_SECONDS = 90
RUN_SECONDS = 90
STOP_SECONDS = 60
FORWARD_SECONDS = 30

BUILD = """
tar -x -C /app >&2
source /app/docker/acceptance-forge.sh >&2
forge build --locked --quiet --bin vtb --bin vtb-daemon --bin vtb-gate >&2
forge build --locked --quiet -p daemon-acceptance --bin mock-claude --bin mock-codex >&2
mkdir -p /installed/bin
for tool in vtb vtb-daemon vtb-gate mock-claude mock-codex; do
    strip -o "/installed/bin/$tool" "target/debug/$tool"
done
tar -c -C /installed bin
"""

ENROLL = """
umask 077
mkdir -p ~/.config/vertebrae
printf '%s' "$2" > ~/.config/vertebrae/config.toml
exec vtb-daemon enroll --endpoint http://localhost:4000 --daemon-id "$1" --token-stdin --bind-location
"""

# Leaves a file named after the task in the home of whichever location runs it.
PROBE = """
let made = vtb::cmd::run("sh", ["-c", "hostname | tee ~/probe-$0", task.id], #{});
if made.exit_code != 0 { throw made.stderr; }
let host = made.stdout;
host.trim();
#{ host: host }
"""


class LabError(Exception):
    """The lab cannot do what was asked. The message holds no credentials."""


def environment(facts):
    """Compose's environment, without the caller's own backend, account or stack."""
    kept = {name: value for name, value in os.environ.items()
            if not name.startswith(("VTB_", "COMPOSE_", "SEED_"))}
    lab = {"VTB_LAB_IMAGE": IMAGE,
           "VTB_LAB_SECRET_KEY_BASE": facts.get("secret_key_base"),
           "VTB_LAB_PROJECT_ID": facts.get("project_id"),
           "SEED_TOKEN": facts.get("token"),
           "SEED_PASSWORD": facts.get("password")}
    return kept | {name: value for name, value in lab.items() if value}


def stream(phase, command, facts):
    if acceptance.run(command, environment(facts), LOGS, phase):
        raise LabError(f"{phase} failed, see {LOGS / phase}.log")


def output(command, facts, stdin=None):
    result = subprocess.run(command, cwd=ROOT, env=environment(facts), input=stdin, capture_output=True)
    if result.returncode:
        raise LabError(f"{command[0]} failed: {result.stderr.decode(errors='replace').strip()}")
    return result.stdout


def compose(facts, *args, stdin=None):
    return output([*COMPOSE, *args], facts, stdin).decode()


def vtb(facts, *args):
    return json.loads(compose(facts, "run", "--rm", "-T", "--no-deps", "cli", "vtb", "--json", *args))


# The lab is local; an HTTP proxy of the host must not see its credentials.
DIRECT = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def graphql(facts, query, variables=None, headers=None):
    """The response to a request, by default as the lab's account."""
    body = json.dumps({"query": query, "variables": variables or {}}).encode()
    headers = headers or {"Authorization": f"Bearer {facts['token']}"}
    request = urllib.request.Request(f"{facts['url']}/graphql", body,
                                     {"Content-Type": "application/json", **headers})
    with DIRECT.open(request, timeout=15) as response:
        return json.load(response)


def mutate(facts, query, variables):
    answer = graphql(facts, query, variables)
    if answer.get("errors"):
        raise LabError(f"Sacrum refused a change: {answer['errors']}")
    [result] = answer["data"].values()
    return result


def wait_until(description, seconds, probe):
    deadline = time.monotonic() + seconds
    while True:
        reached, observed = probe()
        if reached:
            return observed
        if time.monotonic() >= deadline:
            raise LabError(f"Waited {seconds}s for {description}, last saw {observed}")
        time.sleep(1)


# Stages of `up`, in order. Each records what later ones need in `facts`.

def build_tools(facts):
    """Compile the checkout for Linux and install the tools in the locations' image."""
    env = environment(facts)
    runner = env[acceptance.image_env("daemon")] = acceptance.image_ref("daemon")
    cache = acceptance.cache_key(str(ROOT))
    volumes = {"cargo": "/cargo", "forge": "/forge", "target": "/app/target", "rustup": "/usr/local/rustup"}
    names = output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], facts)
    present = b"\0".join(name for name in names.split(b"\0") if name and os.path.lexists(ROOT / os.fsdecode(name)))

    with acceptance.exclusive_lock(cache), tempfile.TemporaryDirectory() as context:
        if acceptance.prepare_images(["daemon"], env, LOGS):
            raise LabError(f"The build image is not available, see {LOGS}")
        mounts = [part for kind, target in volumes.items() for part in ("-v", f"{cache}-{kind}:{target}")]
        build = ["docker", "run", "--rm", "-i", "--label", f"com.docker.compose.project={PROJECT}",
                 "-w", "/app", "-e", "CARGO_HOME=/cargo", *mounts, runner, "bash", "-euc", BUILD]
        print("==> build-tools", flush=True)

        with tempfile.TemporaryFile() as sources, tempfile.TemporaryFile() as tools:
            subprocess.run(["tar", "--no-recursion", "--null", "-T", "-", "-c"], cwd=ROOT, input=present,
                           env=env | {"COPYFILE_DISABLE": "1"}, stdout=sources, check=True)
            sources.seek(0)
            with (LOGS / "build-tools.log").open("w") as log:
                status = subprocess.run(build, stdin=sources, stdout=tools, stderr=log, env=env).returncode
            if status:
                raise LabError(f"The Linux build failed, see {LOGS / 'build-tools.log'}")
            tools.seek(0)
            subprocess.run(["tar", "-x", "-C", context], stdin=tools, check=True)

        stream("image", ["docker", "build", "-t", IMAGE, "-f", str(ROOT / "docker/integration-lab.Dockerfile"),
                         context], facts)


def start_backend(facts):
    stream("backend", [*COMPOSE, "up", "-d", "--wait", "postgres", "sacrum"], facts)
    facts["url"] = "http://localhost:" + compose(facts, "port", "sacrum", "4000").strip().rsplit(":", 1)[1]
    # A virtual machine's engine forwards the port to this host a moment later.
    wait_until(f"{facts['url']} to answer on this host", FORWARD_SECONDS, lambda: answers(facts["url"]))


def answers(url):
    try:
        with DIRECT.open(f"{url}/healthz", timeout=5) as response:
            return response.status == 200, response.status
    except OSError as error:
        return False, error


def create_account(facts):
    script = (ROOT / "docker/seed_dev_data.exs").read_bytes()
    compose(facts, "run", "--rm", "-T", "--no-deps", "seeder", stdin=script)


def create_project(facts):
    project = mutate(facts, """
        mutation($name: String!, $slug: String!) {
            createProject(name: $name, slug: $slug, codexInstalled: false, claudeInstalled: true) { id }
        }""", {"name": "Lab fixture", "slug": "lab-fixture"})
    facts["project_id"] = project["id"]


def enroll_locations(facts):
    """Give each location a one-time credential. The account's token stays outside."""
    facts["daemons"] = {}
    config = project_config(facts, CHECKOUT)
    for name in BUILDERS:
        created = mutate(facts, """
            mutation($name: String) { createDaemon(name: $name) { daemon { id } enrollment_token } }
            """, {"name": name})
        daemon = created["daemon"]["id"]
        compose(facts, "run", "--rm", "-T", "--no-deps", name, "sh", "-euc", ENROLL, "enroll", daemon, config,
                stdin=created["enrollment_token"].encode())
        facts["daemons"][name] = daemon


def start_locations(facts):
    stream("locations", [*COMPOSE, "up", "-d", "--no-deps", *BUILDERS], facts)
    for daemon in facts["daemons"].values():
        vtb(facts, "location", "enable", facts["project_id"], daemon)
    wait_until("both locations to be ready", READY_SECONDS, lambda: ready(facts))
    # Vertebrae has no command for these settings yet.
    mutate(facts, """
        mutation($id: Uuid4!) { updateProject(id: $id, requireLocations: true, requireCapabilities: true) { id } }
        """, {"id": facts["project_id"]})


def record_revisions(facts):
    def inspect(image, template):
        return output(["docker", "image", "inspect", image, "--format", template], facts).decode().strip()

    sacrum = os.environ.get("SACRUM_IMAGE_REF", "ghcr.io/camonz/sacrum:master")
    release = compose(facts, "exec", "-T", BUILDERS[0], "vtb-daemon", "release-info")
    facts["revisions"] = {
        "vertebrae": output(["git", "rev-parse", "HEAD"], facts).decode().strip(),
        "uncommitted_changes": bool(output(["git", "status", "--porcelain"], facts).strip()),
        "source_fingerprint": acceptance.source_fingerprint(),
        "daemon": json.loads(release),
        "location_image": inspect(IMAGE, "{{.Id}}"),
        "sacrum": inspect(sacrum, '{{index .Config.Labels "org.opencontainers.image.revision"}}'),
        "sacrum_image": inspect(sacrum, "{{.Id}}"),
    }


STAGES = {stage.__name__: stage for stage in (
    build_tools, start_backend, create_account, create_project, enroll_locations, start_locations, record_revisions)}


def project_config(facts, path):
    return f'[projects.lab-fixture]\nid = {json.dumps(facts["project_id"])}\npath = {json.dumps(str(path))}\n'


def ready(facts):
    """Whether the project can be scheduled at the lab's locations, and only there."""
    known = vtb(facts, "location", "list")
    locations = {entry["id"]: entry["daemon_id"] for entry in known["locations"]}
    [project] = [entry for entry in known["projects"] if entry["id"] == facts["project_id"]]
    states = {locations[entry["location_id"]]: entry["state"] for entry in project["locations"]}
    fleet = {entry["id"]: entry["health"] for entry in graphql(facts, "{ daemons { id health } }")["data"]["daemons"]}
    observed = {daemon: (state, fleet[daemon]) for daemon, state in states.items()}
    return observed == dict.fromkeys(facts["daemons"].values(), ("ready", "healthy")), observed


def held(kind):
    """What Docker has of this lab, whoever created it and however that ended."""
    every = ["--all"] if kind == "container" else []
    listed = output(["docker", kind, "ls", *every, "--quiet",
                     "--filter", f"label=com.docker.compose.project={PROJECT}"], {})
    return listed.decode().split()


def remove():
    """Remove whatever exists of the lab."""
    LOGS.mkdir(parents=True, exist_ok=True)
    # First, so that an interrupted removal leaves no lab that looks usable.
    STATE.unlink(missing_ok=True)
    if (GUI_HOME / "daemon").exists():
        stop = [ROOT / "scripts/gui-macos.sh", "stop"]
        # A daemon can need longer to shut down than one stop command waits.
        wait_until("the GUI's daemon to stop", STOP_SECONDS,
                   lambda: (subprocess.run(stop, env=gui_environment({"url": "unused"})).returncode == 0, "running"))
    for kind in ("container", "network", "volume"):
        if names := held(kind):
            output(["docker", kind, "rm", "--force", *names], {})
    for directory in (HOME, OBSERVER.parent):
        if directory.exists():
            shutil.rmtree(directory)


def up(fail_after=None):
    remove()
    facts = {"token": f"sac_{secrets.token_urlsafe(32)}", "password": secrets.token_urlsafe(24),
             "secret_key_base": secrets.token_urlsafe(64)}
    try:
        for name, stage in STAGES.items():
            stage(facts)
            if name == fail_after:
                raise LabError(f"Injected failure after {name}")
        save(facts)
    except BaseException:
        # A second Ctrl-C must not interrupt the removal.
        for number in (signal.SIGINT, signal.SIGTERM):
            signal.signal(number, signal.SIG_IGN)
        # Removal takes the containers' logs with it.
        acceptance.run([*COMPOSE, "logs", "--no-color", "--tail", "200"], environment(facts), LOGS, "failure")
        remove()
        raise
    status()


def save(facts):
    """The lab exists for other commands once this file does."""
    HOME.mkdir(mode=0o700, parents=True)
    with open(HOME / "next.json", "x", opener=lambda path, flags: os.open(path, flags, 0o600)) as file:
        json.dump(facts, file, indent=2)
    (HOME / "next.json").rename(STATE)


def load():
    try:
        return json.loads(STATE.read_text())
    except FileNotFoundError:
        raise LabError("There is no lab. Run `scripts/integration-lab.py up` first.") from None


def status():
    facts = load()
    print(json.dumps({name: facts[name] for name in ("url", "project_id", "daemons", "revisions")}, indent=2))
    print(compose(facts, "ps", "--all"), end="")


# Verification

def check(holds, claim):
    if not holds:
        raise LabError(f"Not true: {claim}")
    print(f"ok  {claim}", flush=True)


def accepted(facts, daemon, token):
    """Whether Sacrum serves this daemon ID with this access token."""
    query = "query($id: Uuid4!) { project(id: $id) { id } }"
    try:
        answer = graphql(facts, query, {"id": facts["project_id"]},
                         {"Authorization": f"Bearer {token}", "X-Daemon-ID": daemon})
    except urllib.error.HTTPError as error:
        if error.code in (401, 403):
            return False
        raise
    return (answer.get("data") or {}).get("project") == {"id": facts["project_id"]}


def verify_credentials(facts):
    tokens = {}
    for name in BUILDERS:
        files = compose(facts, "exec", "-T", name, "sh", "-euc", "cat ~/.config/vertebrae/*.toml")
        check(facts["token"] not in files, f"{name} does not have the account's token")
        enrollment = tomllib.loads(compose(facts, "exec", "-T", name, "sh", "-euc", "cat ~/.config/vertebrae/daemon.toml"))
        check(enrollment["daemon_id"] == facts["daemons"][name], f"{name} is enrolled as its own daemon")
        tokens[name] = enrollment["access_token"]

    for holder, token in tokens.items():
        for name, daemon in facts["daemons"].items():
            expected = holder == name
            verb = "accepts" if expected else "refuses"
            check(accepted(facts, daemon, token) == expected, f"Sacrum {verb} {holder}'s credential for {name}")


def probe_workflow(facts):
    workflow = vtb(facts, "workflow", "add", f"Probe {uuid.uuid4().hex[:8]}")["workflow_id"]
    finish = vtb(facts, "step", "add", "finish", "--workflow", workflow, "--step-type", "finish",
                 "--harness", "claude", "--order", "1")["step_id"]
    vtb(facts, "step", "add", "probe", "--workflow", workflow, "--step-type", "execute", "--script", PROBE,
        "--output-schema", '{"type":"object"}', "--transition-to", finish)
    return workflow


def verify_execution(facts):
    """Run one pinned task at each location and look for its file in every home."""
    workflow = probe_workflow(facts)
    tasks = {}
    for name in BUILDERS:
        tasks[name] = vtb(facts, "add", f"Probe {name}", "--level", "ticket", "--workflow", workflow)["task_id"]
        vtb(facts, "place", tasks[name], "--at", facts["daemons"][name])
        vtb(facts, "start-taskrun", tasks[name])

    for name, task in tasks.items():
        def completed():
            shown = vtb(facts, "show", task)
            return shown["completed_at"] is not None, shown["run_history"]
        wait_until(f"the task at {name} to complete", RUN_SECONDS, completed)

    for name in BUILDERS:
        found = compose(facts, "exec", "-T", name, "sh", "-euc", 'cd; grep -H "" probe-*').splitlines()
        own = f"probe-{tasks[name]}:{name}"
        others = {f"probe-{task}" for other, task in tasks.items() if other != name}
        check(own in found and not others & {line.split(":")[0] for line in found},
              f"the task pinned to {name} ran there and wrote only to its filesystem")


def verify():
    facts = load()
    known = vtb(facts, "location", "list")["locations"]
    own = {entry["daemon_id"]: entry["id"] for entry in known if entry["daemon_id"] in facts["daemons"].values()}
    check(len(set(own.values())) == len(BUILDERS), "Sacrum binds the daemons to two distinct locations")

    is_ready, states = ready(facts)
    check(is_ready, f"the project can run at exactly these locations: {states}")
    verify_credentials(facts)
    verify_execution(facts)
    if OBSERVER.exists():
        check(not list(OBSERVER.iterdir()), "the observer's project folder is empty")


# Observer

def gui_environment(facts):
    kept = {name: value for name, value in os.environ.items() if not name.startswith("VTB_")}
    return kept | {"VTB_GUI_BACKEND_URL": facts["url"], "VTB_GUI_APP_HOME": str(GUI_HOME),
                   "SEED_TOKEN": facts.get("token", "")}


def gui():
    facts = load()
    config = GUI_HOME / "Library/Application Support/vertebrae/config.toml"
    # The app lists the projects in its own configuration, which needs a folder.
    OBSERVER.mkdir(mode=0o700, parents=True, exist_ok=True)
    if not config.exists():
        config.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        account = f'[sacrum]\nurl = {json.dumps(facts["url"])}\ntoken = {json.dumps(facts["token"])}\n\n'
        config.touch(mode=0o600)
        config.write_text(account + project_config(facts, OBSERVER))
    app = subprocess.Popen([ROOT / "scripts/gui-macos.sh", "start"], env=gui_environment(facts),
                           start_new_session=True)
    try:
        return app.wait()
    except BaseException:
        acceptance.terminate(app)
        raise


@contextmanager
def exclusive():
    """One command at a time may change the lab or run its GUI."""
    lock = acceptance.exclusive_lock(PROJECT)
    try:
        lock.__enter__()
    except RuntimeError:
        raise LabError("The lab is in use. Quit its GUI or wait for the other command.") from None
    try:
        yield
    finally:
        lock.__exit__(None, None, None)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("up").add_argument("--fail-after", choices=STAGES, help="inject a startup failure")
    for name in ("verify", "gui", "status", "down"):
        commands.add_parser(name)
    commands.add_parser("vtb").add_argument("arguments", nargs=argparse.REMAINDER)
    args = parser.parse_args()

    def interrupted(signum, _frame):
        raise KeyboardInterrupt(f"received signal {signum}")
    signal.signal(signal.SIGTERM, interrupted)

    if args.command == "vtb":
        return subprocess.run([*COMPOSE, "run", "--rm", "--no-deps", "cli", "vtb", *args.arguments],
                              env=environment(load())).returncode
    if args.command in ("verify", "status"):
        return {"verify": verify, "status": status}[args.command]()
    with exclusive():
        if args.command == "up":
            return up(args.fail_after)
        return {"gui": gui, "down": remove}[args.command]()


if __name__ == "__main__":
    try:
        sys.exit(main())
    except LabError as error:
        sys.exit(f"integration-lab: {error}")
    except KeyboardInterrupt:
        sys.exit(130)
