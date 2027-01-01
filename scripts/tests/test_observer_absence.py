"""The checks of observer-absence.py against generated histories.

A reference scheduler produces histories of the six tickets. The checks must
accept each of them and reject it after any single fault is added.
"""
import copy
import importlib.util
import itertools
import json
from pathlib import Path
import random
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("observer_absence", Path(__file__).parents[1] / "observer-absence.py")
absence = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(absence)

HISTORIES = 200


def subsets(items):
    items = list(items)
    return [set(chosen) for size in range(len(items) + 1) for chosen in itertools.combinations(items, size)]


def history(seed):
    """Results of a scheduler that starts and ends builds in any allowed order."""
    chooser = random.Random(seed)
    waiting, running, started, ended = list(absence.HOMES), [], {}, {}
    for now in itertools.count():
        startable = [ticket for ticket in waiting
                     if sum(absence.HOMES[other] == absence.HOMES[ticket] for other in running)
                     < absence.LIMITS[absence.HOMES[ticket]]]
        if not startable and not running:
            break
        ticket = chooser.choice(startable + running)
        source, target, times = (waiting, running, started) if ticket in waiting else (running, [], ended)
        source.remove(ticket)
        target.append(ticket)
        times[ticket] = now
    return {ticket: result(ticket, started[ticket], ended[ticket]) for ticket in absence.HOMES}


def result(ticket, start, end):
    home = absence.HOMES[ticket]
    receipt = f"{home} built {ticket}"
    found = {name: {"started": [], "finished": [], "receipts": [], "reviews": []} for name in absence.LIMITS}
    found[home] = {"started": [str(start)], "finished": [str(end)], "receipts": [receipt], "reviews": ["{}"]}
    outputs = {"build": json.dumps({"receipt": receipt}), "review": f"Reviewed: {receipt}"}
    executions = [{"step": step, "status": "completed", "output": outputs[step]} for step in absence.STEPS]
    return {"found": found, "runs": [{"id": str(ticket), "status": "completed", "owner": home,
                                      "executions": executions, "messages": [f"Reviewed: {receipt}"]}]}


def other(ticket):
    [name] = set(absence.LIMITS) - {absence.HOMES[ticket]}
    return name


# Each changes one ticket's result into one that breaks the invariant.
FAULTS = {
    "built twice": lambda ticket, here: here["found"][absence.HOMES[ticket]]["started"].append("99"),
    "reviewed twice": lambda ticket, here: here["found"][absence.HOMES[ticket]]["reviews"].append("{}"),
    "also started elsewhere": lambda ticket, here: here["found"][other(ticket)]["started"].append("99"),
    "never finished": lambda ticket, here: here["found"][absence.HOMES[ticket]]["finished"].clear(),
    "second run": lambda _ticket, here: here["runs"].append(here["runs"][0]),
    "no run": lambda _ticket, here: here["runs"].clear(),
    "second execution": lambda _ticket, here: here["runs"][0]["executions"].insert(0, here["runs"][0]["executions"][0]),
    "missing execution": lambda _ticket, here: here["runs"][0]["executions"].pop(),
    "another owner": lambda ticket, here: here["runs"][0].update(owner=other(ticket)),
    "no owner": lambda _ticket, here: here["runs"][0].update(owner=None),
    "still running": lambda _ticket, here: here["runs"][0].update(status="executing"),
    "another output": lambda _ticket, here: here["runs"][0]["executions"][0].update(output='{"receipt": "?"}'),
    "another review": lambda _ticket, here: here["runs"][0]["executions"][1].update(output="Reviewed: ?"),
    "lost log": lambda _ticket, here: here["runs"][0]["messages"].clear(),
    "repeated log": lambda _ticket, here: here["runs"][0]["messages"].append(here["runs"][0]["messages"][0]),
}


class ResultTests(unittest.TestCase):
    def test_every_allowed_history_is_accepted(self):
        for seed in range(HISTORIES):
            with self.subTest(seed=seed):
                self.assertEqual(absence.discrepancies(history(seed)), [])

    def test_any_single_fault_is_rejected(self):
        for (seed, ticket), (name, damage) in itertools.product(
                enumerate(list(absence.HOMES) * 3), FAULTS.items()):
            with self.subTest(seed=seed, ticket=ticket, fault=name):
                results = copy.deepcopy(history(seed))
                damage(ticket, results[ticket])
                wrong = absence.discrepancies(results)
                self.assertTrue(any(line.startswith(f"ticket {ticket}:") for line in wrong), wrong)

    def test_a_refused_ticket_must_not_have_run(self):
        for ticket in absence.HOMES:
            results = history(ticket)
            self.assertTrue(absence.discrepancies(results, {ticket}))

            nothing = {"started": [], "finished": [], "receipts": [], "reviews": []}
            results[ticket] = {"found": {name: dict(nothing) for name in absence.LIMITS},
                               "runs": [{"id": "1", "status": "stopped", "owner": None, "executions": [], "messages": []}]}
            self.assertEqual(absence.discrepancies(results, {ticket}), [])
            self.assertTrue(absence.discrepancies(results))

    def test_builds_over_a_limit_are_rejected(self):
        for name, limit in absence.LIMITS.items():
            results = history(0)
            here = [ticket for ticket, home in absence.HOMES.items() if home == name]
            for ticket in here[:limit + 1]:
                results[ticket] = result(ticket, 100, 200)
            self.assertEqual(absence.discrepancies(results),
                             [f"{name} ran {limit + 1} builds at once, over its limit of {limit}"])


class ScreenTests(unittest.TestCase):
    TREE = """- AXGroup "Absence ticket 1, Idle: completed, run, read-only"
  - [41] AXImage "Run status: completed" [help="Run status: completed"]
  - [46] AXStaticText = "Completed"
  - [47] AXStaticText = "d61f6817"
  - [49] AXStaticText = "2 steps"
  - [50] AXStaticText = "on builder-a"
  - [56] AXStaticText = "build"
  - [62] AXStaticText = "review"
  - [68] AXStaticText = "{"exit_code": 0, "stderr_file": null}"
  - [72] AXStaticText = "Reviewed: builder-a built 9af9"
"""
    RUN = {"id": "d61f6817-483e", "messages": ["Reviewed: builder-a built 9af9"]}

    def shown(self, tree):
        with patch.object(absence, "drive", return_value={"tree_markdown": tree}):
            return absence.not_shown_once(absence.screen(), self.RUN, "builder-a")

    def test_each_entry_must_be_shown_exactly_once(self):
        self.assertEqual(self.shown(self.TREE), [])
        for text in ("Completed", "d61f6817", "2 steps", "on builder-a", "build", "review", *self.RUN["messages"]):
            [line] = [line for line in self.TREE.splitlines(True) if f'= "{text}"' in line]
            with self.subTest(text=text):
                self.assertEqual(self.shown(self.TREE.replace(line, "")), [text])
                self.assertEqual(self.shown(self.TREE + line), [text])


class SettledTests(unittest.TestCase):
    def test_settled_locations_are_those_where_nothing_else_can_start(self):
        """Compares one location at a time, with the other one settled."""
        for name, limit in absence.LIMITS.items():
            here = {ticket for ticket, home in absence.HOMES.items() if home == name}
            [idle] = set(absence.LIMITS) - {name}
            away = set(absence.HOMES) - here

            for built, blocked, building, completed in itertools.product(subsets(here), repeat=4):
                # A step that is due could take a free slot.
                due = (here - built - blocked - building) | (built - completed)
                possible = building <= here - built - blocked and completed <= built and len(building) <= limit
                settled = possible and not (due and len(building) < limit)
                with self.subTest(name=name, built=built, blocked=blocked, building=building, completed=completed):
                    self.assertEqual(absence.agrees({name: building, idle: []}, completed, built, blocked | away),
                                     settled)


if __name__ == "__main__":
    unittest.main()
