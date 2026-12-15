"""Guarded FleetLab jumps and climbing. Each course has a catch floor."""
import json
import sys

from field import check, cleanup, expect, guard, reset, ticks
from mq import INSTANCE, call
from navigation import fill, prepare_lane, route
from scenarios import X, Y, Z, tp

GAPS = {
    "walk_gap": [(0, 0)],
    "sprint_two": [(0, 1)],
    "sprint_three": [(-1, 1)],
    "double_gap": [(-3, -2), (2, 3)],
    "rise_gap": [(0, 0)],
}


def jump(log, name):
    for a, b in GAPS[name]:
        fill((a, -2, -8), (b, -2, 8), "glass")
        fill((a, -1, -8), (b, -1, 8), "air")
    if name == "rise_gap":
        fill((1, 0, -8), (8, 0, 8), "stone")
    status = route(log, y=int(name == "rise_gap"), allowParkour=True, allowSprint=name != "walk_gap", maxFall=0)
    check(status["lastPlan"]["jumps"] == len(GAPS[name]), "missed a required jump")
    check(all(p[1] >= Y for p in log["visited"]), "touched catch floor")
    for a, b in GAPS[name]:
        for x in range(a, b+1):
            expect((X+x, Y-1, Z), "air")


def ladder(log, sign):
    if sign < 0:
        tp(X+6, Y, Z)
        ticks()
    fill((min(sign, 8*sign), 0, -8), (max(sign, 8*sign), 3, 8), "stone")
    facing = "west" if sign > 0 else "east"
    fill((0, 0, 0), (0, 3, 0), f"ladder[facing={facing}]")
    status = route(log, start=-6*sign, x=5*sign, y=4, maxFall=0)
    check(status["lastPlan"]["climbs"] >= 3, "did not climb ladder")
    for y in range(4):
        expect((X, Y+y, Z), "ladder")


CASES = [*GAPS, "ladder_east", "ladder_west"]

if __name__ == "__main__":
    if sys.argv[1:] == ["--list"]:
        print(" ".join(CASES))
        sys.exit(0)
    failed = False
    for name in sys.argv[1:] or CASES:
        check(name in CASES, name)
        guard()
        log = dict(case=name, instance=INSTANCE)
        try:
            reset()
            prepare_lane()
            if name in GAPS:
                jump(log, name)
            else:
                ladder(log, 1 if name == "ladder_east" else -1)
            log["passed"] = True
        except Exception as exc:
            failed = True
            log.update(passed=False, error=str(exc))
        finally:
            guard()
            call("agent.stop", reason="parkour teardown")
            fill((-1, 0, -1), (1, 4, 1), "air")
            fill((-3, -1, -8), (3, -1, 8), "smooth_stone")
            for a, b in GAPS.get(name, []):
                fill((a, -2, -8), (b, -2, 8), "air")
            cleanup()
        print(json.dumps(log), flush=True)
    sys.exit(int(failed))
