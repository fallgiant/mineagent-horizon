"""Repeated FleetLab bridge trials. Destructive only inside the guarded QA arena.

MQ_INSTANCE=mineagent-lab-2 python3 -B bridge_soak.py --repeat 3 straight_e diagonal_sw drain_w split_s
python3 -B bridge_soak.py --summarize /tmp/<lab-2>.jsonl /tmp/<lab-3>.jsonl

Each leg is timed separately. Failed trials are retained in reliability totals,
never folded into throughput medians. Supply tests include recovery timing.
"""
import argparse
import json
from pathlib import Path
from statistics import median
import time

from field import check, cleanup, counts, expect, guard, inventory, player, reset, ticks
from mq import INSTANCE, call
from navigation import fill
from scenarios import X, Y, Z, cmd, give, tp
from speedbridge import trial

DIR = {"e": (1, 0), "w": (-1, 0), "s": (0, 1), "n": (0, -1),
       "se": (1, 1), "nw": (-1, -1), "sw": (-1, 1), "ne": (1, -1)}
CASES = [("straight_" if len(d) == 1 else "diagonal_") + d for d in DIR]
CASES += [kind + "_" + d for kind in ("drain", "split") for d in ("e", "w", "s", "n")]


def summarize(rows):
    groups = {}
    for r in rows:
        for key in {r["case"], r["case"].split("_")[0], "all"}:
            groups.setdefault(key, []).append(r)
    out = {}
    for key, runs in sorted(groups.items()):
        passed = [r for r in runs if r.get("passed")]
        rates = [r["blocksPerSecond"] for r in passed]
        out[key] = dict(runs=len(runs), passed=len(passed), failed=len(runs)-len(passed),
                        falls=sum(r.get("falls", 0) for r in runs),
                        verifiedBlocks=sum(r["placed"] for r in passed),
                        medianBps=round(median(rates), 3) if rates else None,
                        minBps=min(rates, default=None),
                        failures=[r.get("error", "failed") for r in runs if not r.get("passed")])
    return {"type": "bridge_soak_summary", "groups": out}


def launch(target):
    guard()
    result = call("baritone.goto", x=target[0], y=target[1], z=target[2],
                  allowPlace=True, allowBreak=False, allowParkour=False, maxFall=0, scaffoldReserve=2)
    check(result.get("started"), result)


def pressure(log, dx, dz, drain):
    def point(i):
        return [X+(i-8)*dx, Y+2, Z+(i-8)*dz]

    start, target = point(0), point(16)
    fill((-8*dx, 1, -8*dz), (-8*dx, 1, -8*dz), "stone")
    tp(*start)
    ticks()
    check(player()["block_pos"] == start, start)
    # Force a swap from the backpack after consuming the first five.
    cmd("item replace entity @s hotbar.0 with minecraft:cobblestone 5")
    cmd("item replace entity @s inventory.0 with minecraft:cobblestone 13")
    inventory({"cobblestone": 18})
    log.update(start=start, target=target, expected=16, falls=0, lowHealth=20, phases=[])
    t = time.monotonic()

    def observe():
        state = player()
        log["end"] = state["block_pos"]
        log["lowHealth"] = min(log["lowHealth"], state["health"])
        if log["end"][1] < start[1]:
            log["falls"] = 1
        check(not log["falls"] and log["lowHealth"] == 20, "fell or took damage")

    def leg(withdraw):
        launch(target)
        while True:
            status = call("baritone.get_status")
            observe()
            check(time.monotonic()-t < 40, "timed out")
            if status.get("state") != "moving":
                break
            if withdraw and status.get("blocksPlaced", 0) >= 2:
                # Withdraw exactly half the planned supply while the route
                # is active. Leave the rest to exercise the planner reserve.
                guard()
                cmd("clear @s minecraft:cobblestone 8")
                log["withdrawn"] = 8
                withdraw = False
            time.sleep(0.05)
        log["phases"].append(status)
        check(status["blocksBroken"] == 0, "dug")
        return status

    result = leg(drain)
    if drain:
        check(log.get("withdrawn") == 8 and result["state"].startswith("failed:"), result)
        check(result["blocksPlaced"] == 8, "spent more or less than available")
        inventory({"cobblestone": 2})
        # Make sure inertia cannot carry the player past the final support.
        ticks(15)
        observe()
        check(log["end"] == point(8), "did not stop on final support")
        expect([point(8)[0], Y+1, point(8)[2]], "cobblestone")
        expect([point(9)[0], Y+1, point(9)[2]], "air")
        give("cobblestone", 8)
        inventory({"cobblestone": 10})
        result = leg(False)
    elapsed = time.monotonic()-t
    ticks(8)
    observe()
    placed = sum(s["blocksPlaced"] for s in log["phases"])
    log.update(placed=placed, inventory=counts(), seconds=round(elapsed, 3),
               blocksPerSecond=round(placed/elapsed, 3))
    check(result["state"] == "arrived" and log["end"] == target, result)
    check(log["inventory"] == {"cobblestone": 2} and placed == 16, "inventory or placement mismatch")
    for i in range(1, 17):
        x, _, z = point(i)
        expect([x, Y+1, z], "cobblestone")


def run(name, repeat):
    guard()
    kind, d = name.split("_")
    dx, dz = DIR[d]
    log = dict(type="bridge_soak", case=name, instance=INSTANCE, repeat=repeat, passed=False)
    try:
        reset()
        if kind in ("straight", "diagonal"):
            trial(log, (-8*dx, 2, -8*dz), (8*dx, 2, 8*dz))
            log.pop("baselineBps", None)
            log.pop("percentChange", None)
        else:
            pressure(log, dx, dz, kind == "drain")
        log["passed"] = True
    except Exception as exc:
        log.update(error=str(exc))
    finally:
        if "end" in log and "start" in log and log["end"][1] < log["start"][1]:
            log["falls"] = 1
        guard()
        call("agent.stop", reason="bridge soak teardown")
        tp(X+7, Y+2, Z+6)
        ticks()
        fill((-8, 1, -8), (8, 1, 8), "air")
        cleanup()
    return log


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cases", nargs="*")
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument("--summarize", nargs="+", type=Path)
    parser.add_argument("--list", action="store_true")
    args = parser.parse_args()
    if args.list:
        print(*CASES)
        return 0
    rows = []
    if args.summarize:
        for path in args.summarize:
            for line in path.read_text().splitlines():
                if not line.startswith("{") or '"bridge_soak"' not in line:
                    continue
                row = json.loads(line)
                if row.get("type") == "bridge_soak":
                    rows.append(row)
        if not rows:
            parser.error("no bridge soak trials found")
    else:
        if not 1 <= args.repeat <= 100 or set(args.cases)-set(CASES):
            parser.error("use --list for case names and 1..100 repeats")
        for rep in range(1, args.repeat+1):
            for name in args.cases or CASES:
                row = run(name, rep)
                rows.append(row)
                print(json.dumps(row), flush=True)
    print(json.dumps(summarize(rows)), flush=True)
    return int(any(not r["passed"] for r in rows))


if __name__ == "__main__":
    raise SystemExit(main())
