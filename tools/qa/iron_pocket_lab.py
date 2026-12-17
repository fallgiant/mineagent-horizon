"""Disposable O4 iron scout, reconstructed from the 15³ O4-iron1 scan.

python3 -B tools/qa/isolated_lane.py --mib 2336 --seconds 450 -- python3 -B -u tools/qa/iron_pocket_lab.py VERSION

Supplied, never credits evidence. Preserve Y, the fractional start, carried
stock, pick wear and conventional (surveyLakes=false) armor stage. The outer
stone envelope and clearance above the captured mouth are synthetic. No
prior history, mobs, hotbar selection, saturation or camera pose are assumed.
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

from oak_start_lab import (X, Z, audit, boxes, check, emit, extend, field, field_lab,
                           mq, observe, playing_tick, require_test, run, stock)

Y = 59
START = (X+.50224602039542, Y, Z+.69999998807907)
GOAL = dict(goal="credits", freshWorld=True, fastStart=True, autoRespawn=False, autoShelter=True,
            discardSurplus=True, portalCamp=True, allowBreak=True, allowPlace=True,
            surveyLakes=False, explore=True, seconds=120)
GEAR = {"weapon.offhand":"shield", "armor.chest":"iron_chestplate"}
PICKS = {"hotbar.8":("iron_pickaxe",75), "inventory.2":("stone_pickaxe",20),
         "inventory.7":("wooden_pickaxe",3)}
BAG = dict(cobblestone=228, andesite=15, bucket=2, chicken=1, cooked_porkchop=1,
           crafting_table=1, dirt=29, feather=2, flint_and_steel=1, furnace=2,
           granite=12, gravel=4, iron_ingot=5, raw_copper=5, spruce_log=2, stick=2, stone_axe=1)
KIT = dict(BAG, shield=1, iron_chestplate=1, iron_pickaxe=1, stone_pickaxe=1, wooden_pickaxe=1)
SUPPORTS = {"cobblestone", "dirt", "andesite", "granite"}
STATS = dict(ip_hurt="custom:minecraft.damage_taken", ip_stone="mined:minecraft.stone",
             ip_dirt="mined:minecraft.dirt")
BASE, MOUTH, SIDE = (X,Y+1,Z-1), (X,Y+6,Z-1), (X-1,Y+6,Z-1)
PILLAR = [(X,y,Z-1) for y in range(BASE[1],MOUTH[1])]
LOW, HIGH = (X-7,Y-7,Z-7), (X+7,Y+7,Z+7)
LEGEND = dict(s="stone", d="dirt",
              u="glow_lichen[down=false,east=false,north=false,south=false,up=true,waterlogged=false,west=false]",
              w="glow_lichen[down=false,east=false,north=false,south=false,up=false,waterlogged=false,west=true]")
# Bottom five layers are empty. Within each remaining layer, Z then X increase.
LAYERS = (
    (
        "............... ............... ............... ............... ............... "
        "............... ............... ............... ............... ............... "
        "............... ........s...... ......ssss...u. sss...sssss.... ssss.ssssss.... "
    ),
    (
        "............... d.............. d.............. ds............. sss............ "
        "sss...........s ssss..sss.....s ssssssssss....s sssssssssss..ss ssssssssssss.ss "
        "ssssssssssssss. ssssssssssssss. ssssssssssssssw ssssssssssssss. sssssssssssssss "
    ),
    (
        "..sssssssssssss .dsssssssssssss ddsssssssssssss dssssssssssssss sssssssssssssss "
        "sssssssssssssss sssssssssssssss sssssss.sssssss sssssssssssssss sssssssssssssss "
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
    ),
    (
        "..sssssssssssss .ssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
        "sssssssssssddds sssssss.sssdddd sssssss.sssssdd sssssssssssssss sssssssssssssss "
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
    ),
    (
        "..sssssssssssss .ssssssssssssss sssssssssssssss sssssssssssssss sssssssssssddds "
        "ssssssssssddddd sssssss.ssddddd sssssss.sssdddd sssssssssssssdd sssssssssssssss "
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
    ),
    (
        "..sssssssssssss .ssssssssssssss sssssssssssssss sssssssssssssss sssssssssssdddd "
        "ssssssssssddddd .ssssss.ssddddd sssssssssssdddd sssssssssssssdd sssssssssssssss "
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
    ),
    (
        ".ssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
        "sssssssssssdddd ...ssss.sssdddd ssssssssssssddd ssssssssssssssd sssssssssssssss "
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
    ),
    (
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
        "s.sssssssssssss ..sssss.sssssds s.sssssssssssss sssssssssssssss sssssssssssssss "
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
    ),
    (
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
        "sssssssssssssss s.ssss..sssssss s.sssssssssssss s.sssssssssssss sssssssssssssss "
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
    ),
    (
        "ssss.........ss sssss........ss sssss........ss ssssss.......ss sssssss.....sss "
        "sssssssss.sssss sssss...sssssss s.sssssssssssss s.sssssssssssss s.sssssssssssss "
        "sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss sssssssssssssss "
    ),
)


def fixture():
    cells = {}
    for y,layer in enumerate(LAYERS,Y-2):
        rows = layer.split()
        check(len(rows)==15 and all(len(r)==15 for r in rows),"Incomplete pocket rows")
        for z,row in enumerate(rows,Z-7):
            for x,key in enumerate(row,X-7):
                if key!=".":
                    cells[x,y,z] = LEGEND[key]
    check(len(cells)==1875 and len(LAYERS)==10,"Incomplete O4 crop")
    return cells


def scan():
    return {tuple(b[:3]): b[3].removeprefix("minecraft:") for b in mq.ctl("blocks",*LOW,*HIGH)["blocks"]}


def iron(step):
    return (isinstance(step,dict) and step.get("kind")=="scout" and step.get("lookFor")==["iron_ore","deepslate_iron_ore"]
            and step.get("nearbyMatches")==0 and not step.get("seekLake"))


def setup(proc,epoch,cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    field.cmd(f"fill {X-16} 46 {Z-16} {X+16} 74 {Z+16} stone")
    field.cmd(f"fill {field.xyz(LOW)} {X+7} 69 {Z+7} air")
    cells = fixture()
    for i,(a,b,state) in enumerate(boxes(cells)):
        if i%30==0:
            playing_tick(proc,epoch,cancelled)
        cmd = f"setblock {field.xyz(a)}" if a==b else f"fill {field.xyz(a)} {field.xyz(b)}"
        field.cmd(f"{cmd} minecraft:{state} strict")
    field.cmd(f"tp @s {START[0]} {Y} {START[2]}")
    field.ticks(12)
    field.cmd("kill @e[type=minecraft:item,distance=..32]")
    field.cmd("clear @s")
    field.cmd("difficulty normal")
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
    for key,stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    field_lab.session(proc,epoch)
    seen = scan()
    check(seen==cells,("Pocket mismatch",list(cells.items()-seen.items())[:6],list(seen.items()-cells.items())[:6]))
    hint = mq.call("agent.progression",**dict(GOAL,goal="dragon",creditsRun=True,pinnedGather=True))
    emit("fixture",start=START,kit=KIT,goal=GOAL,hint=hint["next"],stage=hint.get("stage"),cells=len(cells))
    check(iron(hint["next"]), "Expected an iron scout, not a water search")


def landed(row):
    return row["ground"] and tuple(map(math.floor,row["pos"]))==SIDE and abs(row["pos"][1]-Y-6)<.02


def verify(rows,events,seen):
    first,last = rows[0],rows[-1]
    check(first["items"]==KIT and first["food"]==20 and first["ground"]
          and math.dist(first["pos"],START)<.04,"Wrong starting pose or supplies")
    check(landed(last) and last["tick"]-first["tick"]<=1800,"Missing timely dry side landing")
    check(sum(e["type"]=="campaign_started" for e in events)==1,"Wrong campaign count")
    missions = [e for e in events if e["type"]=="mission_ended"]
    check(missions and all(iron(e["data"]["next"]) for e in missions),"Wrong live scout")
    plan = missions[0]["data"]["lastPlanSnapshot"]
    check(plan.get("stage") in ("armor","iron") and plan.get("surveyLakes") is False
          and tuple(plan["block"])==(X,Y,Z) and plan.get("onGround") is True,"Wrong native plan")
    check(not any(e["type"] in ("world_left","player_died","damage_taken","player_hurt","disconnected",
                                "block_mined","campaign_ended") for e in events),"Unexpected interruption or cut")
    prev = first
    dispatch = [("rejoin_ore_shaft",BASE), ("shaft_up",PILLAR[4]), ("shaft_up",MOUTH),
                ("change_stair_origin",SIDE)]
    receipts = []
    for r in rows:
        dt = r["tick"]-prev["tick"]
        x,y,z = r["pos"]
        check(0<=dt<=36 and prev["cursor"]<=r["cursor"] and r["hp"]==20 and not r["wet"]
              and math.dist(prev["pos"],r["pos"])<=1+.6*dt and Y-.01<=y<=Y+7.4
              and X-1<=x<X+1 and Z-1<=z<Z+1,"Unsafe or discontinuous escape")
        if dispatch and (r["strategy"],tuple(r["dest"] or []))==dispatch[0]:
            check(r["cursor"]>=missions[0]["id"],"Movement before iron handoff")
            receipts.append((dispatch.pop(0)[0],r["tick"]))
        prev = r
    check(not dispatch,("Missing native stair, pillar or exit dispatch",dispatch))
    blocks = Counter(seen.get(p) for p in PILLAR)
    check(set(blocks)<=SUPPORTS and seen==(fixture() | {p:seen[p] for p in PILLAR}),
          "Unexpected terrain or missing pillar")
    check(Counter(last["items"])+blocks==Counter(KIT),"Unverified block consumption")
    return dict(stage=plan["stage"],ironEvent=missions[0]["id"],actions=receipts,
                ticks=last["tick"]-first["tick"],blocks=dict(blocks),landing=SIDE)


def trial(proc,epoch,cancelled):
    setup(proc,epoch,cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows,events = [],[]

    def sample(active):
        tick,screen = observe(proc,epoch,cancelled)
        status = mq.call("agent.campaign_status")
        state = mq.call("game.get_state",entities=False)
        check(status["active"] is active and state["instance"]==field_lab.NAME
              and not state["dead"] and not state["creative"] and (not active or
              not status["creativeSeen"] and status["respawns"]==0),"Lost survival campaign")
        result = status.get("lastResult") or {}
        row = dict(tick=tick,screen=screen,cursor=state["cursor"],pos=state["position"],
                   hp=state["health"],food=state["food"],ground=state["onGround"],wet=state["inWater"],
                   items=dict(stock(state)),phase=status.get("phase"),strategy=result.get("strategy"),
                   dest=result.get("destination"),next=result.get("next"))
        rows.append(row)
        emit("sample",**row)
        return row

    cursor = sample(False)["cursor"]
    check(mq.call("agent.campaign_start",**GOAL)["active"],"Campaign refused")
    try:
        deadline = time.monotonic()+100
        while time.monotonic()<deadline:
            row = sample(True)
            cursor = extend(events,epoch,cursor,row["cursor"])
            audit(cursors)
            if row["screen"]=="playing" and landed(row):
                break
            check(row["hp"]==20 and not row["wet"] and math.dist(row["pos"],START)<9
                  and row["tick"]-rows[0]["tick"]<=1800,"Unsafe or expired pocket recovery")
            time.sleep(.025)
        else:
            raise RuntimeError("No sustained iron-stage return in 100 seconds")
    finally:
        try:
            check(not mq.call("agent.campaign_cancel")["active"],"Cancellation failed")
        finally:
            audit(cursors)
    playing_tick(proc,epoch,cancelled)
    seen = scan()
    proof = verify(rows,events,seen)
    # Independent integrated-server readback only after cancellation and audit.
    for stat in STATS:
        require_test(f"if score @s {stat} matches 0")
    for p in PILLAR:
        field.expect(p,seen[p])
    for p in [(X,Y-1,Z),(X,Y,Z-1),(X-1,Y+5,Z-1)]:
        field.expect(p,fixture()[p])
    for item in SUPPORTS:
        field.server_items(item,rows[-1]["items"][item])
    return dict(proof,serverVerified=True)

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
