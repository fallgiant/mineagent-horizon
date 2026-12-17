"""S25 supplied mountain gravel replay. The goal carries no target or route.

python3 -B tools/qa/isolated_lane.py --mib 2336 --seconds 520 -- python3 -B -u tools/qa/litter_gravel_lab.py VERSION

Restore the observed block position, crop, stock, pick wear and food at
880.93 seconds. Center the player and omit previous route memory, mobs
and saturation. Natural gravel RNG, including a first-break flint, applies.
"""
import argparse
import json
import math
import os
from pathlib import Path
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from oak_start_lab import (X, Z, audit, boxes, check, emit, extend, field, field_lab,
                           mq, observe, playing_tick, random_tick_speed, require_test, run, stock)
from scenarios import server_food

Y = 105
START = (X+.5,Y,Z+.5)
BAG = dict(birch_log=3, birch_planks=1, bucket=2, cobblestone=156, cooked_mutton=2,
           crafting_table=1, dirt=13, furnace=1, iron_ingot=1, stone_axe=1, white_wool=1)
GEAR = {"weapon.offhand":"shield", "armor.chest":"iron_chestplate"}
PICKS = {"hotbar.8":("stone_pickaxe",60), "inventory.2":("wooden_pickaxe",3)}
KIT = dict(BAG, shield=1, iron_chestplate=1, stone_pickaxe=1, wooden_pickaxe=1)
GOAL = dict(goal="credits", freshWorld=True, fastStart=True, autoRespawn=False, autoShelter=True,
            discardSurplus=True, portalCamp=True, allowBreak=True, allowPlace=True,
            surveyLakes=True, explore=True, seconds=210)
STATS = dict(lg_hit="custom:minecraft.damage_taken", lg_cut="mined:minecraft.gravel",
             lg_gain="picked_up:minecraft.flint", lg_tool="crafted:minecraft.flint_and_steel")


def fixture():
    legend,*layers = Path(__file__).with_name("litter_gravel_terrain.txt").read_text().strip().split("\n\n")
    blocks = dict(line.split() for line in legend.splitlines())
    check(len(layers)==12,"Incomplete gravel crop")
    cells = {}
    for y,layer in enumerate(layers,Y-6):
        rows = layer.splitlines()
        check(len(rows)==21 and all(len(row)==21 for row in rows),"Incomplete gravel rows")
        for z,row in enumerate(rows,Z-10):
            for x,key in enumerate(row,X-10):
                if key!=".":
                    cells[x,y,z] = blocks[key]
    check(len(cells)==3357 and cells[X,Y,Z]=="leaf_litter[facing=west,segment_amount=3]"
          and sum(b=="gravel" for b in cells.values())==75,"Incomplete gravel or litter")
    return cells


def setup(proc,epoch,cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    speed = random_tick_speed()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(random_tick_speed()==0,"Cannot pause grass growth")
    field.cmd(f"fill {X-15} 94 {Z-15} {X+15} 98 {Z+15} stone")
    field.cmd(f"fill {X-15} 99 {Z-15} {X+15} 122 {Z+15} air")
    cells = fixture()
    for i,(a,b,state) in enumerate(boxes(cells)):
        if i%30==0:
            playing_tick(proc,epoch,cancelled)
        cmd = f"setblock {field.xyz(a)}" if a==b else f"fill {field.xyz(a)} {field.xyz(b)}"
        field.cmd(f"{cmd} minecraft:{state} strict")
    field.tp(X,Y,Z)
    field.ticks(12)
    field.cmd(f"fill {X-15} 123 {Z-15} {X+15} 143 {Z+15} air")
    field.cmd("kill @e[type=minecraft:item,distance=..32]")
    field.cmd("clear @s")
    field.cmd("difficulty normal")
    field.cmd("effect give @s minecraft:hunger 40 59 true")
    field.until("17 hunger",field.player,lambda p:p["food"]<=17,40)
    field.cmd("effect clear @s")
    server_food(17)
    require_test("unless data entity @s active_effects[0]")
    for slot,(item,damage) in PICKS.items():
        spec = f"{item}[minecraft:damage={damage}]"
        field.cmd(f"item replace entity @s {slot} with minecraft:{spec}")
        field.server_items(spec,1,slots=slot)
    for slot,item in GEAR.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
        field.server_items(item,1,slots=slot)
    for item,count in BAG.items():
        for n in range(0,count,64):
            field.give(item,min(64,count-n))
        field.server_items(item,count)
    for item in ("gravel","flint","flint_and_steel","fire_charge"):
        field.server_items(item,0)
    for key,stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    seen = {tuple(b[:3]):b[3].removeprefix("minecraft:") for b in
            mq.ctl("blocks",X-10,Y-6,Z-10,X+10,Y+5,Z+10)["blocks"]}
    check(seen==cells,("Crop mismatch",list(cells.items()-seen.items())[:6],list(seen.items()-cells.items())[:6]))
    field.cmd(f"gamerule minecraft:random_tick_speed {speed}")
    check(random_tick_speed()==speed,"Unrestored random ticks")
    field_lab.session(proc,epoch)
    hint = mq.call("agent.progression",**dict(GOAL,goal="dragon",creditsRun=True,pinnedGather=True))["next"]
    emit("fixture",start=START,kit=KIT,goal=GOAL,hint=hint,cells=len(cells))
    check(gravel_opportunity(hint,cells), ("Expected S25 gravel opportunity",hint))


def gravel_opportunity(hint,cells):
    if hint.get("forFlint") is not True:
        return False
    if hint.get("kind")=="scout":
        return (hint.get("seekLake") is True and hint.get("lookFor")==["gravel"]
                and hint.get("nearbyMatches")==29)
    # Newer clients can reach the seam directly from leaf litter. Require
    # the exact mine order and expected flint gain before accepting that path.
    p = tuple(hint.get("observedAt") or ())
    return (hint.get("kind")=="gather" and hint.get("tool")=="baritone.mine"
            and hint.get("arguments")==dict(blocks=["minecraft:gravel"],quantity=1)
            and cells.get(p)=="gravel" and math.dist(p,(X,Y,Z))<=6
            and hint.get("verify")==[dict(kind="inventory",item="minecraft:flint",count=1)])


def crafted(events):
    return [e["id"] for e in events if e["type"]=="mission_step_verified"
            and e["data"].get("tool")=="crafting.craft"
            and e["data"].get("arguments",{}).get("item")=="minecraft:flint_and_steel"]


def verify(rows,events):
    first,last = rows[0],rows[-1]
    check(first["items"]==KIT and first["food"]==17 and first["ground"]
          and math.dist(first["pos"],START)<.04, "Wrong starting pose or supplies")
    check(sum(e["type"]=="campaign_started" for e in events)==1,"Wrong campaign count")
    prev = first
    for row in rows:
        dt = row["tick"]-prev["tick"]
        check(0<=dt<=36 and row["cursor"]>=prev["cursor"] and row["hp"]==20
              and not row["wet"] and math.dist(row["pos"],prev["pos"])<=1+dt*.6
              and all(abs(a-b)<=10.5 for a,b in zip(row["pos"],START)) and row["pos"][1]>=Y-6,
              ("Unsafe or off-crop movement",row))
        prev = row
    pins, mined = {}, []
    cells = fixture()
    for e in events:
        t,d = e["type"], e.get("data") or {}
        check(t not in ("world_left","player_died","damage_taken","player_hurt","disconnected"),
              "Interrupted campaign")
        if t=="mission_step_started" and d.get("tool")=="baritone.mine":
            p = tuple(d.get("observedAt") or [])
            check(cells.get(p)=="gravel","Unrelated mining order")
            pins[p] = e["id"]
        if t=="block_mined":
            p = tuple(d["pos"])
            check(p in pins and pins[p]<e["id"] and cells.get(p)=="gravel",
                  ("Missing captured seam order",e))
            mined.append((e["id"],p))
    tools = crafted(events)
    check(mined and len(tools)==1 and mined[0][0]<tools[0]<=last["cursor"]
          and last["items"].get("flint_and_steel")==1 and not last["items"].get("iron_ingot")
          and last["screen"]=="playing", "Missing mined seam or verified ignition craft")
    return dict(seam=mined[0][1], minedEvent=mined[0][0], craftEvent=tools[0],
                ticks=last["tick"]-first["tick"], rolls=last["rolls"])


def trial(proc,epoch,cancelled):
    setup(proc,epoch,cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows,events = [],[]

    def sample(active):
        tick,screen = observe(proc,epoch,cancelled)
        state = mq.call("game.get_state",entities=False)
        status = mq.call("agent.campaign_status")
        check(status["active"] is active and state["instance"]==field_lab.NAME
              and not state["dead"] and not state["creative"] and (not active or
              not status["creativeSeen"] and status["respawns"]==0),"Lost survival campaign")
        result = status.get("lastResult") or {}
        row = dict(tick=tick,screen=screen,cursor=state["cursor"],pos=state["position"],
                   hp=state["health"],food=state["food"],ground=state["onGround"],wet=state["inWater"],
                   items=dict(stock(state)),phase=status.get("phase"),strategy=result.get("strategy"),
                   pin=result.get("gravelStair"),rolls=status.get("gravelRolls"))
        rows.append(row)
        emit("sample",**row)
        return row

    cursor = sample(False)["cursor"]
    check(mq.call("agent.campaign_start",**GOAL)["active"],"Campaign refused")
    try:
        deadline = time.monotonic()+195
        while time.monotonic()<deadline:
            row = sample(True)
            cursor = extend(events,epoch,cursor,row["cursor"])
            audit(cursors)
            if row["screen"]=="playing" and row["items"].get("flint_and_steel") and crafted(events):
                break
            check(math.dist(row["pos"],START)<17,"Abandoned captured seam")
            time.sleep(.05)
        else:
            raise RuntimeError("No confirmed ignition craft within 195 seconds")
    finally:
        check(not mq.call("agent.campaign_cancel")["active"],"Cancellation failed")
        audit(cursors)
    proof = verify(rows,events)
    playing_tick(proc,epoch,cancelled)
    for stat,count in (("lg_hit","0"),("lg_cut","1.."),("lg_gain","1.."),("lg_tool","1")):
        require_test(f"if score @s {stat} matches {count}")
    field.server_items("flint_and_steel",1)
    field.server_items("iron_ingot",0)
    return dict(proof,serverFlintPickup=True)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(signum,frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        print(json.dumps(run(parser.parse_args().version,lambda:interrupted,scenario=trial)),flush=True)
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
