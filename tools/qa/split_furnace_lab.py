"""Compare private single and split iron smelts on one disposable visible FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 360 -- python3 -B -u tools/qa/split_furnace_lab.py VERSION

Require exit 0 and a passing verdict after shutdown. This supplied comparison
measures job start through cleanup, and cannot count toward a survival streak.
"""
import argparse
import json
import os
from pathlib import Path
import signal
import sys
import tempfile
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
from field import check
import field_lab
from field_lab import NAME, lab
import mq

START = dict(stone_pickaxe=1, furnace=2, birch_planks=8, raw_iron=8)
FINISH = dict(stone_pickaxe=1, furnace=2, birch_planks=2, iron_ingot=8)


def emit(event, **values):
    print(json.dumps(dict(event=event, supplied=True, creditsEligible=False, **values)), flush=True)


def arguments(split):
    return dict(input="minecraft:raw_iron", output="minecraft:iron_ingot", count=8,
                fuel="minecraft:birch_planks", privateFurnace=True, cleanupAfter=True,
                fastStart=True, freshWorld=True, splitFurnace=split)


def stations():
    x, y, z = field.X, field.Y, field.Z
    blocks = mq.ctl("blocks", x-6, y, z-6, x+6, y+4, z+6)["blocks"]
    check(all(b[3].split("[")[0] == "minecraft:furnace" for b in blocks), blocks)
    positions = sorted(tuple(b[:3]) for b in blocks)
    check(len(set(positions)) == len(positions), "Duplicate furnace position")
    return positions


def burning(positions, split):
    # One server command checks both lit states at the same instant. Inventory
    # and block checks after this command are read-only throughout the job.
    n = 2 if split else 1
    check(len(positions) <= n, ("Excess furnaces", positions))
    if len(positions) < n:
        return None
    command = "execute" + "".join(f" if block {field.xyz(p)} furnace[lit=true]" for p in positions)
    reply = field.cmd(command)
    if reply.get("chat", [])[-1:] != ["Test passed"]:
        return None
    for pos in positions:
        field.server_items("raw_iron", 8 // n, f"block {field.xyz(pos)}", "container.0")
    field.server_items("furnace", 2-n)
    return dict(positions=positions, lit=reply["chat"][-1], inputEach=8 // n, carried=2-n)


def trial(proc, epoch, cancelled, split):
    def guard():
        check(not cancelled() and lab.owns_control(proc, NAME), "Interrupted or lost client")
        state = field.guard()
        check(mq.call("mineagent.bridge_status")["epoch"] == epoch
              and state["gamemode"] == "survival", "Changed bridge or game mode")
        return state

    check(not cancelled(), "Interrupted")
    field_lab.session(proc, epoch)
    field.reset()
    field.supply(**START)
    check(not stations(), "Expected empty arena")
    for item, count in START.items():
        field.server_items(item, count)
    field.server_items("iron_ingot", 0)
    args = arguments(split)
    emit("start", arguments=args, inventory=START)
    tick = guard()["ticks"]
    start = time.monotonic()
    jid = field.start({}, field.SMELT, args)
    proof = None
    while time.monotonic() - start < 130:
        guard()
        job = mq.call("agent.job_get", id=jid)
        check(job["id"] == jid and job["tool"] == field.SMELT, job)
        if job["state"] == "completed":
            break
        check(job["state"] in ("queued", "running"), job)
        if proof is None:
            proof = burning(stations(), split)
            if proof:
                emit("burning", job=jid, split=split, **proof)
        time.sleep(.25)
    else:
        raise RuntimeError(("Smelt timed out", jid, proof))
    end = mq.ctl("state")
    elapsed = time.monotonic() - start
    check(end["screen"] == "playing" and proof is not None, ("Missing closure or burn evidence", job))
    result = job["result"]
    check(result.get("splitFurnace", False) is split and not result.get("failure")
          and result["requestedOutput"] == result["collectedOutput"] == 8
          and (not split or result.get("cleanupComplete") is True), job)
    if split:
        check(sorted(tuple(p) for p in result["positions"]) == proof["positions"],
              ("Claimed furnace positions differ from burning sites", result, proof))
    field_lab.session(proc, epoch)
    log = {}
    field.verify(log, FINISH)
    field.server_items("raw_iron", 0)
    for pos in proof["positions"]:
        field.expect(pos, "air")
    reply = field.cmd("execute unless entity @e[type=minecraft:item,distance=..12]")
    check(reply.get("chat", [])[-1:] == ["Test passed"], ("Uncollected drops", reply))
    guard()
    return dict(job=jid, split=split, seconds=elapsed, ticks=end["ticks"]-tick,
                fuelConsumed=START["birch_planks"]-log["inventory"]["birch_planks"],
                inventory=log["inventory"], burn=proof, result=result)


def compare(single, split):
    check(single["job"] != split["job"] and single["split"] is False and split["split"] is True,
          "Expected two independent smelts")
    check(0 < split["ticks"] < single["ticks"] and 0 < split["seconds"] < single["seconds"],
          "Split was not faster in both elapsed time and client ticks")
    return dict(secondsSaved=single["seconds"]-split["seconds"], ticksSaved=single["ticks"]-split["ticks"],
                speedup=single["seconds"]/split["seconds"])


def run(version, cancelled):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="smelt-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="smelt-", dir="/tmp") as tmp:
        game, runtime = Path(home), Path(tmp)
        lab.copy_world(game)
        previous = mq.RUN
        try:
            mq.RUN = runtime/"horizon-mineagent"
            mq.RUN.mkdir(mode=0o700)
            check(not cancelled(), "Interrupted")
            proc = lab.launch(game, folder, runtime)
            try:
                lab.wait_course(proc, cancelled)
                epoch = field_lab.session(proc)
                rows = []
                for split in (False, True):
                    row = trial(proc, epoch, cancelled, split)
                    emit("trial", **row)
                    rows.append(row)
                field_lab.session(proc, epoch)
                mq.call("agent.stop", reason="split furnace comparison complete")
                comparison = compare(*rows)
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(passed=True, instance=NAME, epoch=epoch, version=version, **comparison)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        emit("verdict", **run(parser.parse_args().version, lambda: interrupted))
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
