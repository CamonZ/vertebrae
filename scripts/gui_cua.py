#!/usr/bin/env python3
"""Drive the native development GUI for this checkout using cua-driver."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SOURCES = ROOT / "crates/gui/src-tauri"
SESSION = "vtb-" + hashlib.sha256(bytes(ROOT)).hexdigest()[:16]


def gui_pids():
    """The running apps of this checkout."""
    # The binary can live in a shared Cargo target directory. Tauri starts it
    # from src-tauri, whereas the installed app also named gui runs elsewhere.
    result = subprocess.run(
        ["lsof", "-nP", "-a", "-c", "/^gui$/", "-d", "cwd", "-Fpn"],
        capture_output=True, text=True,
    )
    matches = []
    pid = None
    for line in result.stdout.splitlines():
        if line.startswith("p"):
            pid = int(line[1:])
        elif pid and line.startswith("n") and Path(line[1:]).resolve() == SOURCES:
            matches.append(pid)
    return matches


def gui_pid():
    matches = gui_pids()
    if len(matches) != 1:
        raise ValueError(f"Expected one gui process in {SOURCES}, found {matches}. "
                         "Check scripts/gui-macos.sh status and the launcher log.")
    return matches[0]


def call(tool, **args):
    result = subprocess.run(
        ["cua-driver", "call", tool, json.dumps(dict(args, session=SESSION))],
        capture_output=True, text=True, timeout=30,
    )
    if result.returncode:
        raise ValueError(result.stdout.strip() or result.stderr.strip() or f"{tool} failed")
    reply = json.loads(result.stdout)
    if isinstance(reply, dict) and reply.get("refusal"):
        raise ValueError(str(reply["refusal"]))
    return reply


def run(args):
    if args.action == "end":
        return call("end_session")
    pid = gui_pid()
    call("start_session")
    windows = call("list_windows", pid=pid)["windows"]
    if args.action == "windows":
        return {"pid": pid, "session": SESSION, "windows": windows}
    ids = [w["window_id"] for w in windows if w.get("pid", pid) == pid]
    window = args.window
    if window is None and len(ids) == 1:
        window = ids[0]
    if window is None or window not in ids:
        raise ValueError(f"Run windows and select --window ID for PID {pid}. Available IDs: {ids}")
    target = {"pid": pid, "window_id": window}
    if args.action == "state":
        return call("get_window_state", **target, include_screenshot=False)
    if args.action == "screenshot":
        path = args.file.resolve()
        path.parent.mkdir(parents=True, exist_ok=True)
        return call("get_window_state", **target, screenshot_out_file=str(path),
                    include_accessibility_tree=False, max_image_dimension=0)
    if args.action == "click":
        state = call("get_window_state", **target, include_screenshot=False,
                     tree_format="elements", query=args.name)
        matches = [item for item in state["elements"]
                   if args.name in (item.get("label"), item.get("automation_id"))]
        if len(matches) != 1 or not matches[0].get("element_token"):
            raise ValueError(f"Expected one actionable control named {args.name!r}, found {len(matches)}")
        return call("click", **target, element_token=matches[0]["element_token"])
    if args.action == "type":
        return call("type_text", **target, text=args.text)
    if args.action == "scroll":
        return call("scroll", **target, direction=args.direction, amount=args.amount)
    if len(args.keys) == 1:
        return call("press_key", **target, key=args.keys[0])
    return call("hotkey", **target, keys=args.keys)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--window", type=int, help="window ID from windows (required if ambiguous)")
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("windows")
    commands.add_parser("state")
    commands.add_parser("screenshot").add_argument("file", type=Path)
    commands.add_parser("click").add_argument("name", help="exact control label or automation ID")
    commands.add_parser("type").add_argument("text")
    commands.add_parser("key").add_argument("keys", nargs="+", help="e.g. return or cmd n")
    scroll = commands.add_parser("scroll")
    scroll.add_argument("direction", choices=["up", "down", "left", "right"])
    scroll.add_argument("amount", type=int)
    commands.add_parser("end")
    try:
        print(json.dumps(run(parser.parse_args()), indent=2, ensure_ascii=False))
    except (OSError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
        sys.exit(f"gui_cua: {error}")


if __name__ == "__main__":
    main()
