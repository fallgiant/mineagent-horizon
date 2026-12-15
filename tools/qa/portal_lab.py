"""Visible, single-case portal crossing on a private disposable FleetLab copy.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 1250 -- python3 -B -u tools/qa/portal_lab.py VERSION --case lake_light

Each invocation creates a fresh copy. Bootstrap starts empty in a prepared
resource field. All other cases have supplied kits. None is a credits trial.
"""
import argparse
import json
import os
from pathlib import Path
import signal
import tempfile
import time

import course_lab as course
import expedition_chain as chain
import field
from field import check
import mq

NAME = course.NAME
OVER = "minecraft:overworld"
NETHER = "minecraft:the_nether"
ROTATIONS = {"bootstrap": 0, "bootstrap_1": 1, "bootstrap_2": 2, "bootstrap_3": 3}
LAKES = {"lake_light": (1, 0), "lake_light_north": (0, -1), "lake_light_west": (-1, 0),
         "lake_light_south": (0, 1)}
CASES = (*LAKES, *ROTATIONS, "transit")


def emit(event, **data):
    print(json.dumps(dict(event=event, **data), allow_nan=False), flush=True)


def identity(proc, expected=None):
    check(course.owns_control(proc, NAME), "Lost owned portal client")
    state = field.guard()
    bridge = mq.call("mineagent.bridge_status", instance=NAME)
    epoch = bridge["epoch"]
    check(isinstance(epoch, str) and epoch and (expected is None or epoch == expected)
          and bridge["instance"] == NAME and bridge["inWorld"] and state["screen"] == "playing",
          "Changed portal session")
    return epoch


def verify_crossing(case, row, cursor):
    # chain.cross checks all six portal cells with server commands, then
    # requires a completed campaign and a live survival player in the Nether
    # before executing its teardown teleport back to the Overworld.
    check(0 < row["ignitionSeconds"] <= row["entrySeconds"] and row["ignitionTicks"] > 0,
          "Missing ignition before entry")
    gate = {tuple(p) for p in row["gate"]}
    check(len(gate) == len(row["gate"]) == 6, "Incomplete aperture")
    x, y, z = map(min, zip(*gate))
    dx = int(any(p[0] != x for p in gate))
    def cell(w, h):
        return x + w*dx, y + h, z + w*(1-dx)
    check(gate == {cell(w, h) for w in range(2) for h in range(3)}, "Invalid aperture geometry")
    frame = {cell(w, h) for w in (-1, 0, 1, 2)
             for h in ((0, 1, 2) if w in (-1, 2) else (-1, 3))}
    check(len(row["frame"]) == 10 and set(map(tuple, row["frame"])) == frame, "Invalid frame")
    if case in ROTATIONS:
        check(row["initial"] == {} and row["quarterTurns"] == ROTATIONS[case],
              "Incorrect bootstrap supplies or rotation")
    elif case in LAKES:
        plan = row["castPlan"]
        check(plan["lightMould"] is True and plan["blocksNeeded"] == 20
              and row["initial"] == dict(water_bucket=1, bucket=3, bread=5, iron_pickaxe=1,
                                          flint_and_steel=1, cobblestone=20), "Unexpected mould or kit")
    phase, _, dimension, position = row["changes"][-1]
    check(phase == "completed" and dimension == NETHER and isinstance(position, list)
          and len(position) == 3 and all(type(coord) is int for coord in position),
          "No completed physical Nether observation")
    entries = row["dimensions"]
    check(len(entries) == 1 and entries[0]["event"] == "dimension"
          and entries[0]["from"] == OVER and entries[0]["to"] == NETHER
          and entries[0]["seq"] > cursor, "Missing fresh Nether entry")
    # Re-read the game log from the exact event, even on long bootstrap runs.
    entry = entries[0]
    batch = mq.ctl("events", "--since", entry["seq"]-1)
    events = batch["events"]
    check(events and events[0] == entry and batch["last"] == entry["seq"]+len(events)-1
          and all(e["seq"] == entry["seq"]+i for i, e in enumerate(events)),
          "Unverified or truncated entry evidence")
    transitions = [e for e in events if e["event"] == "dimension"]
    check(len(transitions) == 2 and transitions[1]["from"] == NETHER
          and transitions[1]["to"] == OVER, "Unverified teardown return")
    row["returnEvent"] = transitions[1]


def crossing(proc, case, row):
    epoch = row["epoch"] = identity(proc)
    field.reset()
    identity(proc, epoch)
    check(mq.call("agent.campaign_status")["active"] is False, "Unexpected active campaign")
    cursor = mq.ctl("events")["last"]
    emit("prepared", instance=NAME, scenario=case, epoch=epoch, cursor=cursor)
    if case in ROTATIONS:
        chain.bootstrap(row, ROTATIONS[case])
    elif case in LAKES:
        chain.lake(row, *LAKES[case], buckets=3, blocks=20)
    else:
        check(case == "transit", "Unexpected portal case")
        chain.transit(row)
    identity(proc, epoch)
    check(mq.call("agent.campaign_status")["active"] is False, "Campaign still active")
    verify_crossing(case, row, cursor)
    field.cleanup()
    identity(proc, epoch)


def run(version, case, row):
    check(case in CASES, "Unknown portal scenario")
    course.private_display()
    folder = course.build(version)
    check((course.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = course.CACHE
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe portal workspace")
    with tempfile.TemporaryDirectory(dir=cache, prefix="portal-") as home, \
            tempfile.TemporaryDirectory(dir="/tmp", prefix="portal-") as tmp:
        game, runtime = Path(home), Path(tmp)
        course.copy_world(game)
        previous = mq.RUN, mq.INSTANCE, field.INSTANCE
        mq.RUN, mq.INSTANCE, field.INSTANCE = runtime/"horizon-mineagent", NAME, NAME
        try:
            mq.RUN.mkdir(mode=0o700)
            proc = course.launch(game, folder, runtime)
            try:
                course.wait_course(proc, lambda: False)
                crossing(proc, case, row)
            finally:
                course.shutdown(proc, NAME)
                row["exitCode"] = proc.returncode
            check(proc.returncode == 0, "Portal client failed to exit cleanly")
        finally:
            mq.RUN, mq.INSTANCE, field.INSTANCE = previous


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=CASES, default="lake_light")
    args = parser.parse_args()
    started = time.monotonic()
    row = dict(instance=NAME, scenario=args.case, version=args.version, fixture=True, ok=False)
    try:
        run(args.version, args.case, row)
        row["ok"] = True
    except (Exception, KeyboardInterrupt) as exc:
        row["error"] = f"{type(exc).__name__}: {exc}"
    emit("result", **row, seconds=round(time.monotonic()-started, 3))
    return int(not row["ok"])


if __name__ == "__main__":
    os.umask(0o077)
    def interrupt(signum, frame):
        for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            signal.signal(sig, signal.SIG_IGN)
        raise KeyboardInterrupt(signal.Signals(signum).name)
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, interrupt)
    raise SystemExit(main())
