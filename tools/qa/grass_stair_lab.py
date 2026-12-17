"""Disposable dense grass regression for first stone. Run with an installed VERSION."""
import argparse
import json
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import field_lab
import mq
from field import X, Y, Z, check
from emergency_food_lab import require_test
from rest_lab import audit, emit
from stair_escape_lab import run

KIT = dict(wooden_pickaxe=1, crafting_table=1, oak_log=1, oak_planks=3, stick=2, porkchop=1)
POLICY = dict(goal="credits", freshWorld=True, fastStart=True, surveyLakes=True,
              autoRespawn=False, allowBreak=True, allowPlace=True, seconds=65)


def trial(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    # The failed natural cuts had plants in front of the grass block.
    # Cover every direction to prevent an arbitrary turn bypassing the case.
    for lo, hi, material in [(0, 10, "air"), (-10, -4, "stone"), (-3, -2, "dirt"),
                             (-1, -1, "grass_block"), (0, 0, "short_grass")]:
        field.cmd(f"fill {X-16} {Y+lo} {Z-16} {X+16} {Y+hi} {Z+16} {material}")
    field.ticks(4)
    field.supply(**KIT)
    field.server_items("cobblestone", 0)
    for name, criterion in (("gs_plant", "mined:minecraft.short_grass"),
                            ("gs_stone", "mined:minecraft.stone"),
                            ("gs_drop", "picked_up:minecraft.cobblestone")):
        field.cmd(f"scoreboard objectives add {name} minecraft.{criterion}")
        field.cmd(f"scoreboard players set @s {name} 0")
        require_test(f"if score @s {name} matches 0")
    for x,z in ((0,0), (0,1), (0,-1), (1,0), (-1,0)):
        field.expect((X+x,Y,Z+z), "short_grass")
        field.expect((X+x,Y-4,Z+z), "stone")
    field_lab.session(proc, epoch)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log","events")}
    start = mq.call("game.get_state")["tick"]
    emit("fixture", kit=KIT, goal=POLICY, start=start)
    check(mq.call("agent.campaign_start", **POLICY)["active"], "Start refused")
    deadline = time.monotonic()+50
    while time.monotonic() < deadline:
        check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME), "Lost client")
        state = mq.call("game.get_state")
        campaign = mq.call("agent.campaign_status")
        audit(cursors)
        x,y,z = state["block"]
        check(state["inWorld"] and not state["dead"] and state["health"] == 20
              and campaign["active"] and not campaign["creativeSeen"] and not campaign["respawns"]
              and max(abs(X-x),abs(Z-z)) <= 12 and Y-8 <= y <= Y, "Unsafe or off course")
        picked = sum(i["count"] for i in state["inventory"] if i["item"] == "minecraft:cobblestone")
        ticks = state["tick"]-start
        emit("sample", elapsedTicks=ticks, pos=[x,y,z], cobble=picked, phase=campaign["phase"])
        if picked:
            break
        time.sleep(.15)
    else:
        raise RuntimeError("No pickup")
    check(not mq.call("agent.campaign_cancel")["active"], "Still running")
    audit(cursors)
    check(0 < ticks <= 450 and y <= Y-2, "Slow or missing descent")
    for name in ("gs_plant","gs_stone","gs_drop"):
        require_test(f"if score @s {name} matches 1..")
    return dict(elapsedTicks=ticks, pickup=picked, depth=Y-y, plantRemoved=True)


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
        print(json.dumps(run(parser.parse_args().version, lambda: interrupted, scenario=trial)), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
