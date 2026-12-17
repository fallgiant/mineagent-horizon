"""One natural skeleton draw and a mixed-terrain retreat on disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/retreat_guard_lab.py VERSION

Require a shutdown verdict. Supplied trials never count as credits runs.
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
from archer_lab import KIT, ORIGIN, read_data, server_line
from field import X, Y, Z, check
from rest_lab import audit, emit
from stair_escape_lab import run as disposable

PEN = f"x={X-33},y={Y},z={Z-12},dx=66,dy=8,dz=24"
SKELETON = "@e[type=minecraft:skeleton,tag=rg_shooter"
POLICY = dict(goal="credits", freshWorld=True, seconds=60, fastStart=True,
              autoRespawn=False, allowBreak=False, allowPlace=False)
BAG = dict(stone_axe=1, stone_pickaxe=1, crafting_table=1, furnace=1, bucket=2,
           iron_ingot=1, cobblestone=64, birch_log=1, birch_planks=3, stick=2, cooked_chicken=2)


def setup(proc, epoch):
    field_lab.session(proc, epoch)
    field.reset()
    for cmd in ("gamerule minecraft:spawn_mobs false", "time set 18000",
                f"fill {X-34} {Y-1} {Z-13} {X+34} {Y+9} {Z+13} glass hollow",
                f"fill {X-33} {Y-1} {Z-12} {X+33} {Y-1} {Z+12} grass_block",
                f"fill {X-33} {Y} {Z-12} {X-11} {Y} {Z+12} dirt"):
        field.cmd(cmd)
    # A clear opening shot, then a rise and a trunk blocking a straight sprint.
    for x, z in [(-8,-3), (-8,3), (-17,0), (-22,5), (-22,-5)]:
        field.cmd(f"fill {X+x} {Y+int(x <= -11)} {Z+z} {X+x} {Y+5} {Z+z} birch_log")
    field.expect((X-11,Y,Z), "dirt")
    field.expect((X-17,Y+1,Z), "birch_log")
    check(server_line(f"execute unless entity @e[type=!minecraft:player,{PEN}]") == "Test passed",
          "Existing creatures or projectiles")
    field.supply(**BAG)
    for slot, item in KIT.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
        field.server_items(item, 1, slots=slot)
    for key, stat in [("rg_block", "damage_blocked_by_shield"), ("rg_hurt", "damage_taken"),
                      ("rg_deal", "damage_dealt")]:
        field.cmd(f"scoreboard objectives add {key} minecraft.custom:minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        check(server_line(f"execute if score @s {key} matches 0") == "Test passed", key)
    field.cmd("difficulty normal")
    check(server_line("difficulty") == "The difficulty is Normal", "Difficulty")
    check(math.dist(read_data("Pos"), ORIGIN) < .1 and read_data("Health") == 20, "Wrong start")
    field_lab.session(proc, epoch)
    reply = server_line(f'summon skeleton {X+8.5} {Y} {Z+.5} {{Tags:["rg_shooter"]}}')
    check("Summoned" in reply, reply)
    # Supplying summon NBT skips natural equipment initialization.
    field.cmd(f"item replace entity {SKELETON},distance=..10] weapon.mainhand with minecraft:bow")
    field.server_items("bow", 1, owner=f"entity {SKELETON},distance=..10]", slots="weapon.mainhand")


def observe():
    state = mq.call("game.get_state")
    check(state["inWorld"] and not state["dead"] and not state["creative"]
          and not state["inWater"] and state["dimension"] == "minecraft:overworld"
          and state["player"] == "CourseQA2", "Lost dry survival")
    slots = {i["slot"]: i["item"] for i in state["inventory"]}
    check(slots.get(40) == "minecraft:shield" and slots.get(38) == "minecraft:iron_chestplate",
          "Missing protection")
    mobs = [e for e in state["entities"] if e["hostile"] and e["health"] and e["health"] > 0]
    check(len(mobs) == 1 and mobs[0]["type"] == "minecraft:skeleton", ("Unexpected threat", mobs))
    mob = mobs[0]
    return dict(tick=state["tick"], pos=state["position"], hp=state["health"], yaw=state["yaw"],
                blocking=state["blocking"], using=state["usingItem"], shooter=mob["id"],
                enemy=mob["pos"], drawing=mob["usingItem"])


def facing(row):
    p, e = row["pos"], row["enemy"]
    yaw = math.degrees(math.atan2(p[0]-e[0], e[2]-p[2]))
    return abs((row["yaw"]-yaw+180) % 360-180)


def verify(rows, blocked, arrow):
    first = rows[0]
    check(math.dist(first["pos"], ORIGIN) < .2 and 6 <= math.dist(first["enemy"], ORIGIN) < 10
          and not first["blocking"] and first["hp"] == 20, "Invalid opening")
    prev = first
    clear = None
    guards = []
    peak = 0.
    for r in rows[1:]:
        tick = r["tick"]
        dt = tick-prev["tick"]
        p = r["pos"]
        away = ORIGIN[0] - p[0]
        check(0 < dt <= 8 and r["hp"] == 20 and r["shooter"] == first["shooter"]
              and math.dist(p, prev["pos"]) <= .6*dt + 1. and abs(p[2]-ORIGIN[2]) <= 12.5
              and Y-.05 <= p[1] <= Y+2.5 and away >= peak-2., ("Unsafe sample", r))
        peak = max(peak, away)
        if r["blocking"] and r["using"] and facing(r) <= 60 and math.dist(p, r["enemy"]) <= 17:
            guards.append(r)
        if away >= 14 and p[1] >= Y+.98 and math.dist(p, r["enemy"]) >= 16:
            if clear is None:
                clear = tick
        else:
            clear = None
        prev = r
    check(guards and guards[0]["tick"]-first["tick"] <= 40
          and any(r["pos"][0] < guards[0]["pos"][0]-.1 for r in guards[1:]),
          "Missing forward-facing shield during actual retreat")
    check(clear is not None and clear-first["tick"] <= 160 and prev["tick"]-clear >= 20,
          "No sustained separation beyond the rise")
    check(blocked or arrow, "Neither server shield absorption nor a real arrow")
    return dict(firstGuardTicks=guards[0]["tick"]-first["tick"], guardSamples=len(guards),
                guardErrorDegrees=round(facing(guards[0]), 2), separationTicks=clear-first["tick"],
                peakAway=round(peak, 2), serverBlock=blocked, serverArrow=arrow)


def trial(proc, epoch, cancelled):
    setup(proc, epoch)
    cursors = {key: mq.ctl(key)["last"] for key in ("input-log", "events")}
    rows = [observe()]
    emit("fixture", epoch=epoch, policy=POLICY, kit=BAG, armor=KIT, start=rows[0])
    check(mq.call("agent.campaign_start", **POLICY)["active"], "Campaign refused")
    deadline = time.monotonic()+25
    evading = False
    last = rows[0]["tick"]
    while time.monotonic() < deadline:
        check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME), "Lost client")
        r = observe()
        if r["tick"] == rows[-1]["tick"]:
            time.sleep(.01)
            continue
        rows.append(r)
        emit("sample", **r)
        if r["tick"]-last >= 12:
            last = r["tick"]
            status = mq.call("agent.campaign_status")
            check(status["active"] and not status["creativeSeen"] and not status["respawns"], "Interrupted")
            evading |= status["phase"] == "evading_mobs"
            audit(cursors)
        if r["tick"]-rows[0]["tick"] >= 180:
            break
    else:
        raise RuntimeError("Retreat timeout")
    check(evading and not mq.call("agent.campaign_cancel")["active"], "Missing retreat or still active")
    field_lab.session(proc, epoch)
    audit(cursors)
    check(read_data("Pos")[0] <= ORIGIN[0]-14 and read_data("Health") == 20, "Server position or HP")
    check(server_line(f"execute if entity {SKELETON},distance=16..]") == "Test passed. Count: 1",
          "Closing distance to shooter")
    for stat in ("rg_hurt", "rg_deal"):
        check(server_line(f"execute if score @s {stat} matches 0") == "Test passed", stat)
    blocked = server_line("execute if score @s rg_block matches 1..", allow_empty=True) == "Test passed"
    arrow = server_line(f"execute if entity @e[type=minecraft:arrow,{PEN},limit=1]",
                        allow_empty=True) == "Test passed. Count: 1"
    return verify(rows, blocked, arrow)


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
        print(json.dumps(disposable(parser.parse_args().version, lambda: interrupted, scenario=trial)), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
