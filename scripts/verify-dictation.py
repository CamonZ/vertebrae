#!/usr/bin/env python3
"""Dictates recorded speech into the chat window of every provider.

    PARAKEET_MODEL_DIR=<folder> scripts/verify-dictation.py

The recordings go through production audio processing, the real speech model,
the session service and the composer, in a process without a network. No
microphone and no provider is used. Needs a Mac, Forge and `bun install` in
crates/gui. A missing or different model file is an error, never a pass.
"""

import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / "crates/sacrum-realtime/src/parakeet_model/release.rs"
SPEECH = ROOT / "crates/dictation/tests/speech"
OFFLINE = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)(deny network*)"]
CHECKS = 9


def pinned_files():
    """The name, size and checksum of each file that the app installs."""
    pattern = r'name: "([^"]+)",\s*size: ([\d_]+),\s*sha256: "([0-9a-f]{64})"'
    files = re.findall(pattern, RELEASE.read_text(encoding="utf-8"))
    if len(files) != 4:
        sys.exit(f"expected four model files in {RELEASE}, found {len(files)}")
    return [(name, int(size.replace("_", "")), digest) for name, size, digest in files]


def check_model(folder):
    for name, size, digest in pinned_files():
        path = folder / name
        if not path.is_file():
            sys.exit(f"missing model file: {path}")
        with path.open("rb") as file:
            actual = hashlib.file_digest(file, "sha256").hexdigest()
        if path.stat().st_size != size or actual != digest:
            sys.exit(f"not the pinned model file: {path}")
        print(f"{name}: sha256 {digest}")


def check_offline():
    """The sandbox must really refuse connections, or the run proves nothing."""
    probe = "import socket; socket.create_connection(('127.0.0.1', 9), 1)"
    result = subprocess.run([*OFFLINE, sys.executable, "-c", probe], capture_output=True, text=True)
    if "PermissionError" not in result.stderr:
        sys.exit(f"the network is not blocked: {result.stderr}")
    print("network: blocked for the dictation process")


def main():
    if sys.platform != "darwin":
        sys.exit("Dictation runs on macOS only.")
    if not (folder := os.environ.get("PARAKEET_MODEL_DIR")):
        sys.exit("Set PARAKEET_MODEL_DIR, see docs/testing.md.")
    # Keeps this output in order with that of the programs it runs.
    sys.stdout.reconfigure(line_buffering=True)
    model = Path(folder).resolve()
    check_model(model)
    check_offline()

    driver = os.environ.get("VTB_RUST_DRIVER", "forge")
    subprocess.run([driver, "build", "--locked", "-p", "vertebrae-dictation", "--features",
                    "test-support", "--example", "replay"], cwd=ROOT, check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    setup = {
        "command": [*OFFLINE, str(ROOT / target / "debug/examples/replay"), str(model)],
        "recordings": {name: str(SPEECH / f"{name}.wav") for name in ("english", "spanish", "silence")},
    }
    with tempfile.TemporaryDirectory() as folder:
        report = Path(folder, "report.json")
        result = subprocess.run(
            ["bun", "run", "--bun", "test", "src/dictation/replay.test.tsx", "--reporter=verbose",
             "--reporter=json", f"--outputFile.json={report}"],
            cwd=ROOT / "crates/gui", env={**os.environ, "VTB_DICTATION_REPLAY": json.dumps(setup)})
        if result.returncode != 0:
            sys.exit(result.returncode)
        passed = json.loads(report.read_text(encoding="utf-8"))["numPassedTests"]
    if passed != CHECKS:
        sys.exit(f"{passed} of {CHECKS} checks ran")
    print(f"real model: {passed} checks passed")


if __name__ == "__main__":
    main()
