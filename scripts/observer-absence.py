#!/usr/bin/env python3
"""Six sibling tickets on the integration lab's two locations while the app is closed.

    start     place the tickets and start their epic with the app open
    absence   with the app closed, let the tickets finish one at a time
    compare   with the app open again, compare the run on screen with the server

`start --blocked` takes builder-b offline and requires Xcode for ticket 5.
See docs/testing.md, "Observer absence".
"""

import argparse
import importlib.util
import json
from pathlib import Path
import random
import re
import sys
import time

ROOT = Path(__file__).resolve().parents[1]


def sibling(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), ROOT / f"scripts/{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


lab = sibling("integration-lab")
gui_cua = sibling("gui_cua")

HOMES = {1: "builder-a", 2: "builder-a", 3: "builder-b", 4: "builder-b", 5: "builder-a", 6: "builder-b"}
LIMITS = {"builder-a": 2, "builder-b": 1}
OFFLINE = "builder-b"
XCODE, XCODE_TICKET = "tool:xcode", 5
STEPS = ["build", "review"]
RECORD = lab.HOME / "observer-absence.json"
# Sacrum retries waiting tickets every five seconds, so one that could start would have.
RETRIED_SECONDS = 7
SCREEN_SECONDS = 20

# Every execution appends to `started` and holds its slot until `open` exists.
# The receipt is random, so only this execution can be the source of a copy of it.
BUILD = """
set -eu
log=~/absence/$1
mkdir -p "$log" ~/mocks
date +%s%N >> "$log/started"
while [ ! -e "$log/open" ]; do sleep 0.1; done
receipt="$(hostname) built $(cat /proc/sys/kernel/random/uuid)"
echo "$receipt" | tee -a "$log/receipts" > result.txt
cat > ~/mocks/$1.jsonl <<END
{"type":"system","subtype":"init","session_id":"$1"}
{"type":"assistant","session_id":"$1","message":{"id":"msg-$1","role":"assistant","content":[{"type":"text","text":"Reviewed: $receipt"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"Reviewed: $receipt","session_id":"$1","usage":{"input_tokens":1,"output_tokens":1}}
END
date +%s%N >> "$log/finished"
echo "$receipt"
"""

BUILD_STEP = """
let path = ".worktrees/" + task.id;
let added = vtb::cmd::run("git", ["worktree", "add", "-q", "-b", "ticket-" + task.id, path], #{});
if added.exit_code != 0 { throw added.stderr; }
let root = vtb::cmd::run("git", ["-C", path, "rev-parse", "--show-toplevel"], #{}).stdout;
root.trim();
vtb::tasks::update(task.id, #{ worktree: root });
let build = vtb::cmd::run("sh", ["-c", %s, "build", task.id], #{ cwd: root });
if build.exit_code != 0 { throw build.stderr; }
let receipt = build.stdout;
receipt.trim();
#{ receipt: receipt }
""" % json.dumps(BUILD)

REVIEW_PROMPT = json.dumps({"exit_code": 0, "delay_ms": 0, "stdout_file": "{{ task.id }}.jsonl", "stderr_file": None})


# The model. A ticket is built once the script let its build end.

def agrees(building, completed, built, blocked):
    """Whether the locations do what the limits call for, once nothing changes any more.

    Builds fill the slots. A review needs a slot too, so a built ticket may still
    wait at a location where builds take all of them, and only there.
    """
    for name, limit in LIMITS.items():
        here, builds = {ticket for ticket, home in HOMES.items() if home == name}, set(building[name])
        ready = here - built - blocked
        if not builds <= ready or len(builds) != min(limit, len(ready)):
            return False
        if len(builds) < limit and not here & built <= completed:
            return False
    return completed <= built


def most_at_once(builds):
    """The most builds that overlap. One that ends when another starts does not."""
    return max((sum(start <= at < end for start, end in builds) for at, _ in builds), default=0)


def discrepancies(results, refused=frozenset()):
    """Every way in which the tickets' results break the invariant.

    Refused tickets had no eligible location until they were stopped.
    A result holds what Sacrum recorded (`runs`) and what each location's own
    files show (`found`), which are independent of each other.
    """
    wrong = []
    for ticket, home in HOMES.items():
        result = results[ticket]

        def expect(claim, actual, expected):
            if actual != expected:
                wrong.append(f"ticket {ticket}: {claim} is {actual!r}, not {expected!r}")

        allowed = set() if ticket in refused else {home}
        expect("trace at other locations",
               [name for name, found in result["found"].items() if any(found.values()) and name not in allowed], [])
        if ticket in refused:
            expect("runs", [(run["status"], run["owner"], run["executions"]) for run in result["runs"]],
                   [("stopped", None, [])])
            continue

        found = result["found"][home]
        for what in ("started", "finished", "receipts", "reviews"):
            expect(f"number of {what}", len(found[what]), 1)
        expect("number of runs", len(result["runs"]), 1)
        if len(result["runs"]) != 1 or len(found["receipts"]) != 1:
            continue

        [run], [receipt] = result["runs"], found["receipts"]
        expect("run status", run["status"], "completed")
        expect("owner", run["owner"], home)
        expect("executions", [(each["step"], each["status"]) for each in run["executions"]],
               [(step, "completed") for step in STEPS])
        outputs = {each["step"]: each["output"] for each in run["executions"]}
        expect("build output", json.loads(outputs.get("build") or "null"), {"receipt": receipt})
        expect("review output", outputs.get("review"), f"Reviewed: {receipt}")
        expect("log", run["messages"], [f"Reviewed: {receipt}"])

    for name, limit in LIMITS.items():
        builds = [(int(found["started"][0]), int(found["finished"][0]))
                  for ticket, home in HOMES.items() if home == name
                  for found in [results[ticket]["found"][name]] if found["started"] and found["finished"]]
        if most_at_once(builds) > limit:
            wrong.append(f"{name} ran {most_at_once(builds)} builds at once, over its limit of {limit}")
    return wrong


# Reading the lab

def query(facts, text, **variables):
    answer = lab.graphql(facts, text, variables)
    if answer.get("errors"):
        raise lab.LabError(f"Sacrum refused a read: {answer['errors']}")
    [result] = answer["data"].values()
    return result


def log_messages(facts, run):
    """What the agent said."""
    entries, cursor = [], None
    while True:
        page = query(facts, """
            query($run: Uuid4!, $before: String) {
                task_run_log_history(task_run_id: $run, before_cursor: $before, limit: 50) {
                    entries { session_log { content } } has_more next_cursor
                }
            }""", run=run, before=cursor)
        entries += [json.loads(entry["session_log"]["content"]) for entry in page["entries"] if entry["session_log"]]
        if not page["has_more"]:
            return [entry["data"]["text"] for entry in entries if entry["type"] == "text"]
        cursor = page["next_cursor"]


def recorded(facts, task):
    """Sacrum's runs of a ticket, each with its owner, executions and log."""
    names = {daemon: name for name, daemon in facts["daemons"].items()}
    executions = query(facts, """
        query($id: Uuid4!) { step_executions(task_id: $id) { task_run_id step_name status output inserted_at } }
        """, id=task)
    executions.sort(key=lambda each: each["inserted_at"])

    runs = query(facts, """
        query($id: Uuid4!) { task_runs(task_id: $id) { id status actual_daemon_id } }""", id=task)
    return [{"id": run["id"], "status": run["status"], "owner": names.get(run["actual_daemon_id"]),
             "executions": [{"step": each["step_name"], "status": each["status"], "output": each["output"]}
                            for each in executions if each["task_run_id"] == run["id"]],
             "messages": log_messages(facts, run["id"])} for run in runs]


# One line per entry, and one per provider start with its directory.
FIND = """
cd
for ticket; do
    for what in started finished receipts; do
        sed "s/^/$ticket $what /" "absence/$ticket/$what" 2> /dev/null || true
    done
done
sed 's/^/- launch /' captures/launches.jsonl 2> /dev/null || true
"""


def found(facts, tasks):
    """What each location's own files say about the tickets."""
    numbers = {task: ticket for ticket, task in tasks.items()}
    result = {ticket: {name: {"started": [], "finished": [], "receipts": [], "reviews": []} for name in LIMITS}
              for ticket in HOMES}
    for name in LIMITS:
        # A stopped location keeps its volume, so read it in a container of its own.
        listed = lab.compose(facts, "run", "--rm", "-T", "--no-deps", name, "sh", "-euc", FIND, "find", *numbers)
        for line in listed.splitlines():
            task, what, value = line.split(" ", 2)
            if what == "launch":
                task, what = Path(json.loads(value)["cwd"]).name, "reviews"
            if task in numbers:
                result[numbers[task]][name][what].append(value)
    return result


def unfinished_builds(results):
    """The tickets that hold a slot, by the location whose files show them."""
    return {name: [ticket for ticket, result in results.items()
                   if len(result["found"][name]["started"]) > len(result["found"][name]["finished"])]
            for name in LIMITS}


def read(facts, record):
    traces = found(facts, record["tasks"])
    return {ticket: {"found": traces[ticket], "runs": recorded(facts, task)}
            for ticket, task in record["tasks"].items()}


# The scenario

def app_is_open():
    return bool(gui_cua.gui_pids())


def require_app(is_open):
    if app_is_open() != is_open:
        raise lab.LabError(f"The app must be {'open' if is_open else 'closed'} now")


def load():
    try:
        record = json.loads(RECORD.read_text())
    except FileNotFoundError:
        raise lab.LabError("There are no tickets. Run `scripts/observer-absence.py start` first.") from None
    record["tasks"] = {int(ticket): task for ticket, task in record["tasks"].items()}
    return record


def title_of(ticket):
    return f"Absence ticket {ticket}"


def add_workflows(facts):
    def workflow(name):
        return lab.vtb(facts, "workflow", "add", name)["workflow_id"]

    def step(flow, name, kind, order, *options):
        return lab.vtb(facts, "step", "add", name, "--workflow", flow, "--step-type", kind,
                       "--order", str(order), *options)["step_id"]

    epic, ticket = workflow("Absence epic"), workflow("Absence ticket")
    finish = step(epic, "finish", "finish", 1, "--harness", "claude")
    step(epic, "wait", "wait_children", 0, "--harness", "claude", "--transition-to", finish)

    finish = step(ticket, "finish", "finish", 2, "--harness", "claude")
    review = step(ticket, "review", "llm_inference", 1, "--harness", "claude", "--prompt", REVIEW_PROMPT,
                  "--transition-to", finish)
    step(ticket, "build", "execute", 0, "--script", BUILD_STEP, "--output-schema", '{"type":"object"}',
         "--transition-to", review)
    return epic, ticket


def add_tickets(facts):
    epic_workflow, ticket_workflow = add_workflows(facts)
    epic = lab.vtb(facts, "add", "Observer absence", "--level", "epic", "--workflow", epic_workflow)["task_id"]
    tasks = {ticket: lab.vtb(facts, "add", title_of(ticket), "--level", "ticket", "--parent", epic,
                             "--workflow", ticket_workflow)["task_id"] for ticket in HOMES}
    for name, limit in LIMITS.items():
        lab.mutate(facts, """
            mutation($id: Uuid4!, $limit: Int!) { setDaemonMaxConcurrency(id: $id, maxConcurrency: $limit) { id } }
            """, {"id": facts["daemons"][name], "limit": limit})
        here = [tasks[ticket] for ticket, home in HOMES.items() if home == name]
        lab.vtb(facts, "place", *here, "--at", facts["daemons"][name])
    return epic, tasks


def obstacles(facts, task):
    """What keeps a ticket from starting at the location it is pinned to."""
    [placement] = lab.vtb(facts, "place", task)["placements"]
    return [each["obstacles"] for each in placement["candidates"] if each["considered"]]


def block(facts, tasks):
    """Take a location offline and ask for a tool no Linux location has."""
    lab.vtb(facts, "place", tasks[XCODE_TICKET], "--require", XCODE)
    lab.compose(facts, "stop", OFFLINE)

    def offline():
        health = {each["id"]: each["health"] for each in query(facts, "{ daemons { id health } }")}
        return health[facts["daemons"][OFFLINE]] == "offline", health
    lab.wait_until(f"{OFFLINE} to be offline", lab.READY_SECONDS, offline)

    for ticket in sorted(blocked_tickets()):
        expected = {"kind": "missing_capability", "requirement": XCODE} if ticket == XCODE_TICKET else {"kind": "offline"}
        lab.check(obstacles(facts, tasks[ticket]) == [[expected]], f"ticket {ticket} is blocked by {expected}")
        answer = lab.graphql(facts, "mutation($id: Uuid4!) { runWorkflow(taskId: $id) { id } }", {"id": tasks[ticket]})
        refusal = [error["message"] for error in answer.get("errors", [])]
        lab.check(refusal and not recorded(facts, tasks[ticket]),
                  f"ticket {ticket} alone is refused without a run: {refusal}")


def blocked_tickets():
    return {ticket for ticket, home in HOMES.items() if home == OFFLINE} | {XCODE_TICKET}


def settle(facts, record, built, blocked):
    """Wait until the locations do what the model allows, and return what they build."""
    def settled():
        results = read(facts, record)
        building = unfinished_builds(results)
        completed = {ticket for ticket, result in results.items()
                     if [run["status"] for run in result["runs"]] == ["completed"]}
        return agrees(building, completed, built, blocked), (building, completed)
    return lab.wait_until(f"the tickets after {sorted(built)}", lab.RUN_SECONDS, settled)


def start(blocked):
    facts = lab.load()
    require_app(True)
    epic, tasks = add_tickets(facts)
    record = {"epic": epic, "tasks": tasks, "blocked": blocked}
    if blocked:
        block(facts, tasks)

    lab.vtb(facts, "start-taskrun", epic)
    building, _ = settle(facts, record, set(), blocked_tickets() if blocked else set())
    RECORD.write_text(json.dumps(record))
    print(f"ok  building with the app open: {building}")
    print("Now quit the app and run `scripts/observer-absence.py absence`.")


def release(facts, record, ticket):
    lab.compose(facts, "exec", "-T", HOMES[ticket], "sh", "-euc", 'touch ~/absence/"$1"/open', "release",
                record["tasks"][ticket])


def finish_all(facts, record, built, blocked, choose):
    """Let builds end one at a time, in an order from the seed."""
    building, _ = settle(facts, record, built, blocked)
    while tickets := sorted(ticket for here in building.values() for ticket in here):
        ticket = choose(tickets)
        release(facts, record, ticket)
        built = built | {ticket}
        building, completed = settle(facts, record, built, blocked)
        require_app(False)
        print(f"ok  with the app closed, ticket {ticket} was built, now building {building}, "
              f"completed {sorted(completed)}", flush=True)
    return built


def check_never_started(facts, record, tickets):
    time.sleep(RETRIED_SECONDS)
    results = read(facts, record)
    for ticket in sorted(tickets):
        runs = results[ticket]["runs"]
        lab.check(not any(results[ticket]["found"][name]["started"] for name in LIMITS)
                  and all(run["status"] == "queued" and not run["executions"] and not run["owner"] for run in runs),
                  f"ticket {ticket} waits without an execution or an owner")


def absence(seed):
    facts, record = lab.load(), load()
    require_app(False)
    print(f"    seed {seed}")
    choose = random.Random(seed).choice
    blocked = blocked_tickets() if record["blocked"] else set()
    built = finish_all(facts, record, set(), blocked, choose)

    if blocked:
        check_never_started(facts, record, blocked)
        lab.compose(facts, "start", OFFLINE)
        built = finish_all(facts, record, built, {XCODE_TICKET}, choose)
        check_never_started(facts, record, {XCODE_TICKET})
        # A queued ticket keeps its requirements, and its epic waits even for a stopped one.
        for task in (record["tasks"][XCODE_TICKET], record["epic"]):
            lab.vtb(facts, "stop-taskrun", task)

    ended = "stopped" if blocked else "completed"

    def epic_ended():
        statuses = [run["status"] for run in recorded(facts, record["epic"])]
        return statuses == [ended], statuses
    lab.wait_until(f"the epic to be {ended}", lab.RUN_SECONDS, epic_ended)
    check_results(facts, record)
    require_app(False)
    print(f"ok  the epic was {ended} with the app closed")
    print("Now open the app and run `scripts/observer-absence.py compare`.")


def check_results(facts, record):
    results, refused = read(facts, record), {XCODE_TICKET} if record["blocked"] else set()
    wrong = discrepancies(results, refused)
    if wrong:
        raise lab.LabError("\n".join(wrong))
    print(f"ok  tickets {sorted(set(HOMES) - refused)} ran once at their own location, "
          "and Sacrum has each output and log")
    if refused:
        print(f"ok  tickets {sorted(refused)} never ran")
    return results


# The app, driven and read through its accessibility tree

def window():
    windows = gui_cua.call("list_windows", pid=gui_cua.gui_pid())["windows"]
    [main] = [each["window_id"] for each in windows if each["title"] == "Vertebrae"]
    return main


def drive(action, **arguments):
    return gui_cua.run(argparse.Namespace(action=action, window=window(), **arguments))


def screen():
    """The names and texts on screen, in reading order."""
    tree = drive("state")["tree_markdown"]
    return re.findall(r'AX\w+ (?:= )?"(.*?)"(?= \[|$)', tree, re.MULTILINE)


def wait_for(prefix):
    """The screen from the first entry that starts like this."""
    def shown():
        entries = screen()
        places = [index for index, entry in enumerate(entries) if entry.startswith(prefix)]
        return bool(places), entries[places[0]:] if places else entries
    return lab.wait_until(f"{prefix!r} on screen", SCREEN_SECONDS, shown)


def click(prefix):
    drive("click", name=wait_for(prefix)[0])


def open_run(ticket, task):
    """The entries of the ticket's run pane, once it has loaded."""
    drive("key", keys=["cmd", "k"])
    drive("type", text=title_of(ticket))
    click(f"{title_of(ticket)} {task[:8]}")
    click("Open in chat")
    wait_for("Run status: ")
    return wait_for(f"{title_of(ticket)}, ")


def not_shown_once(pane, run, home):
    """What a finished run's pane should show once, and does not."""
    expected = ["Completed", run["id"][:8], f"{len(STEPS)} steps", f"on {home}", *STEPS, *run["messages"]]
    return [text for text in expected if pane.count(text) != 1]


def compare():
    facts, record = lab.load(), load()
    require_app(True)
    lab.check(not list(lab.OBSERVER.iterdir()), "the app's project folder has no checkout")
    results = check_results(facts, record)

    for ticket, task in record["tasks"].items():
        home, [run] = HOMES[ticket], results[ticket]["runs"]
        if run["status"] == "stopped":
            pane = open_run(ticket, task)
            owners = [entry for entry in pane if entry.startswith("on builder-")]
            lab.check("Stopped" in pane and not owners, f"ticket {ticket}: the pane shows a stopped run without an owner")
            continue

        def complete():
            wrong = not_shown_once(wait_for(f"{title_of(ticket)}, "), run, home)
            return not wrong, wrong
        open_run(ticket, task)
        lab.wait_until(f"the run of ticket {ticket} to be shown once", SCREEN_SECONDS, complete)
        print(f"ok  ticket {ticket}: the pane shows run {run['id'][:8]} on {home} with Sacrum's log", flush=True)

        click("View work")
        wait_for(f"Work at {home}")
        wait_for(json.loads(run["executions"][0]["output"])["receipt"])
        print(f"ok  ticket {ticket}: the work at {home} is the output that Sacrum recorded", flush=True)
        click("← Back")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("start").add_argument("--blocked", action="store_true",
                                              help="with an offline location and a tool that is missing")
    commands.add_parser("absence").add_argument("--seed", type=int, default=random.randrange(1000),
                                                help="order in which the tickets finish")
    commands.add_parser("compare")
    args = parser.parse_args()
    if args.command == "start":
        return start(args.blocked)
    if args.command == "compare":
        return compare()
    return absence(args.seed)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (lab.LabError, ValueError) as error:
        sys.exit(f"observer-absence: {error}")
