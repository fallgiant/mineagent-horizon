"""Disposable S23 oak start. No route or materials supplied to the agent.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 450 -- python3 -B -u tools/qa/oak_start_lab.py VERSION

Default starts at the original spawn offset on a synthetic grass approach.
A closed stone perimeter excludes competing FleetLab trees from the visual
survey. The approach tests target acquisition in an isolated open field.
--contact isolates the logged fractional pose inside tall grass with a
stationary sheep nearby, reproducing the daytime rest interruption condition.
The oak crop is translated. Animals outside it and prior path history are
not recreated. Both variants are supplied and ineligible for credits.
"""
import argparse
import json
import math
import os
from pathlib import Path
import signal
import sys
import time
from collections import Counter

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from swamp_tree_lab import (X, Z, audit, boxes, check, emit, extend, field, field_lab,
                            mq, playing_tick, random_tick_speed, require_test, run, stock)

Y = 72
GOAL = dict(goal="credits", freshWorld=True, fastStart=True, autoRespawn=True, maxRespawns=3,
            autoShelter=True, discardSurplus=True, portalCamp=True, seconds=100)
STATS = dict(os_hit="custom:minecraft.damage_taken", os_mine="mined:minecraft.oak_log",
             os_pick="picked_up:minecraft.oak_log", os_board="crafted:minecraft.oak_planks",
             os_table="crafted:minecraft.crafting_table", os_pickaxe="crafted:minecraft.wooden_pickaxe",
             os_sticks="crafted:minecraft.stick")
LEGEND = dict(zip("ABCDEFGHIJKLMNOPQ", [
    "andesite", "bush", "coal_ore", "dandelion", "dirt", "grass_block[snowy=false]", "gravel",
    *(f"oak_leaves[distance={i},persistent=false,waterlogged=false]" for i in range(1,4)),
    *(f"oak_log[axis={axis}]" for axis in "xyz"), "short_grass", "stone",
    "tall_grass[half=lower]", "tall_grass[half=upper]"], strict=True))


def at(x,y,z):
    return X+x,Y+y,Z+z


def start(contact):
    return at(.27175809065181, 0, .26796360001641) if contact else at(-34.5,0,-26.5)


def fixture():
    layers = Path(__file__).with_name("oak_start_terrain.txt").read_text().strip().split("\n\n")
    check(len(layers) == 12, "Missing oak layers")
    cells = {}
    for dy, layer in enumerate(layers, -6):
        rows = layer.splitlines()
        check(len(rows) == 21 and all(len(row) == 21 for row in rows), "Wrong crop width")
        for dz, row in enumerate(rows, -10):
            for dx, key in enumerate(row, -10):
                if key != ".":
                    cells[at(dx,dy,dz)] = LEGEND[key]
    check(len(cells)==2786 and cells[at(0,0,0)]==LEGEND["P"] and cells[at(0,1,0)]==LEGEND["Q"]
          and cells[at(4,0,0)]==LEGEND["L"], "Incomplete tall grass or oak")
    return cells


def approach_screen():
    # The source world is a forest. Its unrelated crowns can be visible
    # only thirteen blocks north of the synthetic spawn. A 56-block survey
    # at +0.55 slope reaches at most floor(1.62 + 56 * .55) = 32 above
    # the start. Clear existing overhangs as well as blocking outside rays.
    # Each fill stays below the ordinary 32,768-block command limit.
    for y in (8,16,24,32):
        yield (-48,y,-40), (18,min(y+7,33),18), "air"
    for z in (-40,18):
        yield (-48,0,z), (18,33,z), "stone"
    for x in (-48,18):
        yield (x,0,-39), (x,33,17), "stone"


def isolate_approach():
    for low,high,block in approach_screen():
        field.cmd(f"fill {field.xyz(at(*low))} {field.xyz(at(*high))} {block}")
        if block == "stone":
            # Fail closed if the server did not build an entire side.
            field.ticks(3)
            expected = {at(x,y,z) for x in range(low[0],high[0]+1)
                        for y in range(low[1],high[1]+1) for z in range(low[2],high[2]+1)}
            blocks = mq.ctl("blocks", *at(*low), *at(*high))["blocks"]
            seen = {tuple(b[:3]) for b in blocks if b[3]=="minecraft:stone"}
            check(seen == expected, ("Incomplete visual barrier",low,high,len(seen)))


def setup(proc, epoch, cancelled, contact):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("weather clear")
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd(f"forceload add {X-48} {Z-40} {X+18} {Z+18}")
    field.ticks(12)
    for low,high,block in [((-48,-8,-40),(18,-2,18),"stone"),
                           ((-48,-1,-40),(18,-1,18),"grass_block"),
                           ((-48,0,-40),(18,7,18),"air"),
                           ((-10,-6,-10),(10,5,10),"air")]:
        field.cmd(f"fill {field.xyz(at(*low))} {field.xyz(at(*high))} {block}")
    if not contact:
        isolate_approach()
    ticks = random_tick_speed()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(random_tick_speed() == 0, "Cannot freeze terrain setup")
    cells = fixture()
    for i, (a,b,state) in enumerate(boxes(cells)):
        if i % 30 == 0:
            playing_tick(proc,epoch,cancelled)
        cmd = f"setblock {field.xyz(a)}" if a == b else f"fill {field.xyz(a)} {field.xyz(b)}"
        field.cmd(f"{cmd} minecraft:{state} strict")
    field.cmd(f"kill @e[type=minecraft:item,x={X-48},y={Y-8},z={Z-40},dx=66,dy=16,dz=58]")
    field.cmd("clear @s")
    field.cmd("difficulty normal")
    for key,stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    # Use the original nearest flock distance on approach, plus a
    # separate close pass beside the player for the rest check.
    for dx,dz in [(-2,0) if contact else (-7,-2), (-8,-4), (-8,-6), (-9,-7)]:
        field.cmd(f"summon minecraft:sheep {X+dx+.5} {Y} {Z+dz+.5} "
                  "{NoAI:1b,PersistenceRequired:1b,Color:0b}")
    field.cmd("time set 1481" if contact else "time set 134")
    pos = start(contact)
    field.cmd(f"tp @s {pos[0]} {pos[1]} {pos[2]}" +
              (" -86.4405517578125 -26.70315170288086" if contact else ""))
    field.ticks(12)
    field_lab.session(proc, epoch)
    seen = {tuple(b[:3]): b[3].removeprefix("minecraft:") for b in
            mq.ctl("blocks", *at(-10,-6,-10), *at(10,5,10))["blocks"]}
    check(seen == cells, ("Terrain mismatch", list(cells.items()-seen.items())[:6],
                           list(seen.items()-cells.items())[:6]))
    field.cmd(f"gamerule minecraft:random_tick_speed {ticks}")
    check(random_tick_speed()==ticks, "Unrestored random ticks")
    field.cmd(f"forceload remove {X-48} {Z-40} {X+18} {Z+18}")
    field.inventory({})
    state = mq.call("game.get_state")
    sheep = [e["pos"] for e in state["entities"] if e["type"] == "minecraft:sheep"]
    check(math.dist(state["position"],pos)<.03 and state["onGround"] and not state["inventory"]
          and state["food"] == state["health"] == 20 and not mq.call("agent.campaign_status")["active"],
          "Wrong empty survival start")
    if contact:
        check(len(sheep)==4 and min(math.dist(q,pos) for q in sheep)<4, "No close sheep")
    emit("fixture", contact=contact, start=pos, goal=GOAL, cells=len(cells), sheep=sheep,
         emptyInventory=True, syntheticApproach=True, stationarySheep=True, screenedApproach=not contact)
    return state["cursor"]


def pauses(events):
    return [e["id"] for e in events if e["type"]=="mission_ended"
            and e["data"].get("phase")=="prepare_rest"]


def observe(proc, epoch, cancelled):
    # Monitor open inventory screens as well as playing frames. Blocking
    # until a menu closes can hide a whole craft and leave a gap in safety
    # evidence. Preserve the disposable session and survival checks.
    check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME), "Lost field client")
    host = mq.ctl("state", instance=field_lab.NAME, timeout=5)
    server = mq.ctl("status", instance=field_lab.NAME, timeout=5)["server"]
    bridge = mq.call("mineagent.bridge_status", instance=field_lab.NAME, timeout=5)
    check(host["screen"] in ("playing","inventory") and host["world"] == field_lab.WORLD
          and host["dimension"] == server["dimension"] == field_lab.lab.credits.OVERWORLD
          and server["address"] == "local" and server["players"] == ["CourseQA2"]
          and server["name"] == bridge["player"] == "CourseQA2"
          and bridge["instance"] == field_lab.NAME and bridge["inWorld"] is True
          and epoch and bridge["epoch"] == epoch and host["gamemode"] == "survival"
          and host["player"]["health"] > 0, "Lost oak survival session")
    return host["ticks"], host["screen"]


def settled(row, events):
    # The next recipe may already have started when the observer sees
    # six boards. Never cancel a live craft to preserve that count.
    if row["screen"] != "playing" or row["job"] or row["phase"] == "crafting":
        return False
    last_order = last_receipt = 0
    products = set()
    for e in events:
        if e["type"] == "mission_step_started" and e["data"].get("tool") == "crafting.craft":
            last_order = e["id"]
        if e["type"] == "crafting_completed" and e["data"]["cleanupComplete"]:
            last_receipt = e["id"]
            products.update(g["item"] for g in e["data"]["completed"])
    items = row["items"]
    return (last_receipt > last_order and "minecraft:oak_planks" in products
            and (row["phase"] == "gathering" and items.get("oak_planks",0) >= 4
                 or "minecraft:wooden_pickaxe" in products
                 and items.get("wooden_pickaxe") == items.get("crafting_table") == 1))


def verify(rows, events, contact):
    cells = fixture()
    check(rows and math.dist(rows[0]["pos"],start(contact))<.03 and not rows[0]["items"],
          "Missing empty start")
    check(sum(e["type"]=="campaign_started" for e in events)==1, "Campaign restarted")
    previous = rows[0]
    for row in rows:
        dt = row["tick"]-previous["tick"]
        check(0<=dt<=35 and math.dist(row["pos"], previous["pos"])<=dt*.6+1
              and row["hp"]==20 and row["food"]>=16 and row["day"]<10500
              and not row["wet"] and not row["sleep"], "Unsafe or discontinuous replay")
        previous = row
    rest = pauses(events)
    check(len(rest)<=1, ("Repeated prepare_rest before boards", rest))
    logs, attempts, boards = [], Counter(), None
    gains = Counter()
    for e in events:
        t,d = e["type"],e.get("data") or {}
        check(t not in ("world_left","player_died","damage_taken","player_hurt","disconnected"),
              "Interrupted campaign")
        if t == "mission_step_started" and d.get("tool") == "baritone.mine":
            p = tuple(d.get("observedAt") or [])
            if cells.get(p,"").startswith("oak_log"):
                attempts[p] += 1
                check(attempts[p]<=3, ("Repeated oak pin",p))
        if t == "block_mined":
            p = tuple(d["pos"])
            check(cells.get(p,"").startswith("oak_log"), ("Off-fixture acquisition",p))
            check(attempts[p] and p not in logs, ("Missing oak order",p))
            logs.append(p)
        if t == "crafting_completed":
            for g in d["completed"]:
                item = g["item"].removeprefix("minecraft:")
                check(item in ("oak_planks","crafting_table","stick","wooden_pickaxe")
                      and g["verifiedGain"] == g["requestedGain"] > 0 and d["cleanupComplete"],
                      ("Unaccounted recipe or incomplete cleanup",e))
                gains[item] += g["verifiedGain"]
                if g["item"]=="minecraft:oak_planks":
                    check(logs and g["verifiedGain"] == g["requestedGain"] >= 4 and d["cleanupComplete"],
                          "Missing gathered oak or plank receipt")
                    boards = e["id"]
    end = rows[-1]
    check(settled(end, events), "Open craft or missing plank gain")
    items = end["items"]
    # Vanilla oak is the only wood in the verified harvest. If a pick
    # consumed boards before the next sample, account for every board and
    # independently verify each product against the server after stopping.
    spent = 4*gains["crafting_table"] + 2*(gains["stick"]//4) + 3*gains["wooden_pickaxe"]
    check(boards and gains["stick"]%4 == gains["oak_planks"]%4 == 0
          and gains["oak_planks"] <= 4*len(logs)
          and gains["oak_planks"] == items.get("oak_planks",0)+spent
          and all(items.get(item,0) == gains[item] for item in ("wooden_pickaxe","crafting_table"))
          and items.get("stick",0) >= gains["stick"] - 2*gains["wooden_pickaxe"],
          ("Unbalanced oak receipts",gains,items))
    return dict(contact=contact, restHandoffs=rest, cutLogs=logs, plankReceipt=boards, crafted=dict(gains),
                ticks=rows[-1]["tick"]-rows[0]["tick"])


def trial(proc,epoch,cancelled,contact):
    cursor = setup(proc,epoch,cancelled,contact)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows, events = [], []

    def snapshot(active):
        tick, screen = observe(proc, epoch, cancelled)
        state = mq.call("game.get_state",entities=False)
        status = mq.call("agent.campaign_status")
        check(status["active"] is active and state["instance"]==field_lab.NAME and not state["dead"]
              and not state["creative"] and (not active or
              not status["creativeSeen"] and status["respawns"]==0), "Lost survival campaign")
        row = dict(tick=tick, screen=screen, job=(status.get("mission") or {}).get("job"),
                   pos=state["position"], hp=state["health"], food=state["food"],
                   day=status["dayTime"] if active else 0, wet=state["inWater"], sleep=status.get("sleepingHead"),
                   items=dict(stock(state)), phase=status.get("phase"),
                   strategy=(status.get("lastResult") or {}).get("strategy"),
                   destination=(status.get("lastResult") or {}).get("destination"),
                   surfaceWalk=(status.get("lastResult") or {}).get("surfaceWalk"))
        rows.append(row)
        emit("sample", **row)
        return state["cursor"]

    snapshot(False)
    check(mq.call("agent.campaign_start",**GOAL)["active"], "Campaign refused")
    try:
        deadline = time.monotonic()+90
        while time.monotonic()<deadline:
            previous = len(events)
            cursor = extend(events, epoch, cursor, snapshot(True))
            for event in events[previous:]:
                if event["type"] in ("block_mined", "crafting_completed"):
                    emit("oak_receipt", record=event)
            audit(cursors)
            check(len(pauses(events))<=1, ("Repeated prepare_rest",pauses(events)))
            if settled(rows[-1], events):
                break
            time.sleep(.05)
        else:
            raise RuntimeError("No verified planks within 90 seconds")
    finally:
        check(not mq.call("agent.campaign_cancel")["active"], "Campaign cancellation failed")
        audit(cursors)
    playing_tick(proc,epoch,cancelled)
    proof = verify(rows,events,contact)
    for key,count in (("os_hit","0"),("os_mine","1.."),("os_pick","1.."),("os_board","4..")):
        require_test(f"if score @s {key} matches {count}")
    for stat, item in (("os_board","oak_planks"), ("os_table","crafting_table"),
                       ("os_pickaxe","wooden_pickaxe"), ("os_sticks","stick")):
        require_test(f"if score @s {stat} matches {proof['crafted'].get(item,0)}")
        field.server_items(item, rows[-1]["items"].get(item,0))
    return proof


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--contact", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(run(args.version, lambda: interrupted,
              scenario=lambda *a: trial(*a, contact=args.contact))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
