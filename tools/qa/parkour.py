"""Destructive solo FleetLab jumps and climbing, with a catch floor.

No arguments runs the original seven cases. Pass --precision for mirrored
starts on narrow jumps, or give individual names from --list. The offset is
a starting position, never an injected velocity or midair intervention.
"""
import json
import math
import sys
import time

from field import check, cleanup, expect, guard, reset, ticks
from mq import INSTANCE, call, ctl
from navigation import fill, prepare_lane, route
from scenarios import X, Y, Z, cmd, tp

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

PRECISION = ("drift_left", "drift_right", "recover_left", "recover_right")
HEIGHT = Y + 2


def precision(log, name):
    # Heading east means left is north (-Z). Both starts are fully supported
    # on a three-wide deck, one normal stride before the jump trigger.
    offset = -0.38 if name.endswith("_left") else 0.38
    recovery = name.startswith("recover")
    pads = [(0, 1), (4, 4)] if recovery else [(0, 0)]
    fill((-5, 1, -1), (-3, 1, 1), "stone")
    for first, last in pads:
        fill((first, 1, 0), (last, 1, 0), "stone")
    # The entire lane sits two blocks above the ordinary FleetLab floor.
    # Check pad widths and gaps independently of the path planner.
    for dx in range(-2, pads[-1][1] + 1):
        for dz in (-1, 0, 1):
            pad = dz == 0 and any(a <= dx <= b for a, b in pads)
            expect((X+dx, HEIGHT-1, Z+dz), "stone" if pad else "air")
    start = [X-2.5, HEIGHT, Z+0.5+offset]
    target = [X+pads[-1][1], HEIGHT, Z]
    cmd(f"tp @s {start[0]} {HEIGHT} {start[2]} -90 0")
    ticks(8)
    initial = guard()
    p = initial["player"]
    check(initial["gamemode"] == "survival" and p["health"] == 20 and p["food"] == 20
          and not p["effects"] and p["on_ground"]
          and all(abs(a-b) < .01 for a, b in zip(p["position"], start))
          and max(abs(p["velocity"][i]) for i in (0, 2)) < .01, ("unfair start", p))
    view = call("game.get_state", entities=False)
    check(abs((view["yaw"] - 90) % 360 - 180) < .1 and abs(view["pitch"]) < .1,
          "start heading changed")
    log.update(start=p["position"], offset=offset, target=target, landings=[], lowHealth=20,
               maxSampleGap=0, peakAirOffset=0, peakSideSpeed=0)
    capture = call("mineagent.bridge_status", course="start")
    check(capture.get("instance") == INSTANCE and capture.get("inWorld"), "Unexpected bridge")
    native = "course" in capture
    log.update(sampleSource="game_tick" if native else "control_state", longestHoldTicks=0,
               maxBatch=0)
    try:
        started = time.monotonic()
        result = call("baritone.goto", x=target[0], y=HEIGHT, z=Z, allowBreak=False,
                      allowPlace=False, allowWater=False, allowParkour=True, allowSprint=True, maxFall=0)
        check(result.get("started"), result)
        samples = movement_samples(log, initial, capture, started)
        observe_jumps(log, initial["ticks"], pads, started, samples)
    finally:
        if native:
            call("mineagent.bridge_status", course="stop")
    status = call("baritone.get_status")
    final = guard()
    p = final["player"]
    log.update(status=status, finalLateralError=round(p["position"][2]-Z-.5, 4))
    check(status["state"] == "arrived" and not status["blocksPlaced"] and not status["blocksBroken"],
          "arrival or terrain check failed")
    check(final["gamemode"] == "survival" and p["block_pos"] == target and p["on_ground"]
          and p["health"] == 20 and not p["effects"], "control state disagrees with landing")
    check(abs(p["position"][2]-Z-.5) <= .2, "player width extends past the landing")
    expect((target[0], HEIGHT-1, Z), "stone")


def movement_samples(log, initial, capture, started):
    while time.monotonic() - started < 12:
        if "course" in capture:
            reply = call("mineagent.bridge_status", course="read", timeout=3)
            check(reply.get("instance") == INSTANCE and reply.get("inWorld")
                  and reply.get("epoch") == capture["epoch"], "Course session changed")
            frames = reply.get("course")
            check(isinstance(frames, list), "Insufficient telemetry: buffer expired or left survival FleetLab")
            log["maxBatch"] = max(log["maxBatch"], len(frames))
            for p in frames:
                p["block_pos"] = [math.floor(v) for v in p["position"]]
                yield p["tick"], p
        else:
            # Older builds expose only the currently rendered state. Never
            # invent ticks between observations or silently downgrade a capture.
            state = ctl("state")
            check(state["world"] == "FleetLab" and state["dimension"] == initial["dimension"]
                  and state["gamemode"] == "survival", "session changed")
            yield state["ticks"], state["player"]


def observe_jumps(log, before, pads, started, samples):
    target = log["target"]
    airborne = False
    hold = []
    previous = None
    for tick, p in samples:
        check(type(tick) is int and tick >= before and (previous is None or tick >= previous),
              "Course tick reversed")
        if previous == tick:
            continue
        gap = tick - previous if previous is not None else 1
        if log["sampleSource"] == "game_tick":
            check(gap == 1, f"Insufficient telemetry: missing game ticks {previous} to {tick}")
        x, y, z = p["position"]
        log.update(maxSampleGap=max(log["maxSampleGap"], gap),
                   lowHealth=min(log["lowHealth"], p["health"]), end=p["block_pos"],
                   elapsedTicks=tick-before, seconds=round(time.monotonic()-started, 3))
        previous = tick
        check(y >= HEIGHT - .01 and p["health"] == 20 and not p["effects"], ("fell or damaged", p))
        if not p["on_ground"]:
            check(len(log["landings"]) < len(pads), "left final pad")
            if not airborne:
                takeoff = tick
                peak = y
            airborne = True
            peak = max(peak, y)
            log["peakAirOffset"] = max(log["peakAirOffset"], round(abs(z-Z-.5), 4))
            log["peakSideSpeed"] = max(log["peakSideSpeed"], round(abs(p["velocity"][2]), 4))
        elif airborne:
            first, last = pads[len(log["landings"])]
            drift = z-Z-.5
            log["landings"].append(dict(tick=tick-before, seconds=log["seconds"],
                                        airborneTicks=tick-takeoff, peakHeight=round(peak-HEIGHT, 4),
                                        position=p["position"], lateralError=round(drift, 4),
                                        sideClearance=round(.2-abs(drift), 4)))
            check(peak > HEIGHT+.5 and X+first <= x < X+last+1 and abs(y-HEIGHT) < .01 and Z <= z < Z+1,
                  ("missed landing", first, last, p))
            airborne = False
        if len(log["landings"]) == len(pads):
            check(p["block_pos"] == target and p["on_ground"], ("unstable landing", p))
            # Count consecutive observations, never give credit for missing ticks.
            if gap != 1:
                hold.clear()
            hold.append(dict(tick=tick, position=p["position"], onGround=p["on_ground"],
                             health=p["health"], effects=bool(p["effects"])))
            log["longestHoldTicks"] = max(log["longestHoldTicks"], len(hold)-1)
            if len(hold) == 9:
                log["hold"] = hold
                return
    if len(log["landings"]) == len(pads):
        raise RuntimeError(f"Insufficient telemetry for eight-tick hold: longest observed "
                           f"{log['longestHoldTicks']} ticks, largest gap {log['maxSampleGap']}, "
                           f"source {log['sampleSource']}")
    raise RuntimeError(f"Observed {len(log['landings'])}/{len(pads)} landings, "
                       f"largest sample gap {log['maxSampleGap']} ticks")


def restore_precision():
    tp(X-6, Y, Z)
    ticks()
    fill((-5, 1, -1), (4, 1, 1), "air")
    cleanup()
    ticks()
    p = guard()["player"]
    check(p["block_pos"] == [X, Y, Z] and p["on_ground"], "failed to restore start")
    check(not ctl("blocks", X-5, HEIGHT-1, Z-1, X+4, HEIGHT-1, Z+1)["blocks"],
          "precision pads remain")


if __name__ == "__main__":
    if sys.argv[1:] == ["--list"]:
        print(" ".join([*CASES, *PRECISION]))
        sys.exit(0)
    failed = False
    selected = PRECISION if sys.argv[1:] == ["--precision"] else sys.argv[1:] or CASES
    for name in selected:
        check(name in CASES or name in PRECISION, name)
        guard()
        log = dict(case=name, instance=INSTANCE)
        try:
            reset()
            prepare_lane()
            if name in PRECISION:
                precision(log, name)
            elif name in GAPS:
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
            if name in PRECISION:
                restore_precision()
            else:
                fill((-1, 0, -1), (1, 4, 1), "air")
                fill((-3, -1, -8), (3, -1, 8), "smooth_stone")
                for a, b in GAPS.get(name, []):
                    fill((a, -2, -8), (b, -2, 8), "air")
                cleanup()
        print(json.dumps(log), flush=True)
    sys.exit(int(failed))
