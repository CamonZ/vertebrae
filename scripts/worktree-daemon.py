import fcntl
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

CHECKOUT = Path(__file__).resolve().parents[1]
# A busy daemon settles its runs and chats for up to 15 seconds each.
STOP_SECONDS = 60


def claim_lease(lock):
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return False
    return True


def supervise(directory, lease):
    # Name the directory as an argument. The daemon's own children inherit its
    # environment, and may launch another checkout.
    environment = {**os.environ, "VTB_WORKTREE_ROOT": str(CHECKOUT)}
    environment.pop("VTB_WORKTREE_DAEMON_DIR", None)
    # A CLI can start this daemon before either GUI launcher runs. Never
    # attach that first process to an inherited host or sibling Codex server.
    host_checkout = environment.pop("VTB_HOST_LOGINS_CHECKOUT", None)
    if sys.platform == "darwin" and (host_checkout != str(CHECKOUT) or not environment.get("CODEX_HOME")):
        key = hashlib.sha256(os.fsencode(CHECKOUT)).hexdigest()[:16]
        codex_home = Path(f"/tmp/vtb-codex-{key}")
        codex_home.mkdir(mode=0o700, exist_ok=True)
        environment["CODEX_HOME"] = str(codex_home)
    with subprocess.Popen(
        [directory / "vtb-daemon-dev", "--data-dir", directory],
        pass_fds=(lease,),
        cwd=directory,
        env=environment,
    ) as daemon:
        (directory / "pid").write_text(str(daemon.pid))

        while daemon.poll() is None:
            if (directory / "stop").exists():
                daemon.terminate()
                daemon.wait()
                break
            time.sleep(0.2)

    # Processes the daemon started inherit the lease and can outlive it.
    fcntl.flock(lease, fcntl.LOCK_UN)


def start(directory, binary, lease):
    (directory / "pid").unlink(missing_ok=True)
    (directory / "stop").unlink(missing_ok=True)

    staged = directory / "next"
    shutil.copy2(binary, staged)
    staged.replace(directory / "vtb-daemon-dev")

    with (directory / "daemon.log").open("ab") as log:
        supervisor = subprocess.Popen(
            [sys.executable, __file__, directory, "supervise", str(lease)],
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=subprocess.STDOUT,
            pass_fds=(lease,),
            start_new_session=True,
        )

    for _ in range(50):
        if supervisor.poll() is not None:
            break
        if (directory / "pid").exists():
            time.sleep(0.2)
            if supervisor.poll() is None:
                return
            break
        time.sleep(0.1)
    sys.exit(f"Daemon startup failed. Check {directory / 'daemon.log'}")


def stop(directory, lease):
    (directory / "stop").touch()
    for _ in range(STOP_SECONDS * 10):
        if claim_lease(lease):
            return
        time.sleep(0.1)
    sys.exit("Daemon is still stopping.")


def control(directory, action, args):
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (directory / "control").open("a") as guard, (directory / "lease").open("a") as lease:
        fcntl.flock(guard, fcntl.LOCK_EX)
        available = claim_lease(lease)

        if action == "status":
            print(0 if available else int((directory / "pid").read_text()))
        elif action == "ensure":
            if available:
                start(directory, Path(args[0]), lease.fileno())
            elif (directory / "stop").exists():
                sys.exit("Worktree daemon is still stopping.")
        elif action == "restart":
            if not available:
                stop(directory, lease)
            start(directory, Path(args[0]), lease.fileno())
        elif action == "stop":
            if not available:
                stop(directory, lease)
        else:
            sys.exit("Expected ensure, restart, status or stop")


if __name__ == "__main__":
    home, command, *arguments = sys.argv[1:]
    # The daemon runs inside this directory, where a relative path would differ.
    home = Path(home).absolute()
    if command == "supervise":
        supervise(home, int(arguments[0]))
    else:
        control(home, command, arguments)
