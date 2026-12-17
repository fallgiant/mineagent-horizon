"""Late-night refuge and dawn return from a supplied, wounded survival start.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 360 -- python3 -B -u tools/qa/night_cover_lab.py VERSION

Add --case birch for the Series 18 two-log, five-wool overnight bed trial.
No enemies are spawned here. This checks placement, natural time progression,
and exit physics, not combat or an unaided run. Require the shutdown verdict.
"""
import argparse
from collections import Counter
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
import rest_lab
from field import X, Y, Z, check
from reserve_lab import playing_tick
from rest_lab import audit, emit
from scenarios import server_food
from stair_escape_lab import run as disposable

POLICY = dict(goal="credits", freshWorld=True, fastStart=True, autoRespawn=False, autoShelter=True,
              allowBreak=True, allowPlace=True, explore=True, surveyLakes=True, seconds=180)
KIT = dict(stone_pickaxe=1, cobblestone=48, white_wool=2, birch_planks=2, birch_log=1,
           crafting_table=1, stone_axe=1, stick=2, dirt=18, iron_ingot=1, bucket=2)
START = [X+.67, Y, Z+.47]
INITIAL = ["grass_block", "dirt", "dirt"]
SEALED = ["cobblestone", "air", "air"]
SCAFFOLD = {"dirt", "cobblestone"}


# Series 18 at 2262s. No planks, bed, or pre-placed workstation.
BIRCH = dict(birch_log=2, bucket=2, cobblestone=147, cooked_mutton=2, crafting_table=1,
             diorite=1, dirt=23, furnace=1, granite=10, iron_ingot=1, raw_iron=2,
             rotten_flesh=2, stone_axe=1, stone_pickaxe=1, wheat_seeds=2, white_wool=5,
             wildflowers=1, wooden_pickaxe=1)
EQUIPPED = {38: "iron_chestplate", 40: "shield"}


def gear(state, morning):
    check(state["health"] == state["food"] == 20 and not state["dead"]
          and not state["creative"] and state["inWorld"], "Unhealthy survival snapshot")
    want = dict(BIRCH)
    if morning:
        del want["birch_log"]
        want.update(birch_planks=5, white_wool=2)
    contents = Counter()
    worn = {}
    for stack in state["inventory"]:
        item, n, slot = stack["item"].removeprefix("minecraft:"), stack["count"], stack["slot"]
        if 0 <= slot < 36:
            contents[item] += n
        else:
            check(n == 1 and slot not in worn, "Invalid equipment stack")
            worn[slot] = item
    check(dict(contents) == want and worn == EQUIPPED, ("Overnight inventory mismatch", contents, worn))
    return dict(contents=want, worn=worn)


def birch_trial(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    check(not cancelled(), "Interrupted")
    field.reset()
    for cmd in ("gamerule minecraft:advance_time true", "gamerule minecraft:spawn_mobs false",
                "gamerule minecraft:players_sleeping_percentage 100", "weather clear", "difficulty normal"):
        field.cmd(cmd)
    for name, count in BIRCH.items():
        for offset in range(0, count, 64):
            field.give(name, min(64, count-offset))
    field.inventory(BIRCH)
    field.cmd("item replace entity @s armor.chest with minecraft:iron_chestplate")
    field.cmd("item replace entity @s weapon.offhand with minecraft:shield")
    for p in (rest_lab.FOOT, rest_lab.HEAD):
        field.expect(p, "air")
    field.cmd("time set 21100")
    field.ticks(5)
    kit = gear(mq.call("game.get_state", entities=False), False)
    proof = rest_lab.observe(proc, epoch, cancelled, True, POLICY, kit, birch=True)
    morning = gear(mq.call("game.get_state", entities=False), True)
    blocks = mq.ctl("blocks", X-7, Y, Z-7, X+7, Y+2, Z+7)["blocks"]
    placed = {tuple(b[:3]): b[3].removeprefix("minecraft:").split("[")[0] for b in blocks}
    solid = {p: name for p, name in placed.items() if name != "air"}
    head = tuple(proof["head"])
    check(len(solid) == 2 and head in solid and set(solid.values()) == {"white_bed"}
          and all(y == Y and abs(x-head[0])+abs(z-head[2]) <= 1 for x,y,z in solid),
          ("Unexpected morning bed or station", solid))
    audit(proof["cursors"])
    return dict(case="birch", morning=morning, **proof)


def column():
    blocks = mq.ctl("blocks", X-1, Y-4, Z-1, X+1, Y-1, Z+1)["blocks"]
    cells = {tuple(b[:3]): b[3].split("[")[0].removeprefix("minecraft:") for b in blocks}
    for x in range(X-1, X+2):
        for z in range(Z-1, Z+2):
            for d in range(1, 5):
                if (x, z) != (X, Z) or d == 4:
                    expected = "stone" if d == 4 else INITIAL[d-1]
                    check(cells.get((x, Y-d, z)) == expected, ("Wall or footing changed", x, Y-d, z))
    return [cells.get((X, Y-d, Z), "air") for d in (1, 2, 3)]


def setup(proc, epoch):
    field_lab.session(proc, epoch)
    field.reset()
    for cmd in ("gamerule minecraft:advance_time true", "gamerule minecraft:spawn_mobs false",
                "weather clear", f"fill {X-8} {Y-5} {Z-8} {X+8} {Y-4} {Z+8} stone",
                f"fill {X-8} {Y-3} {Z-8} {X+8} {Y-2} {Z+8} dirt",
                f"fill {X-8} {Y-1} {Z-8} {X+8} {Y-1} {Z+8} grass_block",
                f"tp @s {field.xyz(START)} 35 0", "difficulty normal",
                "effect give @s minecraft:hunger 40 59 true"):
        field.cmd(cmd)
    field.until("16 hunger", field.player, lambda p:p["food"]<=16, 40)
    field.cmd("effect clear @s")
    server_food(16)
    field.cmd("damage @s 9.8 minecraft:generic")
    field.ticks(24)
    field.supply(**KIT)
    field.cmd("item replace entity @s armor.chest with minecraft:iron_chestplate")
    field.cmd("item replace entity @s weapon.offhand with minecraft:shield")
    field.server_items("iron_chestplate", 1, slots="armor.chest")
    field.server_items("shield", 1, slots="weapon.offhand")
    check(column() == INITIAL, "Missing initial dirt column")
    field.cmd("time set 22400")
    field.ticks(5)
    emit("fixture", kit=KIT, origin=START, epoch=epoch, goal=POLICY, mobs=False)


def sample(proc, epoch, cancelled, running):
    playing_tick(proc, epoch, cancelled)
    s = mq.call("game.get_state", entities=False)
    c = mq.call("agent.campaign_status")
    check(s["instance"] == field_lab.NAME and s["dimension"] == field_lab.lab.credits.OVERWORLD
          and s["inWorld"] and not s["dead"] and not s["creative"] and s["air"]==300
          and not s["inWater"] and not s["eyeInWater"] and c["active"] is running
          and (not running or (c["current"] == POLICY and not c["creativeSeen"] and c["respawns"]==0
                               and c["sleepingHead"] is None)), "Lost dry solo survival")
    count = sum(i["count"] for i in s["inventory"] if i["item"] == "minecraft:cobblestone")
    row = dict(tick=s["tick"], cursor=s["cursor"], pos=s["position"], hp=s["health"],
               food=s["food"], ground=s["onGround"], cobble=count, column=column(),
               day=c.get("dayTime"), sleep=c.get("canSleepNow"),
               phase=(c.get("bedSupply") or {}).get("status"))
    emit("sample", **row)
    return row


def verify(rows, epoch, page):
    first, last = rows[0], rows[-1]
    check(first["column"] == INITIAL and first["ground"] and math.dist(first["pos"],START)<.03
          and first["food"] == 16 and first["cobble"] == KIT["cobblestone"], "Incorrect departure")
    events = page["events"]
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=last["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1))
          and sum(e["type"]=="campaign_started" for e in events)==1
          and not any(e["type"] in ("player_died","world_left","disconnected","navigation_started")
                      for e in events), "Incomplete or interrupted campaign history")
    active = rows[1:]
    check(active and 22400<=active[0]["day"]<22600 and active[0]["sleep"] is True, "Missing late night")
    previous = first
    for r in rows:
        dt = r["tick"]-previous["tick"]
        x,y,z = r["pos"]
        check(0<=dt<=36 and r["cursor"]>=previous["cursor"] and 10.1<=r["hp"]<=10.3
              and 11<=r["food"]<=16 and Y-3.01<=y<=Y+.35
              and math.hypot(x-X-.5, z-Z-.5)<=.45
              and math.dist(r["pos"],previous["pos"])<=.6*dt+1, ("Discontinuous or unsafe run", r))
        if previous is not first:
            check(abs((r["day"]-previous["day"])%24000-dt)<=8, "Clock jump")
        previous = r
    digging = next((r for r in active if r["phase"]=="cover_digging" and "air" in r["column"]), None)
    inside = [r for r in active if r["phase"]=="cover_waiting"]
    check(digging and inside and digging["tick"]<inside[0]["tick"] and inside[0]["day"]>=22400
          and inside[-1]["day"]<300 and inside[-1]["tick"]-inside[0]["tick"]>=1400,
          "Missing real descent and night wait")
    check(all(r["column"]==SEALED and r["ground"] and abs(r["pos"][1]-Y+3)<.02
              and r["cobble"] == first["cobble"]-1 and r["phase"]=="cover_waiting"
              for r in rows[rows.index(inside[0]):rows.index(inside[-1])+1]), "Unconfirmed roof or exposed wait")
    exit_rows = rows[rows.index(inside[-1])+1:]
    check(all(r["phase"] in ("cover_opening","cover_climbing","cover_returned") for r in exit_rows),
          "Controller abandoned the shaft before landing")
    check(any(r["phase"]=="cover_opening" and 200<=r["day"]<1000 and r["sleep"] is False
              for r in exit_rows) and any(r["phase"]=="cover_climbing" and Y-2.9<r["pos"][1]<Y-.02
              for r in exit_rows), "Missing unseal or upward motion")
    check(last["phase"]=="cover_returned" and last["ground"] and abs(last["pos"][1]-Y)<.02
          and all(b in SCAFFOLD for b in last["column"]) and last["sleep"] is False
          and 200<=last["day"]<1000, "Missing safe landing or refilled shaft")
    return dict(sealedTicks=inside[-1]["tick"]-inside[0]["tick"], startDay=active[0]["day"],
                arrivalDay=last["day"], endColumn=last["column"], landing=last["pos"], health=last["hp"])


def trial(proc, epoch, cancelled):
    setup(proc, epoch)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+165
    while time.monotonic()<deadline:
        time.sleep(.45 if rows[-1]["phase"]=="cover_waiting" and rows[-1]["day"]>300 else .02)
        row = sample(proc, epoch, cancelled, True)
        rows.append(row)
        if len(rows)%6 == 0:
            audit(cursors)
        if row["phase"]=="cover_returned" and row["ground"]:
            break
        check(row["phase"]!="cover_aborted" and row["tick"]-rows[0]["tick"]<2400,
              ("Aborted or stalled cover", row))
    else:
        raise RuntimeError("No autonomous return")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign remained active")
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    audit(cursors)
    return verify(rows, epoch, page)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=("cover", "birch"), default="cover")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(disposable(args.version, lambda:interrupted, scenario=birch_trial if args.case == "birch" else trial)), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
