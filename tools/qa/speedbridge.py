"""FleetLab only. Timed survival scaffolding over a two-block-deep catch floor."""
import json
import sys
import time

from field import check, cleanup, counts, expect, guard, player, reset, supply, ticks
from mq import INSTANCE, call
from navigation import fill
from scenarios import X, Y, Z, tp

CASES = {
    "diagonal_se": ((-4, 2, -4), (4, 2, 4)),
    "diagonal_sw": ((4, 2, -4), (-4, 2, 4)),
    "diagonal_nw": ((4, 2, 4), (-4, 2, -4)),
    "diagonal_ne": ((-4, 2, 4), (4, 2, -4)),
    "straight_e": ((-6, 2, 0), (6, 2, 0)),
    "straight_w": ((6, 2, 0), (-6, 2, 0)),
    "straight_s": ((0, 2, -6), (0, 2, 6)),
    "straight_n": ((0, 2, 6), (0, 2, -6)),
    "tower": ((0, 0, 0), (0, 6, 0)),
}


def trial(log, start, end):
    n = sum(abs(a-b) for a, b in zip(start, end))
    supply(cobblestone=n + 2)
    x, y, z = start
    if y:
        fill((x, y-1, z), (x, y-1, z), "stone")
    tp(X+x, Y+y, Z+z)
    ticks()
    start = [X+x, Y+y, Z+z]
    target = [X+end[0], Y+end[1], Z+end[2]]
    check(player()["block_pos"] == start, start)
    log.update(start=start, target=target, expected=n, falls=0, lowHealth=20, route=[])
    guard()
    t = time.monotonic()
    result = call("baritone.goto", x=target[0], y=target[1], z=target[2], allowPlace=True,
                  scaffoldReserve=2, allowBreak=False, allowParkour=False, maxFall=0)
    check(result.get("started"), result)
    while True:
        status = call("baritone.get_status")
        state = player()
        pos = state["block_pos"]
        if not log["route"] or log["route"][-1] != pos:
            log["route"].append(pos)
        log["lowHealth"] = min(log["lowHealth"], state["health"])
        log["falls"] += int(pos[1] < start[1])
        seconds = time.monotonic() - t
        if status.get("state") != "moving" or seconds > 32 or log["falls"]:
            break
        time.sleep(0.05)
    ticks(8)
    final = player()
    placed = status.get("blocksPlaced", 0)
    log.update(status=status, placed=placed, seconds=round(seconds, 3), end=final["block_pos"],
               blocksPerSecond=round(placed/seconds, 3), inventory=counts())
    if log["case"].startswith("straight_"):
        left = log["case"] in ("straight_e", "straight_s")
        used, opposite = (status["bridgeLeftTicks"], status["bridgeRightTicks"])
        if not left:
            used, opposite = opposite, used
        log.update(keys="S+A" if left else "S+D", angledTicks=used,
                   baselineBps=2.353, percentChange=round((placed/seconds/2.353-1)*100, 1))
        check(used >= n and not opposite, "expected 45-degree strafe inputs")
    check(log["falls"] == 0 and min(log["lowHealth"], final["health"]) == 20, "fell or took damage")
    check(status.get("state") == "arrived" and log["end"] == target, "did not arrive")
    check(placed == n and log["inventory"] == {"cobblestone": 2}, "scaffold count or reserve mismatch")
    check(status["blocksBroken"] == 0, "dug")
    if y:
        # Query the integrated server independently of navigation telemetry.
        # The single start block and every other block on this layer are air
        # or stone before the trial, so exact inventory and the ordered path
        # together account for every placement.
        path = status["lastPlan"]["scaffoldPath"]
        check(len(path) == n, "partial bridge")
        for p in path:
            expect(p, "cobblestone")
        if x and z:
            check(all(abs(abs(px-start[0])-abs(pz-start[2])) <= 1 for px, _, pz in path),
                  "took an L-shaped detour")
    else:
        for dy in range(n):
            expect((X, Y+dy, Z), "cobblestone")


if __name__ == "__main__":
    if sys.argv[1:] == ["--list"]:
        print(" ".join(CASES))
        sys.exit(0)
    failed = False
    for name in sys.argv[1:] or CASES:
        case = CASES[name]
        guard()
        log = dict(case=name, instance=INSTANCE)
        try:
            reset()
            trial(log, *case)
            log["passed"] = True
        except Exception as exc:
            failed = True
            log.update(passed=False, error=str(exc))
        finally:
            guard()
            call("agent.stop", reason="scaffold teardown")
            tp(X+7, Y, Z+7)
            ticks()
            fill((-6, 0, -6), (6, 6, 6), "air")
            cleanup()
        print(json.dumps(log), flush=True)
    sys.exit(int(failed))
