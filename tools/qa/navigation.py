"""Native FleetLab route regressions. Run via MQ_INSTANCE=mineagent-qa python3 -B navigation.py.
Arena and inventory are replaced for each case. Accepts individual case names.
"""
import json
import sys
import time

from field import check, cleanup, counts, expect, guard, player, reset, supply, ticks
from mq import INSTANCE, call
from scenarios import X, Y, Z, cmd, tp


def prepare_lane():
    # Some fixtures remove the center floor, place a wall on the spawn
    # point, or flood the center. Keep the stationary player outside it.
    tp(X-6, Y, Z)
    ticks()


def fill(first, last, block):
    values = [X + first[0], Y + first[1], Z + first[2],
              X + last[0], Y + last[1], Z + last[2]]
    cmd("fill " + " ".join(map(str, values)) + " " + block)
    ticks(3)


def route(log, x=6, y=0, z=0, start=-6, change=None, **options):
    tp(X + start, Y, Z)
    ticks()
    target = [X+x, Y+y, Z+z]
    args = dict(allowBreak=False, allowPlace=False, allowParkour=False, allowSprint=False)
    args.update(options)
    result = call('baritone.goto', x=target[0], y=target[1], z=target[2], **args)
    check(result.get("started"), result)
    log["target"] = target
    if change:
        change()
    started = time.monotonic()
    low = 20
    visited = []
    while time.monotonic() - started < 32:
        state = player()
        low = min(low, state["health"])
        if not visited or visited[-1] != state["block_pos"]:
            visited.append(state["block_pos"])
        status = call('baritone.get_status')
        if status.get('state') != 'moving':
            break
        time.sleep(0.15)
    ticks(8)
    final = player()
    log.update(lowHealth=min(low, final["health"]), end=final["block_pos"], visited=visited,
               status=status, seconds=round(time.monotonic() - started, 2))
    check(status.get('state') == 'arrived' and final["block_pos"] == target, "Did not reach target")
    check(log['lowHealth'] >= 20, "Damage sustained")
    return status


def wall(log):
    fill((0, 0, -2), (0, 3, 2), 'stone')
    route(log)
    for z in range(-2, 3):
        for y in range(2):
            expect((X, Y+y, Z+z), "stone")


def changed_wall(log):
    status = route(log, change=lambda: fill((1, 0, -1), (1, 3, 1), 'bedrock'))
    check(status["replans"] > 1, "did not replan")
    expect((X+1, Y, Z), "bedrock")


def changed_floor(log):
    status = route(log, change=lambda: fill((0, -1, -1), (1, -1, 1), 'air'), maxFall=0)
    check(status["replans"] > 1, "did not replan")
    check(all(p[1] >= Y for p in log["visited"]), "fell through a new hole")
    expect((X, Y-1, Z), "air")


def dry_route(log):
    fill((0, -2, -2), (0, -2, 2), "stone")
    fill((0, -1, -2), (0, -1, 2), "water")
    status = route(log, allowWater=False)
    check(status["allowWater"] is False, "allowWater option not applied")
    check(all(p[0] != X or abs(p[2] - Z) > 2 for p in log["visited"]), "entered water")
    expect((X, Y-1, Z), "water")


def half_slabs(log):
    fill((-2, -1, -8), (2, -1, 8), "oak_slab[type=bottom]")
    route(log)
    expect((X, Y-1, Z), "oak_slab")


def step_up(log):
    fill((0, 0, -8), (8, 0, 8), "smooth_stone")
    fill((3, 1, -8), (8, 1, 8), "smooth_stone")
    route(log, y=2)


def reserve(log):
    supply(cobblestone=5)
    fill((-1, -1, -8), (1, -1, 8), "air")
    status = route(log, allowPlace=True, scaffoldReserve=2)
    check(status["blocksPlaced"] == 3 and status["scaffoldReserve"] == 2, "scaffold budget")
    check(counts().get("cobblestone") == 2, "unexpected consumption")
    for x in [-1,0,1]:
        expect((X+x, Y-1, Z), "cobblestone")


def turn_back(log):
    # Initial view points away from the goal, on a one-block-wide path.
    fill((-8, -1, -8), (8, -1, -1), "air")
    fill((-8, -1, 1), (8, -1, 8), "air")
    call("player.look", yaw=90, pitch=0)
    ticks()
    route(log)
    check(all(p[1] == Y and p[2] == Z for p in log["visited"]), "left narrow path")


def lava_channel(log):
    # A contained channel at floor level. No jumping or scaffolds allowed.
    fill((-1, -2, -2), (1, -2, 2), "stone")
    fill((-1, -1, -2), (1, -1, 2), "lava")
    try:
        status = route(log)
        check(status["blocksPlaced"] == 0 and status["blocksBroken"] == 0, "modified terrain")
        check(all(abs(p[0] - X) > 1 or abs(p[2] - Z) > 2 for p in log["visited"]), "crossed lava")
        expect((X, Y-1, Z), "lava")
    finally:
        fill((-1, -1, -2), (1, -1, 2), "smooth_stone")


def magma_appears(log):
    status = route(log, change=lambda: fill((0, -1, -2), (1, -1, 2), "magma_block"))
    check(status["replans"] > 1, "did not replan")
    check(all(p[0] not in (X, X+1) or abs(p[2] - Z) > 2 for p in log["visited"]), "stood on magma")
    expect((X+1, Y-1, Z), "magma_block")


def web_detour(log):
    fill((0, 0, -2), (1, 1, 2), "cobweb")
    # Even with a tool, a safe walk around is preferable to getting stuck.
    supply(diamond_pickaxe=1)
    status = route(log, allowBreak=True, maxFall=0)
    check(status["blocksBroken"] == 0, "dug past webs")
    check(all(p[0] not in (X, X+1) or abs(p[2] - Z) > 2 for p in log["visited"]), "entered web")
    expect((X, Y, Z), "cobweb")


def protected_detour(log):
    fill((0, 0, -2), (0, 2, 2), "barrel")
    supply(diamond_axe=1)
    status = route(log, allowBreak=True, maxFall=0)
    check(status["blocksBroken"] == 0, "broke storage")
    for z in range(-2, 3):
        expect((X, Y, Z+z), "barrel")


CASES = {f.__name__: f for f in (wall, changed_wall, changed_floor, dry_route,
                                 half_slabs, step_up, reserve, turn_back,
                                 lava_channel, magma_appears, web_detour, protected_detour)}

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
            prepare_lane()
            case(log)
            log["passed"] = True
        except Exception as exc:
            failed = True
            log.update(passed=False, error=str(exc))
        finally:
            guard()
            call("agent.stop", reason="navigation teardown")
            # Cleanup teleports to the center. Restore it before that step
            # so a failing trial cannot drop the player into the next one.
            fill((-1, 0, -1), (1, 2, 1), "air")
            fill((-1, -1, -2), (1, -1, 2), "smooth_stone")
            if name in ("dry_route", "lava_channel"):
                width = 1 if name == "lava_channel" else 0
                fill((-width, -2, -2), (width, -2, 2), "air")
            cleanup()
        print(json.dumps(log), flush=True)
    sys.exit(int(failed))
