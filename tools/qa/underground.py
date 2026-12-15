"""Local FleetLab missions starting directly above a natural mining drop.

MQ_INSTANCE=mineagent-lab-2 python3 -B underground.py --list
Each case replaces the guarded field arena. Only tools are supplied.
"""
import time

import field
from field import X, Y, Z, call, check, cmd, counts, ctl, expect, guard, player, server_items, supply, ticks
from navigation import fill
from scenarios import tp

TARGET = (X, Y+2, Z)
CAP = (X, Y+3, Z)
BASE = (X, Y+1, Z)


def read_source():
    state = ctl("block", *TARGET)["state"]
    return state.split("[", 1)[0].removeprefix("minecraft:")


def gather(log):
    shape, item = log["scenario"].split("_")
    block, drop, tool = (("stone", "cobblestone", "wooden_pickaxe") if item == "stone"
                         else ("oak_log", "oak_log", "wooden_axe"))
    covered = shape != "underfoot"
    start = [X, Y+3+int(covered), Z]
    guard()
    # Raise the fixture inside the glass arena. Two intact layers below
    # the source keep the item off the catch floor and out of open air.
    tp(X+7, Y, Z)
    ticks()
    try:
        fill((-5, 0, -5), (5, 1, 5), "smooth_stone")
        if shape == "buried":
            fill((-4, 2, -4), (4, 3, 4), "dirt")
        elif covered:
            fill((0, 3, 0), (0, 3, 0), "dirt")
        else:
            fill((-4, 2, -4), (4, 2, 4), "dirt")
        fill((0, 2, 0), (0, 2, 0), block)
        tools = {tool: 1}
        if shape == "buried":
            tools["wooden_shovel"] = 1
        supply(**tools)
        tp(*start)
        ticks(8)
        p = player()
        log.update(start=p["block_pos"], target=TARGET, initial=counts(), drop=drop, route=[], lowHealth=p["health"])
        check(log["start"] == start and p["health"] == 20, p)
        check(all(abs(a-b) < 0.02 for a, b in zip(p["position"], (X+0.5, start[1], Z+0.5))), p)
        expect(TARGET, block)
        expect(BASE, "smooth_stone")
        if covered:
            expect(CAP, "dirt")
        check(read_source() == block and log["initial"] == tools, log)
        server_items(drop, 0)
        args = dict(goal="resource", item=drop, count=1, pinnedGather=True, allowBreak=True)
        plan = call("agent.progression", **args)
        log["next"] = plan.get("next", {})
        check(log["next"].get("observedAt") == list(TARGET) and log["next"].get("tool") == "baritone.mine", plan)
        guard()
        result = call("agent.mission", **args, allowPlace=False, seconds=35, maxSteps=1)
        check(result.get("active") and result.get("origin") == start, result)
        deadline = time.monotonic()+39
        while time.monotonic() < deadline:
            p = player()
            pos = p["block_pos"]
            log["lowHealth"] = min(log["lowHealth"], p["health"])
            if not log["route"] or log["route"][-1] != pos:
                log["route"].append(pos)
            # Observe the player off the starting column while the source
            # still exists. A fall straight through the floor cannot pass.
            if (pos[0], pos[2]) != (X, Z) and read_source() == block:
                log["stanceBeforeBreak"] = pos
            result = call("agent.mission_status")
            if result.get("active") is False:
                break
            time.sleep(0.05)
        ticks(6)
        log.update(result=result, final=counts(), end=player()["block_pos"], after=read_source())
        check(result.get("phase") == "completed" and result.get("complete") and result.get("steps") == 1, result)
        check("stanceBeforeBreak" in log, "no side stance witnessed before breaking source")
        check(log["lowHealth"] == 20 and all(q[1] >= TARGET[1] for q in log["route"]), "unsafe descent")
        check(log["final"].get(drop) == 1 and log["after"] == "air", "did not collect the mined drop")
        server_items(drop, 1)
        expect(TARGET, "air")
        expect(BASE, "smooth_stone")
        if covered:
            expect(CAP, "dirt")
    finally:
        guard()
        call("agent.stop", reason="underground teardown")
        tp(X+7, Y, Z)
        ticks()
        fill((-5, 0, -5), (5, 3, 5), "air")


if __name__ == "__main__":
    field.CASES = {shape+"_"+kind: gather for shape in ("underfoot", "covered", "buried") for kind in ("stone", "log")}
    raise SystemExit(field.main())
