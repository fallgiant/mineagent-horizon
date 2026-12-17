"""S21 food-scout replay on a supplied disposable FleetLab beach.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 540 -- python3 -B -u tools/qa/beach_forage_lab.py VERSION

Translated 21×12×21 capture, centered spawn, observed item totals and pick
wear. Outside the capture the shore is extended. No prior campaign history,
animals, food targets or movement instructions. Random ticks stay disabled
to retain captured leaf states. Scheduled physics and damage remain active.
"""
import argparse
from collections import Counter
import math
import os
from pathlib import Path
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from forage_bank_lab import pit, stair, field, field_lab, mq, check, emit, audit, playing_tick, require_test
from poplar_bank_lab import stock

ORIGIN = (field.X, 64, field.Z)
PICKS = {2: ("stone_pickaxe", 131, 60), 6: ("wooden_pickaxe", 59, 54), 7: ("iron_pickaxe", 250, 201)}
GEAR = {"armor.chest":"iron_chestplate", "weapon.offhand":"shield"}
BAG = dict(andesite=16, birch_log=2, black_wool=1, bucket=1, cobblestone=116,
           cooked_mutton=1, crafting_table=1, diorite=26, dirt=14, egg=1,
           flint_and_steel=1, granite=50, gravel=1, iron_ingot=1, raw_copper=9,
           stick=2, stone_axe=1, string=1, water_bucket=1)
KIT = Counter(BAG) + Counter(GEAR.values()) + Counter(v[0] for v in PICKS.values())
GOAL = dict(goal="credits", freshWorld=True, autoRespawn=False, autoShelter=True,
            fastStart=True, discardSurplus=True, portalCamp=True, seconds=60)
STATS = dict(bf_hurt="damage_taken", bf_swim="swim_one_cm", bf_wade="walk_on_water_one_cm",
             bf_dive="walk_under_water_one_cm")
LAND = {"sand","dirt","sandstone","gravel","stone","grass_block[snowy=false]","clay"}


def at(x,y,z):
    return ORIGIN[0]+x, ORIGIN[1]+y, ORIGIN[2]+z


def fixture():
    legend, *layers = Path(__file__).with_name("beach_forage_terrain.txt").read_text().strip().split("\n\n")
    mapping = dict(line.split() for line in legend.splitlines())
    cells = {}
    check(len(layers)==12, "Incomplete capture")
    for y, layer in enumerate(layers,-6):
        rows = layer.splitlines()
        check(len(rows)==21 and all(len(r)==21 for r in rows), "Bad beach layer")
        for z,row in enumerate(rows,-10):
            for x,label in enumerate(row,-10):
                if label!=".":
                    cells[at(x,y,z)] = mapping[label]
    check(len(cells)==2576, "Wrong beach cell count")
    return cells


def layout(cells):
    terrain = dict(cells)
    # Continue the nearest slope outside the captured block volume.
    # The outer ring seals the sea without adding a walkable water cover.
    for x in range(-18,19):
        for z in range(-18,19):
            if max(abs(x), abs(z)) <= 10:
                continue
            a,b = (max(-10,min(10,v)) for v in (x,z))
            level = max((y for y in range(-2,6) if cells.get(at(a,y,b)) in LAND), default=-3)
            if level == -3:
                terrain[at(x,-2,z)] = "water[level=0]"
            for y in range(-2,level+1):
                terrain[at(x,y,z)] = "sand"
    yield from pit.boxes(terrain)


def observe():
    rows = mq.ctl("blocks", *at(-10,-6,-10), *at(10,5,10))["blocks"]
    return {tuple(b[:3]):b[3].removeprefix("minecraft:") for b in rows}


def supply():
    for slot,(item,maximum,left) in PICKS.items():
        state = f"{item}[minecraft:damage={maximum-left}]"
        field.cmd(f"item replace entity @s hotbar.{slot} with minecraft:{state}")
        field.server_items(state, 1, slots=f"hotbar.{slot}")
    for slot,item in GEAR.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
        field.server_items(item,1,slots=slot)
    for item,count in BAG.items():
        for n in range(0,count,64):
            field.give(item, min(64,count-n))
        field.server_items(item,count)
    field.ticks()
    state = mq.call("game.get_state", entities=False)
    check(stock(state)==KIT and len({v["slot"] for v in state["inventory"]
                                     if 0<=v["slot"]<36})==23, "Wrong kit or free slots")


def setup(proc, epoch, cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(pit.random_tick_speed()==0, "Cannot retain captured canopy")
    field.cmd("weather clear")
    field.cmd(f"fill {field.xyz(at(-19,-7,-19))} {field.xyz(at(19,11,19))} glass hollow")
    field.cmd(f"fill {field.xyz(at(-18,-6,-18))} {field.xyz(at(18,-3,18))} stone")
    cells = fixture()
    for a,b,state in layout(cells):
        check(not cancelled(), "Interrupted")
        # Preserve paired seagrass and captured leaf distances when the
        # matching neighbour will only be installed in the next box.
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} minecraft:{state} strict")
    field.tp(*ORIGIN)
    field.ticks(15)
    field.cmd("kill @e[type=minecraft:item,distance=..25]")
    field.cmd("clear @s")
    field.cmd("difficulty normal")
    supply()
    for key,name in STATS.items():
        field.cmd(f"scoreboard objectives add {key} minecraft.custom:minecraft.{name}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    playing_tick(proc,epoch,cancelled)
    pit.server_food(20)
    field.expect(ORIGIN,cells[ORIGIN])
    field.expect(at(0,-1,0),"sand")
    seen = observe()
    check(seen==cells, ("Beach mismatch", [(p,cells.get(p),seen.get(p))
          for p in cells.keys()|seen.keys() if cells.get(p)!=seen.get(p)][:8]))
    field_lab.session(proc,epoch)
    check(not mq.call("agent.campaign_status")["active"],"Busy campaign")
    hint = mq.call("agent.progression", **dict(GOAL,goal="dragon",creditsRun=True,pinnedGather=True))["next"]
    emit("fixture", start=ORIGIN, kit=KIT, picks=PICKS, blockCount=len(cells), goal=GOAL, hint=hint,
         centered=True, syntheticApron=True, historyRestored=False, randomTicks=0)
    check(hint["kind"]=="forage", ("Expected food search",hint))


def distance(r):
    return math.hypot(r["pos"][0]-ORIGIN[0],r["pos"][2]-ORIGIN[2])


def escaped(rows):
    last = rows[-1]
    return (last["ground"] and distance(last)>=8 and any(r["ground"] and distance(r)>=6
            and r["tick"]+5<=last["tick"] for r in rows))


def verify(rows,epoch,page):
    first,last = rows[0],rows[-1]
    check(first["pos"]==list(ORIGIN) and first["ground"] and escaped(rows), "No dry exit")
    previous = first
    cells = fixture()
    for row in rows:
        x,y,z = row["pos"]
        dt = row["tick"]-previous["tick"]
        check(0<=dt<=24 and previous["cursor"]<=row["cursor"] and row["hp"]==20
              and row["air"]==300 and not row["wet"] and row["ground"] in (True,False)
              and math.dist(row["pos"],previous["pos"])<=min(4,2+.48*dt)
              and abs(x-ORIGIN[0])<=10 and abs(z-ORIGIN[2])<=10
              and (not row["ground"] or cells.get((x,y-1,z)) in LAND),
              ("Unsafe, unsupported or discontinuous escape",row))
        previous = row
    first_step = next((r for r in rows if r["ground"] and 2<=distance(r)<=5),None)
    check(first_step and first_step["tick"]-first["tick"]<=120
          and last["tick"]-first["tick"]<=240, "Delayed or unobserved departure")
    events = page["events"]
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=last["cursor"]
          and [e["id"] for e in events]==list(range(first["cursor"]+1,page["cursor"]+1))
          and sum(e["type"]=="campaign_started" for e in events)==1
          and not any(e["type"] in ("player_hurt","damage_taken","player_died","world_left",
                      "disconnected","block_mined","block_placed","campaign_ended","stopped")
                      for e in events), "Interrupted history or terrain edit")
    check(any(e["type"]=="mission_ended" and e["id"]<=first_step["cursor"]
              and (e["data"].get("next") or {}).get("kind")=="forage" for e in events),
          "No forage handoff before departure")
    return dict(end=last["pos"],distance=round(distance(last),2),exitTicks=last["tick"]-first["tick"],
                movementTicks=first_step["tick"]-first["tick"],
                strategies=sorted({r["strategy"] for r in rows if r["strategy"]}),
                emergency=any(r["strategy"]=="leave_forage_pocket" for r in rows))


def trial(proc,epoch,cancelled):
    setup(proc,epoch,cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [stair.sample(proc,epoch,cancelled,False)]
    began = time.monotonic()
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    while time.monotonic()-began < 45:
        time.sleep(.04)
        rows.append(stair.sample(proc,epoch,cancelled,True))
        if len(rows)%8==0:
            audit(cursors)
        if escaped(rows) or rows[-1]["tick"]-rows[0]["tick"]>240:
            break
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    audit(cursors)
    field_lab.session(proc,epoch)
    proof = verify(rows,epoch,page)
    check(observe()==fixture(), "Beach changed during escape")
    for key in STATS:
        require_test(f"if score @s {key} matches 0")
    x,y,z = proof["end"]
    field.expect((x,y-1,z),fixture()[x,y-1,z])
    return dict(proof, serverStats=dict.fromkeys(STATS,0), elapsedSeconds=round(time.monotonic()-began,3))


if __name__=="__main__":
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
        proof = stair.run(parser.parse_args().version,lambda:interrupted,scenario=trial)
        emit("verdict",**{k:v for k,v in proof.items() if k not in ("event","supplied","creditsEligible")})
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
