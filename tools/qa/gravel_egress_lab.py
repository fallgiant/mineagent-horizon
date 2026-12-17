"""Supplied replay of the Y39 gravel pocket after crafting an igniter.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 600 -- python3 -B -u tools/qa/gravel_egress_lab.py VERSION

The 17x40x17 crop retains the actual upper exit, water sources and waterlogged
lichen. Surrounding rock and grass are synthetic. Restore reported supplies,
pick wear and armor, centering the player within the captured block. The
credits campaign receives no trail, route hints, supplied lake or timer edits.
"""
import argparse
import math
import os
from pathlib import Path
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from forage_bank_lab import pit, stair, field, field_lab, mq, check, emit, audit, playing_tick, require_test

X,Z = field.X,field.Z
START = [X+.5,39,Z+.5]
LICHEN = "glow_lichen[down=false,east=false,north=false,south=false,up=true,waterlogged=true,west=false]"
LEGEND = dict(zip("sgdaGiv~cCtDbLIBw.", ("stone","granite","dirt","andesite","grass_block",
    "diorite","gravel","water","copper_ore","coal_ore","short_grass","dandelion",
    "cobblestone","lapis_ore","iron_ore","bush",LICHEN,"air")))
PICKS = {4:("stone_pickaxe",131,106), 6:("wooden_pickaxe",59,56)}
BAG = dict(andesite=9, beef=1, bucket=2, cobblestone=75, cooked_beef=2, crafting_table=1,
           dirt=13, flint_and_steel=1, furnace=1, granite=33, gravel=10, leather=1,
           oak_planks=4, stone_axe=1)
GEAR = {"armor.chest":"iron_chestplate", "weapon.offhand":"shield"}
GOAL = dict(goal="credits", freshWorld=True, fastStart=True, autoShelter=True, discardSurplus=True,
            portalCamp=True, autoRespawn=False, allowBreak=True, allowPlace=True,
            speedcast=True, explore=True, surveyLakes=True, seconds=180)


def fixture():
    layers = Path(__file__).with_name("gravel_egress_terrain.txt").read_text().strip().split("\n\n")
    check(len(layers)==40, "Wrong terrain height")
    cells = {}
    for y,layer in enumerate(layers,30):
        rows = layer.splitlines()
        check(len(rows)==17 and all(len(r)==17 for r in rows), "Bad terrain slice")
        for z,row in enumerate(rows,Z-8):
            for x,ch in enumerate(row,X-8):
                if ch != ".":
                    cells[x,y,z] = LEGEND[ch]
    check(len(cells)==9447, "Missing terrain")
    return cells


def layout(cells):
    # Start with stone to Y61. Cut all captured voids before adding liquids.
    changes = {}
    for y in range(30,70):
        for z in range(Z-8,Z+9):
            for x in range(X-8,X+9):
                material = cells.get((x,y,z),"air")
                if material != ("stone" if y<=61 else "air"):
                    changes[x,y,z] = material
    def order(box):
        p,_,name = box
        phase = {"gravel":1,"short_grass":2,"bush":2,"dandelion":2,"water":3,LICHEN:4}
        return phase.get(name,0), p[1]
    return sorted(pit.boxes(changes),key=order)


def observe():
    cells = {}
    for y in range(30,70,10):
        for x,h,z,name in mq.ctl("blocks", X-8,y,Z-8,X+8,y+9,Z+8)["blocks"]:
            name = name.removeprefix("minecraft:")
            if name.startswith("water["):
                check(name=="water[level=0]", "Flowing water in replay")
            cells[x,h,z] = name if name.startswith("glow_lichen") else name.split("[")[0]
    return cells


def supply():
    for slot,(name,maximum,left) in PICKS.items():
        item = f"{name}[minecraft:damage={maximum-left}]"
        field.cmd(f"item replace entity @s hotbar.{slot} with minecraft:{item}")
        field.server_items(item,1,slots=f"hotbar.{slot}")
    for slot,name in GEAR.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{name}")
        field.server_items(name,1,slots=slot)
    for name,count in BAG.items():
        for i in range(0,count,64):
            field.give(name,min(64,count-i))
        field.server_items(name,count)
    field.server_items("water_bucket",0)
    game = mq.call("game.get_state",entities=False)
    check(len({v["slot"] for v in game["inventory"] if 0<=v["slot"]<36})==17,
          "Wrong free space")


def seeker(plan):
    return plan.get("kind")=="scout" and plan.get("seekLake") is True and plan.get("lookFor")==["water"]


def setup(proc,epoch,cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    speed = pit.random_tick_speed()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(pit.random_tick_speed()==0, "Could not suspend grass growth")
    # A solid margin contains water cropped at the northern border.
    for y in (29,45,61):
        field.cmd(f"fill {X-20} {y} {Z-20} {X+20} {min(y+15,61)} {Z+20} stone")
    for y in range(62,114,13):
        field.cmd(f"fill {X-20} {y} {Z-20} {X+20} {min(y+12,113)} {Z+20} air")
    field.cmd(f"fill {X-20} 62 {Z-20} {X+20} 62 {Z+20} grass_block")
    field.cmd(f"fill {X-8} 62 {Z-8} {X+8} 62 {Z+8} air")
    cells = fixture()
    for a,b,name in layout(cells):
        check(not cancelled(), "Interrupted terrain setup")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {name}")
    field.tp(X,39,Z)
    field.ticks(15)
    # Remove the overhead FleetLab spawn platforms within the test area.
    for y in (114,130):
        field.cmd(f"fill {X-20} {y} {Z-20} {X+20} {y+15} {Z+20} air")
    field.cmd("kill @e[type=minecraft:item,distance=..50]")
    field.cmd("clear @s")
    supply()
    field.cmd("difficulty normal")
    field.cmd("scoreboard objectives add pocket_hurt minecraft.custom:minecraft.damage_taken")
    field.cmd("scoreboard players set @s pocket_hurt 0")
    require_test("if score @s pocket_hurt matches 0")
    actual = observe()
    diff = [(p,cells.get(p),actual.get(p)) for p in cells.keys()|actual.keys() if cells.get(p)!=actual.get(p)]
    check(not diff, ("Changed shaft terrain",len(diff),diff[:6]))
    field.cmd(f"gamerule minecraft:random_tick_speed {speed}")
    check(pit.random_tick_speed()==speed, "Random ticks not restored")
    field_lab.session(proc,epoch)
    hint = mq.call("agent.progression", **dict(GOAL,goal="dragon",creditsRun=True,pinnedGather=True))["next"]
    emit("fixture",start=START,kit=BAG,equipment=GEAR,picks=PICKS,blocks=len(cells),hint=hint,goal=GOAL)
    check(seeker(hint), ("Expected a pre-lava water search",hint))
    return cells


def sample(proc,epoch,cancelled,running):
    playing_tick(proc,epoch,cancelled)
    game = mq.call("game.get_state",entities=False)
    status = mq.call("agent.campaign_status")
    check(game["instance"]==stair.NAME and game["dimension"]=="minecraft:overworld" and game["inWorld"]
          and not game["dead"] and not game["creative"] and status["active"] is running
          and (not running or status["creativeSeen"] is False and status["respawns"]==0),
          "Lost survival campaign")
    last = (status.get("lastResult") or {}) if running else {}
    plan = last.get("next") or {}
    row = dict(pos=game["position"], tick=game["tick"], hp=game["health"], ground=game["onGround"],
               air=game["air"], wet=game["inWater"] or game["eyeInWater"], strategy=last.get("strategy"),
               phase=status["phase"], seeking=seeker(plan), lookFor=plan.get("lookFor"),
               legs=status["lakeLegs"] if running else 0, stalls=status["lakeStalls"] if running else 0,
               destination=last.get("destination"))
    emit("sample",**row)
    return row


def surface(r):
    return r["ground"] and 62.95<=r["pos"][1]<=65.05


def progress(rows):
    first = next((r for r in rows if surface(r)),None)
    end = rows[-1]
    return (first is not None and surface(end) and end["seeking"] and end["legs"]>0
            and math.dist(first["pos"],end["pos"])>=4)


def verify(rows,before,after):
    first,prev = rows[0],rows[0]
    check(math.dist(first["pos"],START)<.05 and first["ground"], "Wrong gravel origin")
    for r in rows:
        x,y,z = r["pos"]
        dt = r["tick"]-prev["tick"]
        check(0<=dt<=24 and math.dist(r["pos"],prev["pos"])<=min(5,1+.5*dt)
              and 38.95<=y<=67 and max(abs(x-X),abs(z-Z))<20 and r["air"]==300
              and not r["wet"] and r["hp"]==20, ("Unsafe or discontinuous exit",r))
        check(0<=r["stalls"]<8 and prev["legs"]<=r["legs"]<48, ("Lake budget exhausted",r))
        prev = r
    def wet(cells):
        return {p:b for p,b in cells.items() if b in ("water",LICHEN)}
    check(len(wet(before))==83 and wet(before)==wet(after), "Opened or drained aquifer")
    check(any(r["seeking"] and r["pos"][1]<41 for r in rows)
          and any(r["ground"] and 44<=r["pos"][1]<=58 for r in rows)
          and progress(rows), "Missing continued water search after resurfacing")
    top = next(r for r in rows if surface(r))
    return dict(start=START, surface=top["pos"], end=rows[-1]["pos"], lakeLegs=rows[-1]["legs"],
                peakStalls=max(r["stalls"] for r in rows), exitTicks=top["tick"]-first["tick"],
                elapsedTicks=rows[-1]["tick"]-first["tick"], unchangedWaterCells=83)


def trial(proc,epoch,cancelled):
    cells = setup(proc,epoch,cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    check(mq.call("agent.campaign_start", **GOAL)["active"], "Campaign refused")
    deadline = time.monotonic()+GOAL["seconds"]-5
    while time.monotonic()<deadline:
        time.sleep(.075)
        rows.append(sample(proc,epoch,cancelled,True))
        if len(rows)%8==0:
            audit(cursors)
        if progress(rows) or rows[-1]["stalls"]>=8:
            break
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still active")
    field_lab.session(proc,epoch)
    audit(cursors)
    proof = verify(rows,cells,observe())
    require_test("if score @s pocket_hurt matches 0")
    field.server_items("flint_and_steel",1)
    field.server_items("bucket",2)
    # Verify the exact observed landing even if post-cancel momentum
    # has carried the player onto a different step by the receipt.
    x,y,z = map(math.floor,proof["end"])
    require_test(f"if block {x} {y-1} {z} grass_block")
    return dict(proof, serverDamageTenths=0)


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
