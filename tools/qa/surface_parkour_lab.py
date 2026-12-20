"""Autonomous field approach on a disposable FleetLab. No movement or target hints.

Run VERSION --case shallow, deep and walk separately. The first two differ
only in trench depth. Walk disables parkour on the identical shallow field.
Measure game ticks across the same two planes, excluding campaign startup.
"""
import argparse
import json
import math
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import field_lab
import mq
from qa_speed import accelerate
from field import X, Y, Z, check
from rest_lab import audit, emit
from stair_escape_lab import run as disposable

DEPTH = dict(shallow=1, deep=2, walk=1)
HAY = [X+16, Y, Z]
ORIGIN = [X+.5, Y, Z+.5]
LEFT, RIGHT = X+6, X+8  # Half-open interval of absent surface support.
HALF = 5
POLICY = dict(goal="credits", freshWorld=True, autoRespawn=False, seconds=45,
              allowBreak=True, allowPlace=False, explore=True)


def check_terrain(case):
    region = mq.ctl("blocks", LEFT-1, Y-3, Z-HALF-1, RIGHT+1, Y+3, Z+HALF+1)["blocks"]
    cells = {tuple(b[:3]): b[3].split("[")[0] for b in region}
    expected = {(x,y,z): "minecraft:stone" for x in range(LEFT-1, RIGHT+2)
                for z in range(Z-HALF-1, Z+HALF+2)
                for y in range(Y-3, Y-(DEPTH[case] if LEFT <= x < RIGHT and abs(z-Z) <= HALF else 0))}
    check(cells == expected, "Trench, supports or clearance changed")
    field.expect(HAY, "hay_block")


def setup(case):
    field.reset()
    field.cmd(f"fill {X-12} {Y} {Z-13} {X+24} {Y+13} {Z+13} air")
    field.cmd(f"fill {X-12} {Y-3} {Z-13} {X+24} {Y-1} {Z+13} stone")
    field.cmd(f"fill {LEFT} {Y-DEPTH[case]} {Z-HALF} {RIGHT-1} {Y-1} {Z+HALF} air")
    field.cmd(f"setblock {field.xyz(HAY)} minecraft:hay_block")
    field.cmd(f"tp @s {field.xyz(ORIGIN)} -90 0")
    # A usable pick, full hunger and no carried rations trigger the
    # ordinary food survey in the dragon planner. No coordinates reach it.
    field.supply(iron_pickaxe=1)
    field.ticks(10)
    check_terrain(case)
    p = field.player()
    check(p["health"] == p["food"] == 20 and p["on_ground"] and not p["effects"]
          and math.dist(p["position"], ORIGIN) < .01 and math.hypot(*p["velocity"][::2]) < .01,
          "Unfair movement start")
    plan = mq.call("agent.progression", **dict(POLICY, goal="dragon", pinnedGather=True, creditsRun=True))
    check(plan["next"]["kind"] == "forage", ("Expected a natural food survey", plan["next"]))


def verify(case, frames, plans):
    check(plans and frames and math.dist(frames[0]["position"], ORIGIN) < .05,
          "Missing initial conditions")
    permitted = case != "walk"
    check(any(p["strategy"] == "approach_field" and p["task"] == "goto"
              and p["target"] and p["target"][0] >= X+12 and p["surface"] is permitted
              and p["allowParkour"] is permitted for p in plans),
          "No autonomous field approach under the requested policy")
    check(all(p["broken"] == p["placed"] == 0 for p in plans), "Terrain edit")
    jumps = any(p["jumps"] or p["next"] == "parkour" for p in plans)
    check(jumps == (case == "shallow"), "Unexpected jump selection")
    check(all(b["tick"] == a["tick"]+1 and math.dist(a["position"], b["position"]) < .9
              for a,b in zip(frames,frames[1:])), "Lost or discontinuous movement frames")
    check(all(f["health"] == 20 and not f["effects"] for f in frames), "Damage or active effects")
    entered = next((f for f in frames if f["position"][0] >= X+2), None)
    exited = next((f for f in frames if f["position"][0] >= X+11 and f["on_ground"]), None)
    check(entered and exited and 0 < exited["tick"]-entered["tick"] <= 140, "No prompt onward progress")
    across = [f for f in frames if LEFT <= f["position"][0] < RIGHT]
    check(across and all(f["position"][1] >= Y-DEPTH[case]-.01 for f in frames),
          "No crossing or out of bounds")
    peak = max(f["position"][1] for f in frames)-Y
    if case == "shallow":
        check(all(f["position"][1] >= Y-.01 for f in frames)
              and all(not f["on_ground"] and abs(f["position"][2]-Z-.5) <= 1 for f in across)
              and peak > .5, "Missing airborne shortcut or touched catch floor")
        takeoff = [f for f in frames if f["tick"] < across[0]["tick"] and f["on_ground"]]
        landing = [f for f in frames if f["tick"] > across[-1]["tick"] and f["on_ground"]]
        check(takeoff and landing and LEFT-2 <= takeoff[-1]["position"][0] < LEFT
              and RIGHT <= landing[0]["position"][0] < RIGHT+3 and len(landing) >= 4,
              "No supported takeoff and stable landing")
    elif case == "deep":
        check(all(f["position"][1] >= Y-.01 and f["on_ground"] for f in frames)
              and all(abs(f["position"][2]-Z-.5) >= HALF+.5 for f in across),
              "Entered or jumped the unrecoverable trench")
    else:
        check(all(abs(f["position"][2]-Z-.5) >= HALF+.5 for f in across)
              or any(f["position"][1] < Y-.4 for f in across), "Disabled jump bypassed")
    return dict(case=case, depth=DEPTH[case], crossingTicks=exited["tick"]-entered["tick"],
                frames=len(frames), peak=round(peak, 3), crossingFrames=len(across),
                lateral=max(abs(f["position"][2]-Z-.5) for f in across))


def trial(proc, epoch, cancelled, case):
    field_lab.session(proc, epoch)
    setup(case)
    field_lab.session(proc, epoch)
    policy = dict(POLICY, allowParkour=False) if case == "walk" else POLICY
    speed = accelerate(mq.call)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    frames, plans = [], []

    def capture(action):
        receipt = mq.call("mineagent.bridge_status", course=action)
        check(receipt["instance"] == field_lab.NAME and receipt["epoch"] == epoch
              and receipt["inWorld"] is True and isinstance(receipt.get("course"),list),
              "Missing native movement buffer")
        batch = receipt["course"]
        for f in batch:
            if frames and frames[-1]["tick"] == f["tick"]:
                check(frames[-1] == f, "Conflicting observations at a single tick")
                continue
            frames.append(f)
        if batch:
            emit("frames", samples=batch)

    capture("start")
    try:
        emit("start", epoch=epoch, case=case, policy=policy, speed=speed)
        check(mq.call("agent.campaign_start", **policy)["active"] is True, "Campaign refused")
        deadline = time.monotonic()+23
        while time.monotonic() < deadline:
            check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME), "Lost client")
            status = mq.call("agent.campaign_status")
            nav = mq.call("baritone.get_status")
            capture("read")
            check(status["active"] is True and not status["creativeSeen"] and status["respawns"] == 0,
                  "Interrupted survival campaign")
            last = status.get("lastResult") or {}
            plan = dict(strategy=last.get("strategy"), target=last.get("destination"),
                        task=nav["task"], surface=nav["surfaceParkour"], allowParkour=nav["allowParkour"],
                        jumps=(nav["lastPlan"] or {}).get("jumps",0), next=(nav["next"] or {}).get("kind"),
                        broken=nav["blocksBroken"], placed=nav["blocksPlaced"])
            plans.append(plan)
            emit("plan", **plan)
            if len(plans)%8 == 0:
                audit(cursors)
            if frames and frames[-1]["position"][0] >= X+11 and frames[-1]["on_ground"]:
                break
        else:
            raise RuntimeError("Never reached the far side")
        stopped = mq.call("agent.campaign_cancel")
        check(not stopped["active"] and stopped["phase"] == "cancelled", "No stop receipt")
        capture("read")
    finally:
        mq.call("mineagent.bridge_status", course="stop")
    field_lab.session(proc, epoch)
    audit(cursors)
    proof = verify(case, frames, plans)
    check_terrain(case)
    check(field.player()["block_pos"][0] >= X+11, "Lost far bank")
    if speed is not None:
        proof["speed"] = speed
    return proof


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=tuple(DEPTH), required=True)
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(disposable(args.version, lambda: interrupted,
                                    scenario=lambda *a: trial(*a, args.case))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, case=args.case, reason=str(exc))
        sys.exit(1)
