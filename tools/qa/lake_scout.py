"""Guarded, supplied surface scouting checks. No credit for random exploration.

MQ_INSTANCE=mineagent-lab-2 python3 -B tools/qa/lake_scout.py
Uses the normal campaign in survival, with no fixture changes during a leg.
Build aba514107b72 reached the 49-block bank in two legs for both fluids.
Water pickup took 12.897 s and lava handoff took 12.904 s from campaign start.
These supplied straight-path cases stop before portal construction. They do
not measure gathering, obstructed sight lines or completion on natural seeds.
"""
import sys
import time

import field
from field import X, Y, Z, call, check, cmd, ctl, expect, guard, ticks, xyz

H = Y + 32
LO = X - 6, H - 2, Z - 10
HI = X + 65, H + 8, Z + 10
DISTANCE = 50


def empty():
    return ctl("blocks", *LO, *HI)["blocks"] == []


def scout(log, fluid):
    epoch = call("mineagent.bridge_status")["epoch"]

    def verify():
        state = guard()
        check(call("mineagent.bridge_status")["epoch"] == epoch, "client changed")
        return state

    verify()
    check(empty(), "refusing to replace occupied scouting area")
    try:
        cmd(f"fill {xyz(LO)} {xyz(HI)} glass hollow")
        cmd(f"fill {X-5} {H-1} {Z-9} {X+64} {H-1} {Z+9} stone")
        edge = X + DISTANCE
        cmd(f"fill {edge} {H-1} {Z-3} {edge+6} {H-1} {Z+3} {fluid}")
        field.tp(X, H, Z)
        ticks()
        expect((edge, H-1, Z), fluid)
        expect((edge-1, H-1, Z), "stone")
        kit = {"bucket": 2} if fluid == "water" else {"bucket": 1, "water_bucket": 1}
        field.supply(stone_pickaxe=1, flint_and_steel=1, cobblestone=20, bread=5, **kit)
        start = verify()
        check(start["player"]["block_pos"] == [X, H, Z], start["player"])
        check(start["gamemode"] == "survival", start["gamemode"])
        check(len(ctl("blocks", edge, H-1, Z-3, edge+6, H-1, Z+3)["blocks"]) == 49,
              "pool missing from loaded terrain")
        legs = log["legs"] = []
        log.update(initial=field.counts(), origin=[X, H, Z], shore=edge-1, fluid=fluid)
        stage = dict(goal="portal", freshWorld=True, allowBreak=True, allowPlace=True)
        began = time.monotonic()
        started = call("agent.campaign_start", stages=[stage], seconds=60)
        check(started.get("active"), started)
        while time.monotonic() - began < 55:
            status = call("agent.campaign_status")
            state = verify()
            player = state["player"]
            pos = player["block_pos"]
            check(player["health"] == 20 and pos[1] == H and state["gamemode"] == "survival", player)
            last = status.get("lastResult") or {}
            plan = last.get("next") or {}
            strategy = last.get("strategy")
            dest = last.get("destination")
            reached = pos[0] == edge-1 and abs(pos[2]-Z) <= 3
            if reached and "arrival" not in log:
                log.update(arrival=pos, arrivalSeconds=round(time.monotonic()-began, 3))
            if "arrival" not in log and strategy and (not legs or legs[-1]["destination"] != dest):
                legs.append(dict(strategy=strategy, destination=dest, start=pos,
                                 seekLake=plan.get("seekLake"), lookFor=plan.get("lookFor")))
                check(strategy == "approach_bank" and plan.get("seekLake")
                      and fluid in (plan.get("lookFor") or []), legs)
                check(dest and len(dest) == 3 and dest[1] == H
                      and pos[0] < dest[0] <= min(edge-1, pos[0]+32), legs)
            if "arrival" in log:
                # A stale pickup must not send us to the opposite bank.
                check(abs(pos[0] - edge + 1) <= 1 and abs(pos[2]-Z) <= 3, (pos, strategy, plan))
                if strategy and strategy != "approach_bank":
                    log["afterArrival"] = [strategy, plan]
            if fluid == "lava" and status.get("phase") == "speedcasting":
                check(plan.get("kind") == "speedcast" and plan.get("sources", 0) >= 10, plan)
                log["handoff"] = plan
                break
            if fluid == "water" and field.counts().get("water_bucket"):
                field.server_items("water_bucket", 1)
                log["handoff"] = "water_bucket"
                break
            check(status.get("active"), str(status)[:500])
            time.sleep(.12)
        log["final"] = field.counts()
        log["handoffSeconds"] = round(time.monotonic() - began, 3)
        check("arrival" in log and "handoff" in log and len(legs) >= 2, log.copy())
    finally:
        verify()
        call("agent.campaign_cancel")
        call("agent.stop", reason="lake scouting teardown")
        ctl("release")
        field.tp(X, Y, Z)
        ticks()
        check(verify()["player"]["block_pos"] == [X, Y, Z], "return failed")
        cmd(f"fill {xyz(LO)} {xyz(HI)} air")
        cmd("clear @s")
        ticks()
        check(empty() and not call("agent.campaign_status").get("active"), "cleanup incomplete")
        log["restored"] = True


if __name__ == "__main__":
    field.CASES = {"scout_water": lambda log: scout(log, "water"),
                   "scout_lava": lambda log: scout(log, "lava")}
    if not any(arg in sys.argv for arg in ("--list", "--help", "-h")):
        check(field.INSTANCE == "mineagent-lab-2", "requires dedicated mineagent-lab-2")
        check(guard()["player"]["block_pos"] == [X, Y, Z], "arena busy")
        check(not call("agent.campaign_status").get("active"), "campaign busy")
    raise SystemExit(field.main())
