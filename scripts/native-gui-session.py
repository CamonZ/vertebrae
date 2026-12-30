"""Run macOS Tauri dev under a transient launchd job, outside the agent's TCC chain."""

import json
import os
from pathlib import Path
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import uuid


def serve(endpoint):
    # The parent owns the session. A closed socket also handles abrupt exits.
    with socket.socket(socket.AF_UNIX) as channel:
        channel.connect(endpoint)
        request = json.loads(channel.makefile("rb").readline())
        with subprocess.Popen(
            request["argv"], cwd=request["cwd"], env=request["env"],
            stdout=channel, stderr=channel,
        ) as child:
            while child.poll() is None:
                if select.select([channel], [], [], 0.2)[0]:
                    child.terminate()
                    try:
                        child.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        child.kill()
                    return
            Path(endpoint).with_name("result").write_text(str(child.returncode))
            # Descendants may still hold copies of stdout.
            channel.shutdown(socket.SHUT_WR)


def launch(argv):
    # Keep secrets out of launchctl arguments, launchd's environment and disk.
    label = "com.vertebrae.dev." + uuid.uuid4().hex
    with tempfile.TemporaryDirectory(dir="/tmp") as temp, socket.socket(socket.AF_UNIX) as server:
        endpoint = temp + "/control"
        server.bind(endpoint)
        server.listen(1)
        server.settimeout(15)
        # Start from local storage even when the checkout is on an external disk.
        helper = shutil.copyfile(__file__, temp + "/session.py")
        subprocess.run([
            "/bin/launchctl", "submit", "-l", label, "--",
            sys.executable, "-I", helper, "--serve", endpoint,
        ], check=True)
        try:
            channel, _ = server.accept()
            with channel:
                request = dict(argv=argv, cwd=os.getcwd(), env=dict(os.environ))
                channel.sendall(json.dumps(request).encode() + b"\n")
                while chunk := channel.recv(65536):
                    sys.stdout.buffer.write(chunk)
                    sys.stdout.buffer.flush()
            result = Path(temp, "result")
            if not result.exists():
                raise SystemExit("Native GUI job exited before reporting its status")
            return int(result.read_text())
        finally:
            subprocess.run(["/bin/launchctl", "remove", label], check=False)


if __name__ == "__main__":
    if sys.argv[1] == "--serve":
        serve(sys.argv[2])
    else:
        signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
        sys.exit(launch(sys.argv[1:]))
