"""Check melee retaliation while escaping two live zombies in disposable FleetLab."""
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
import retreat_meal_lab as arena
from field import X, Y, Z, check
from rest_lab import audit, emit


def sample(proc, epoch, cancelled, running):
    check(not cancelled() and arena.lab.owns_control(proc, arena.NAME), "Lost client")
    bridge = mq.call("mineagent.bridge_status")
    state = mq.call("game.get_state")
    campaign = mq.call("agent.campaign_status")
    host = mq.ctl("state")
    status = mq.ctl("status")
    server = status["server"]
    check(bridge["epoch"] == epoch and bridge["instance"] == arena.NAME and bridge["inWorld"]
          and host["world"] == arena.lab.WORLD and server["address"] == "local"
          and server["players"] == ["CourseQA2"] and host["dimension"] == server["dimension"]
          == state["dimension"] == arena.lab.credits.OVERWORLD, "Session changed")
    check(host["gamemode"] == "survival" and host["screen"] == "playing"
          and not host["player"]["effects"] and not state["dead"] and not state["creative"]
          and campaign["active"] is running and (not running or campaign["creativeSeen"] is False
          and campaign["respawns"] == 0), "Lost unaided survival")
    mobs = {}
    distances = {}
    for e in state["entities"]:
        x, y, z = e["pos"]
        if abs(x-X-.5)<33.5 and abs(z-Z-.5)<15.5 and Y<=y<Y+9 and e["health"] is not None:
            check(e["type"] == "minecraft:zombie" and e["hostile"] and not e["player"],
                  "Unexpected combatant")
            mobs[e["id"]] = e["health"]
            distances[e["id"]] = math.dist(state["position"], e["pos"])
    return dict(tick=host["ticks"], pos=state["position"], hp=state["health"],
                phase=campaign.get("phase"), zombies=mobs, distances=distances,
                attacks=mq.call("combat.get_status").get("attacks"), held=(status.get("held") or {}).get("item"))


def score(start, rows):
    check(len(start["zombies"]) == 2 and all(h == 20 for h in start["zombies"].values())
          and math.dist(start["pos"], arena.ORIGIN)<.1, "Wrong start")
    hit = None
    previous = start
    for r in rows:
        check(r["zombies"].keys() == start["zombies"].keys() and r["hp"] >= arena.HP-.01
              and 0 <= r["tick"]-previous["tick"] <= 10, "Damage, lost target or sample gap")
        if hit is None and min(r["zombies"].values()) < 20:
            check(r["phase"] == "evading_mobs" or previous["phase"] == "evading_mobs",
                  "Damage outside retreat")
            hit = r["tick"]
        previous = r
    check(hit is not None and previous["tick"]-hit >= 12 and previous["pos"][0] <= X-4,
          "Missing strike or escape")
    return dict(hitAfterTicks=hit-start["tick"], finalHP=previous["hp"],
                distance=math.dist(previous["pos"], start["pos"]))


def trial(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    arena.prepare()
    field.cmd("item replace entity @s hotbar.0 with minecraft:stone_axe")
    field.cmd("scoreboard objectives add counter_hit minecraft.custom:minecraft.damage_dealt")
    field.cmd("scoreboard players set @s counter_hit 0")
    field.server_items("stone_axe", 1)
    mq.call("inventory.select_hotbar", slot=0)
    field.until("axe selected", lambda: mq.ctl("inventory"), lambda inv: inv["selected"] == 1)
    field.ticks(30)
    for dx, dz in ((3, 0), (5, 1)):
        field.cmd(f'summon zombie {X+dx+.5} {Y} {Z+dz+.5} {{IsBaby:0b,Tags:["meal_qa"]}}')
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    start = sample(proc, epoch, cancelled, False)
    check(start["held"] == "minecraft:stone_axe", "Missing equipped axe")
    emit("start", **start)
    check(mq.call("agent.campaign_start", **arena.POLICY)["active"], "Campaign refused")
    rows = []
    deadline = time.monotonic()+6
    while time.monotonic()<deadline:
        row = sample(proc, epoch, cancelled, True)
        rows.append(row)
        emit("sample", **row)
        if row["tick"]-start["tick"] >= 38:
            break
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign remained active")
    audit(cursors)
    proof = score(start, rows)
    arena.require_test("if score @s counter_hit matches 1..")
    arena.require_test("if score @s meal_hurt matches 73")
    return proof


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(*_):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(arena.run(parser.parse_args().version, lambda: interrupted, trial_fn=trial)))
    except Exception as exc:
        print(json.dumps(dict(event="verdict", passed=False, supplied=True, creditsEligible=False, reason=str(exc))))
        sys.exit(1)
