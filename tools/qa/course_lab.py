"""Run a guarded movement suite on a disposable private agentdesk FleetLab copy.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 900 -- python3 -B -u tools/qa/course_lab.py VERSION

Use --suite to select a course. Precision parkour is the default.
Watch only. Stdout contains per-case JSONL. The original profile is never launched.
"""
import argparse
import fcntl
import json
import math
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
import navigation
import parkour
import speedbridge
from qa_display import private_display

NAME = "mineagent-lab-2"
WORLD = "FleetLab"
SOURCE = Path.home()/".local/share/horizon/instances"/NAME/"saves"/WORLD
CACHE = Path.home()/".cache/horizon-mineagent/tmp"
COURSE = Path(__file__).resolve().with_name("parkour.py")
SUITES = {
    "precision": (COURSE, ("--precision",), parkour.PRECISION),
    "parkour": (COURSE, (), tuple(parkour.CASES)),
    "navigation": (COURSE.with_name("navigation.py"), (), tuple(navigation.CASES)),
    "rescue": (COURSE.with_name("rescue.py"), (), ("fall20", "fall30", "slime", "lava")),
    "speedbridge": (COURSE.with_name("speedbridge.py"), (), tuple(speedbridge.CASES)),
}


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


def launch(game, folder, runtime, *, render_distance=5):
    check(render_distance in (5, 10), "Unexpected lab render distance")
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
             "--name", "CourseQA2", "--render-distance", str(render_distance), "--control-socket", control,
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


def verify_case(suite, row, expected):
    check(isinstance(row, dict) and row.get("case") == expected, f"Expected case {expected}")
    # rescue.py is the only runner whose JSONL omits its guarded instance.
    if suite == "rescue":
        row.setdefault("instance", NAME)
    check(row.get("instance") == NAME and type(row.get("passed")) is bool,
          f"Invalid instance or verdict for {expected}")
    if not row["passed"]:
        return False
    check("error" not in row, f"Conflicting verdict for {expected}")
    if suite == "rescue":
        check(row["entered"] is True and row["minHealth"] > 0 and row["health"] > 0
              and row["clicks"] >= (1 if expected == "slime" else 2), "Missing rescue evidence")
        if expected == "lava":
            check(row["settledHealth"] >= row["health"], "Unstable lava escape")
        else:
            check(row["minHealth"] == row["health"] == 20
                  and (expected == "slime" or row["source"] is True), "Unverified fall rescue")
    else:
        check(row["status"]["state"] == "arrived" and row["lowHealth"] == 20
              and len(row["target"]) == 3 and row["end"] == row["target"], "Missing arrival evidence")
        if suite == "precision":
            check(len(row["landings"]) == (2 if expected.startswith("recover") else 1)
                  and all(p["airborneTicks"] > 0 and p["peakHeight"] > .5
                          and len(p["position"]) == 3 for p in row["landings"])
                  and abs(row["finalLateralError"]) <= .2, "Missing precision landing")
            samples = row["hold"]
            check(len(samples) == 9 and all(
                type(p["tick"]) is int and p["tick"] == samples[0]["tick"] + i
                and p["onGround"] is True and p["health"] == 20 and p["effects"] is False
                and [math.floor(x) for x in p["position"]] == row["target"]
                for i, p in enumerate(samples)), "Missing continuous eight-tick landing hold")
        elif suite == "speedbridge":
            start, end = speedbridge.CASES[expected]
            blocks = sum(abs(a-b) for a, b in zip(start, end))
            check(row["falls"] == 0 and row["expected"] == row["placed"] == blocks
                  and row["blocksPerSecond"] > 0 and row["inventory"] == {"cobblestone": 2},
                  "Missing bridge evidence")
            if expected.startswith("straight_"):
                check(row["angledTicks"] >= row["placed"], "Missing strafe evidence")
        else:
            check(row["visited"], "Missing route")
    return True


def run_suite(proc, runtime, cancelled, suite):
    check(owns_control(proc, NAME) and not cancelled(), "Lost course client")
    # The runner imports its own field.guard with this exact socket namespace.
    script, options, expected = SUITES[suite]
    env = dict(HOME=str(Path.home()), XDG_RUNTIME_DIR=str(runtime), MQ_INSTANCE=NAME,
               PATH="/usr/bin", LANG="C.UTF-8")
    # Use a disk-backed spool so long route records cannot fill a pipe while
    # polling for a signal, and avoid retaining the file after teardown.
    with tempfile.TemporaryFile(dir=CACHE) as spool:
        runner = subprocess.Popen([sys.executable, "-B", "-u", script, *options],
                                  env=env, stdin=subprocess.DEVNULL, stdout=spool)
        try:
            deadline = time.monotonic() + 60*len(expected)
            received = offset = 0
            pending = b""
            failed = False
            while True:
                check(not cancelled() and proc.poll() is None, "Interrupted or lost course client")
                check(time.monotonic() < deadline, f"{suite} timeout")
                done = runner.poll() is not None
                chunk = os.pread(spool.fileno(), 65536, offset)
                offset += len(chunk)
                *lines, pending = (pending + chunk).split(b"\n")
                check(len(pending) <= 2**20, "Oversized evidence row")
                for line in lines:
                    check(received < len(expected), "Unexpected extra course result")
                    row = json.loads(line)
                    passed = verify_case(suite, row, expected[received])
                    print(json.dumps(dict(row, suite=suite), allow_nan=False), flush=True)
                    received += 1
                    failed |= not passed
                if not chunk:
                    if done:
                        break
                    time.sleep(.25)
            if pending or received != len(expected):
                print(f"Missing or truncated {suite} evidence. Remaining {expected[received:]}",
                      file=sys.stderr)
                return 1
            return int(failed or runner.returncode != 0)
        finally:
            stop(runner)


def run(version, cancelled, suite="precision"):
    check(suite in SUITES, "Unknown course")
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
                code = run_suite(proc, runtime, cancelled, suite)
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
    choice = parser.add_mutually_exclusive_group()
    choice.add_argument("--suite", choices=SUITES, default="precision")
    choice.add_argument("--precision", dest="suite", action="store_const", const="precision")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        sys.exit(run(args.version, lambda: interrupted, args.suite))
    except Exception as exc:
        sys.exit(f"Course failed: {exc}")
