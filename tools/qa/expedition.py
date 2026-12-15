"""Local FleetLab tests for search, exploration and crop work.
MQ_INSTANCE=mineagent-lab-2 python3 -B expedition.py [locate explore wheat ...]
"""
import json
import re
from contextlib import contextmanager
import sys
import time

from field import check, cleanup, counts, expect, guard, player, reset, supply, ticks
from mq import INSTANCE, call, ctl
from scenarios import X, Y, Z, cmd, tp

SITE = (X+3, Y, Z)
CROPS = {
    "wheat": ("wheat_seeds", "farmland[moisture=7]", 7),
    "carrots": ("carrot", "farmland[moisture=7]", 7),
    "potatoes": ("potato", "farmland[moisture=7]", 7),
    "beetroots": ("beetroot_seeds", "farmland[moisture=7]", 3),
    "nether_wart": ("nether_wart", "soul_sand", 3),
}


def put(p, state):
    cmd(f"setblock {p[0]} {p[1]} {p[2]} minecraft:{state}")


def drive(log, tool, **args):
    guard()
    ticks()
    start = call("baritone." + tool, timeoutSeconds=30, **args)
    check(start.get("started"), start)
    deadline = time.monotonic() + 35
    while time.monotonic() < deadline:
        status = call("baritone.get_status")
        result = status.get("expedition")
        check(result and result.get("tool") == "baritone." + tool, status)
        log["result"] = result
        if tool == "farm":
            sample = [result["phase"], result.get("harvestClicks"), result.get("harvestHoldTicks"), result.get("lostAim")]
            history = log.setdefault("phases", [])
            if not history or history[-1] != sample:
                history.append(sample)
        if result["finished"]:
            ticks(5)
            p = player()
            log["end"] = p["block_pos"]
            log["position"] = p["position"]
            log["counts"] = counts()
            check(p["health"] == 20, p)
            return result
        time.sleep(0.25)
    raise RuntimeError("no terminal expedition result")


def random_tick_speed():
    reply = cmd("gamerule minecraft:random_tick_speed")
    text = reply.get("chat", [""])[-1]
    values = re.findall(r"\d+", text)
    check("random_tick_speed" in text and len(values) == 1, ("game rule query", reply))
    return int(values[0])


@contextmanager
def fixed_crop_ages(log):
    # Preserve exact age checks for both the young neighbour and replanted
    # crop. Natural growth between the receipt and the check is otherwise
    # indistinguishable from damage to the fixture.
    guard()
    original = random_tick_speed()
    log["originalRandomTickSpeed"] = original
    try:
        if original:
            cmd("gamerule minecraft:random_tick_speed 0")
        check(random_tick_speed() == 0, "could not suspend crop growth")
        yield
    finally:
        guard()
        if original:
            cmd(f"gamerule minecraft:random_tick_speed {original}")
        check(random_tick_speed() == original, "failed to restore random tick speed")
        log["randomTickSpeedRestored"] = True


def test(log, case):
    reset()
    if case == "locate":
        put(SITE, "diamond_block")
        put((X+7,Y,Z), "diamond_block")
        put((X+1,Y,Z+1), "diamond_ore")
        result = drive(log,"goto_block",block="minecraft:diamond_block",radius=8,verticalRadius=3)
        check(result["completed"] and result["target"] == list(SITE), result)
        check(sum(abs(x-y) for x,y in zip(SITE,log["end"])) <= 2, log["end"])
        for p in [SITE,(X+7,Y,Z)]:
            expect(p,"diamond_block")
        expect((X+1,Y,Z+1),"diamond_ore")
        return
    if case == "missing":
        result = drive(log,"goto_block",block="emerald_block",radius=6,verticalRadius=2)
        check(not result["completed"] and result["reason"] == "block_not_found", result)
        check(log["end"] == [X,Y,Z], log["end"])
        return
    if case == "explore":
        result = drive(log,"explore",waypoints=4,spacing=4)
        expected = [[X+4,Y,Z],[X+4,Y,Z+4],[X,Y,Z+4],[X-4,Y,Z+4]]
        check(result["completed"] and result["visited"] == 4, result)
        check(result["sites"][::-1] == expected, result)
        return
    with fixed_crop_ages(log):
        farm(log, case)


def farm(log, case):
    species = "wheat" if case in ("immature","seedless","harvest_only") else case.removeprefix("turn_")
    seed, soil, age = CROPS[species]
    if case != "seedless":
        supply(**{seed:3})
    if species != "nether_wart":
        put((X+4,Y-2,Z),"stone")
        put((X+4,Y-1,Z),"water")
    for z, stage in [(Z,age if case!="immature" else 1),(Z+1,1)]:
        put((X+3,Y-1,z),soil)
        put((X+3,Y,z),f"{species}[age={stage}]")
    if case.startswith("turn_"):
        # Approach across a seedling with the view initially pointed away
        # from both crops. The seedling and its support must stay intact.
        tp(X+3, Y, Z+4)
        ticks()
        call("player.look", yaw=0, pitch=-80)
        ticks()
        log["turnStart"] = player()["block_pos"]
        check(log["turnStart"] == [X+3, Y, Z+4], log["turnStart"])
    ticks()
    expect(SITE, f"{species}[age={age if case!='immature' else 1}]")
    result = drive(log,"farm",radius=6,verticalRadius=2,maxCrops=1,replant=case!="harvest_only")
    log["afterStates"] = [ctl("block", X+3, Y, z).get("state") for z in (Z, Z+1)]
    expect((X+3,Y,Z+1), f"{species}[age=1]")
    if case in ("immature","seedless"):
        reason = "missing_seeds" if case=="seedless" else "no_mature_crops"
        check(result["reason"] == reason and result["harvested"] == 0, result)
        expect(SITE, f"{species}[age={age if case=='seedless' else 1}]")
    else:
        check(result["completed"] and result["harvested"] == 1, result)
        check(result["replanted"] == int(case!="harvest_only"), result)
        check(1 <= result["harvestClicks"] <= 3 and result["harvestHoldTicks"] <= 6, result)
        expected = "air" if case=="harvest_only" else f"{species}[age=0]"
        check(result["serverState"].removeprefix("minecraft:") == expected, result)
        expect(SITE, expected)
        for z in (Z, Z+1):
            expect((X+3, Y-1, z), soil.split("[")[0])


TURN_CASES = ("turn_carrots", "turn_potatoes", "turn_beetroots")
NAMES = ["locate","missing","explore","immature","seedless","harvest_only",*CROPS,*TURN_CASES]

if __name__ == "__main__":
    if sys.argv[1:] == ["--list"]:
        print(*NAMES)
        sys.exit(0)
    failed=False
    for name in sys.argv[1:] or NAMES:
        check(name in NAMES, name)
        guard()
        log=dict(case=name,instance=INSTANCE)
        try:
            test(log,name)
            log["passed"]=True
        except Exception as exc:
            failed=True
            log.update(passed=False,error=str(exc))
        finally:
            cleanup()
            if name in ("immature","seedless","harvest_only",*CROPS,*TURN_CASES):
                put((X+4,Y-1,Z),"smooth_stone")
                put((X+4,Y-2,Z),"air")
        print(json.dumps(log),flush=True)
    sys.exit(int(failed))
