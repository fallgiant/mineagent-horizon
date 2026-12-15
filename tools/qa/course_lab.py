"""Run parkour.py --precision on a disposable private agentdesk FleetLab copy.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 480 -- python3 -B -u tools/qa/course_lab.py VERSION

Watch only. Stdout contains parkour JSONL. The original profile is never launched.
"""
import argparse
import fcntl
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import credits
from credits_lab import owns_control, shutdown
from duel import RESOURCES, build, stop
from field import check
import mq
from qa_display import private_display

NAME = "mineagent-lab-2"
WORLD = "FleetLab"
SOURCE = Path.home()/".local/share/horizon/instances"/NAME/"saves"/WORLD
CACHE = Path.home()/".cache/horizon-mineagent/tmp"
COURSE = Path(__file__).resolve().with_name("parkour.py")


def copy_world(game):
    check(SOURCE.resolve() == SOURCE and SOURCE.is_dir(), "Invalid FleetLab source")
    lock = SOURCE/"session.lock"
    check(lock.is_file() and not lock.is_symlink(), "Missing FleetLab lock")
    with lock.open("rb") as source:
        # Cover both flock and POSIX record locks without writing the source.
        fcntl.flock(source, fcntl.LOCK_SH | fcntl.LOCK_NB)
        fcntl.lockf(source, fcntl.LOCK_SH | fcntl.LOCK_NB)
        target = game/"saves"/WORLD
        for entry in SOURCE.rglob("*"):
            check(not entry.is_symlink() and (entry.is_dir() or entry.is_file()),
                  "Unexpected link or special file in FleetLab")
        shutil.copytree(SOURCE, target, symlinks=True, ignore=shutil.ignore_patterns("session.lock"))
        check(not any(p.is_symlink() for p in target.rglob("*")), "Redirected FleetLab copy")
    data = credits.read_dat(target/"level.dat")["Data"]
    check(data["LevelName"] == WORLD and data["Version"]["Name"] == "26.3"
          and data["allowCommands"] == 1, "Expected command-enabled 26.3 FleetLab")


def launch(game, folder, runtime):
    control = mq.RUN/f"{NAME}.control.sock"
    check(mq.RUN == runtime/"horizon-mineagent" and not any(mq.RUN.iterdir())
          and len(os.fsencode(control)) < 108, "Expected fresh local control directory")
    env = dict(HOME=str(game), INST_DIR=str(game), HORIZON_HOME=str(game),
               XDG_RUNTIME_DIR=str(runtime), MINEAGENT_INSTANCE=NAME, TMPDIR=str(game),
               LD_LIBRARY_PATH=str(folder), PATH="/usr/bin", LANG="C.UTF-8", **private_display())
    with (game/"client.log").open("x") as log:
        return subprocess.Popen(
            [folder/"horizon-client", "--developer-single-player", "--no-pause",
             "--width", "854", "--height", "480", "--game-dir", game, "--resources", RESOURCES,
             "--name", "CourseQA2", "--render-distance", "5", "--control-socket", control,
             "--quickPlaySingleplayer", WORLD],
            cwd=game, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)


def wait_course(proc, cancelled):
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        check(not cancelled(), "Course interrupted")
        check(proc.poll() is None, "Course client exited during startup")
        if owns_control(proc, NAME):
            state = mq.ctl("state", instance=NAME, timeout=3)
            if isinstance(state, dict) and state.get("screen") == "playing":
                check(state.get("world") == WORLD and state.get("dimension") == credits.OVERWORLD,
                      "Wrong world or dimension")
                try:
                    bridge = mq.call("mineagent.bridge_status", instance=NAME, timeout=3)
                except (OSError, ValueError):
                    bridge = {}
                if bridge.get("inWorld"):
                    check(bridge.get("instance") == NAME, "Unexpected bridge")
                    return
        time.sleep(.25)
    raise RuntimeError("Timed out opening copied FleetLab")


def precision(proc, runtime, cancelled):
    check(owns_control(proc, NAME) and not cancelled(), "Lost course client")
    # The unmodified runner imports its own field.guard with this exact socket
    # namespace and lab identity. Neither game config nor global sockets change.
    env = dict(HOME=str(Path.home()), XDG_RUNTIME_DIR=str(runtime), MQ_INSTANCE=NAME,
               PATH="/usr/bin", LANG="C.UTF-8")
    runner = subprocess.Popen([sys.executable, "-B", "-u", COURSE, "--precision"],
                              env=env, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 240
        while runner.poll() is None:
            check(not cancelled() and proc.poll() is None, "Interrupted or lost course client")
            check(time.monotonic() < deadline, "Precision trial timeout")
            time.sleep(.25)
        return runner.returncode
    finally:
        stop(runner)


def run(version, cancelled):
    private_display()
    folder = build(version)
    check((RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    CACHE.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(CACHE.resolve() == CACHE and CACHE.stat().st_uid == os.getuid()
          and not CACHE.stat().st_mode & 0o022, "Unsafe course workspace")
    # Only short Unix socket names live under /tmp. The world stays on disk.
    with tempfile.TemporaryDirectory(prefix="course-", dir=CACHE) as home, \
            tempfile.TemporaryDirectory(prefix="course-", dir="/tmp") as tmp:
        game, runtime = Path(home), Path(tmp)
        copy_world(game)
        check(not cancelled(), "Course interrupted")
        previous = mq.RUN
        mq.RUN = runtime/"horizon-mineagent"
        try:
            mq.RUN.mkdir(mode=0o700)
            print(f"Launching disposable {NAME} {version}", file=sys.stderr, flush=True)
            proc = launch(game, folder, runtime)
            try:
                wait_course(proc, cancelled)
                code = precision(proc, runtime, cancelled)
            finally:
                shutdown(proc, NAME)
                print(f"Course client exited {proc.returncode}", file=sys.stderr, flush=True)
            check(proc.returncode == 0 and not cancelled(), "Course shutdown failed or interrupted")
            return code
        except Exception:
            if (game/"client.log").is_file():
                with (game/"client.log").open("rb") as log:
                    log.seek(max(0, os.fstat(log.fileno()).st_size - 1500))
                    print(log.read().decode(errors="replace"), file=sys.stderr)
            raise
        finally:
            mq.RUN = previous


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        sys.exit(run(args.version, lambda: interrupted))
    except Exception as exc:
        sys.exit(f"Course failed: {exc}")
