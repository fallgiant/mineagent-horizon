"""Translated survival forage stall on a wooded riverbank in disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 480 -- python3 -B -u tools/qa/forage_bank_lab.py VERSION

The starting block is centered. Leaves persist and the 22 submerged grass
cells become water sources. Preserve litter shape, all 34 item totals, four
free slots and known pick wear. No food targets are added. This measures dry
escape and continued scouting, not meal acquisition or credits.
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

import portal_pit_lab as pit
import stair_escape_lab as stair
from stair_escape_lab import field, field_lab, mq, check, emit, audit, playing_tick
from emergency_food_lab import require_test

ORIGIN = (field.X, 63, field.Z)
LEGEND = dict(zip("sd~GagobOJuh", ("stone", "dirt", "water", "grass_block", "sand", "gravel",
                                   "oak_leaves", "birch_leaves", "oak_log", "birch_log",
                                   "andesite", "short_grass")))
LEGEND.update({f"{4*i+n-1:X}": f"leaf_litter[facing={face},segment_amount={n}]"
               for i, face in enumerate(("north","east","south","west")) for n in range(1,5)})
PICKS = {0: ("stone_pickaxe", 131, 6), 4: ("diamond_pickaxe", 1561, 1499),
         9: ("wooden_pickaxe", 59, 56), 12: ("iron_pickaxe", 250, 210)}
BAG = dict(acacia_planks=2, andesite=29, birch_log=1, brown_egg=3, bucket=1, cobbled_deepslate=37,
           cobblestone=225, crafting_table=1, diorite=16, dirt=47, feather=2, flint_and_steel=1,
           furnace=1, granite=22, gravel=11, leaf_litter=19, light_gray_wool=1, obsidian=3,
           rotten_flesh=6, spider_eye=1, stick=1, stone_axe=1, water_bucket=1, wheat_seeds=1, white_wool=2)
POLICY = dict(goal="credits", freshWorld=True, discardSurplus=True, fastStart=True,
              autoRespawn=False, autoShelter=True, surveyLakes=False, seconds=60)


def at(x,y,z):
    return ORIGIN[0]+x, ORIGIN[1]+y, ORIGIN[2]+z


def fixture():
    layers = Path(__file__).with_name("forage_bank_terrain.txt").read_text().strip().split("\n\n")
    check(len(layers) == 12, "Wrong riverbank height")
    cells = {}
    for y, layer in enumerate(layers,-6):
        lines = layer.splitlines()
        check(len(lines) == 21 and all(len(row)==21 for row in lines), "Wrong layer size")
        for z,row in enumerate(lines,-10):
            for x,ch in enumerate(row,-10):
                if ch != ".":
                    cells[at(x,y,z)] = LEGEND[ch]
    check(len(cells) == 3367, "Missing terrain")
    return cells


def layout(cells):
    # Gravity needs all underlying supports. Install the lake only once
    # the banks are solid. Place every plant after its supporting floor.
    def order(box):
        a,_,name = box
        return (2 if name.startswith(("leaf_litter","short_grass")) else int(name=="water"), a[1])
    for a,b,name in sorted(pit.boxes(cells), key=order):
        yield a,b,name + ("[persistent=true]" if name.endswith("_leaves") else "")


def observe():
    blocks = mq.ctl("blocks", *at(-10,-6,-10), *at(10,5,10))["blocks"]
    def normalize(state):
        name = state.removeprefix("minecraft:")
        if name.startswith("leaf_litter"):
            return name
        if name.startswith("water["):
            check(name=="water[level=0]", "Flowing bank")
        return name.split("[")[0]
    return {tuple(b[:3]):normalize(b[3]) for b in blocks}


def kit():
    for i,(name,maximum,left) in PICKS.items():
        slot = f"hotbar.{i}" if i < 9 else f"inventory.{i-9}"
        spec = f"{name}[minecraft:damage={maximum-left}]"
        field.cmd(f"item replace entity @s {slot} with minecraft:{spec}")
        field.server_items(spec, 1, slots=slot)
    for slot,name in pit.GEAR.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{name}")
        field.server_items(name, 1, slots=slot)
    for name,count in BAG.items():
        for n in range(0,count,64):
            field.give(name,min(64,count-n))
        field.server_items(name,count)


def setup(proc, epoch, cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    field.cmd(f"fill {field.xyz(at(-11,-7,-11))} {field.xyz(at(11,12,11))} glass hollow")
    baseline = pit.random_tick_speed()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(pit.random_tick_speed()==0, "Could not pause grass spread")
    cells = fixture()
    for a,b,material in layout(cells):
        check(not cancelled(), "Interrupted")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {material}")
    field.tp(*ORIGIN)
    field.ticks(12)
    field.cmd("kill @e[type=minecraft:item,distance=..18]")
    field.cmd("clear @s")
    kit()
    field.cmd("difficulty normal")
    field.cmd("scoreboard objectives add bank_hurt minecraft.custom:minecraft.damage_taken")
    field.cmd("scoreboard players set @s bank_hurt 0")
    require_test("if score @s bank_hurt matches 0")
    playing_tick(proc, epoch, cancelled)
    pit.server_food(20)
    field.expect(ORIGIN,cells[ORIGIN])
    field.expect(at(0,2,0),"oak_leaves")
    field.expect(at(2,-1,0),"water[level=0]")
    seen = observe()
    check(seen==cells, ("Terrain mismatch", [(p,cells.get(p),seen.get(p)) for p in cells.keys()|seen.keys()
                                              if cells.get(p)!=seen.get(p)][:8]))
    state = mq.call("game.get_state",entities=False)
    check(len({v["slot"] for v in state["inventory"] if 0<=v["slot"]<36})==32, "Expected four free slots")
    field.cmd(f"gamerule minecraft:random_tick_speed {baseline}")
    check(pit.random_tick_speed()==baseline, "Random ticks not restored")
    field_lab.session(proc,epoch)
    check(not mq.call("agent.campaign_status")["active"], "Busy campaign")
    hint = mq.call("agent.progression", **dict(POLICY,goal="dragon",pinnedGather=True))["next"]
    emit("fixture", start=ORIGIN, kit=BAG, picks=PICKS, equipment=pit.GEAR, blockCount=len(cells),
         goal=POLICY, hint=hint)
    check(hint["kind"]=="forage", ("Expected forage decision",hint))


def distance(pos):
    return math.hypot(pos[0]-ORIGIN[0],pos[2]-ORIGIN[2])


def progress(rows):
    # A sprint jump or a back-and-forth shuffle at the pocket mouth
    # cannot satisfy the two distinct grounded milestones.
    contacts = [r for r in rows if r["ground"] and not r["wet"]]
    return (rows[-1]["ground"] and distance(rows[-1]["pos"]) >= 8
            and any(2 <= distance(r["pos"]) <= 6 for r in contacts)
            and any(6 <= distance(r["pos"]) and r["tick"]+5 <= rows[-1]["tick"] for r in contacts))


def verify(rows, epoch, page):
    first,end = rows[0],rows[-1]
    check(first["pos"] == list(ORIGIN) and first["ground"], "Incorrect forage spawn")
    prev = first
    for r in rows:
        x,y,z = r["pos"]
        dt = r["tick"]-prev["tick"]
        check(r["hp"]==20 and r["air"]==300 and not r["wet"] and 0<=dt<=40
              and prev["cursor"]<=r["cursor"] and math.dist(prev["pos"],r["pos"]) <= min(5,2+.48*dt)
              and abs(x-ORIGIN[0])<=10 and abs(z-ORIGIN[2])<=10 and -2<=y-ORIGIN[1]<=7,
              ("Unsafe or discontinuous bank approach",r))
        prev = r
    check(progress(rows), "No sustained dry exit")
    events = page["events"]
    check(page["epoch"]==epoch and not page["truncated"] and page["cursor"]>=end["cursor"]
          and [e["id"] for e in events]==list(range(first["cursor"]+1,page["cursor"]+1))
          and all(e["type"] not in ("player_hurt","damage_taken","player_died","world_left","disconnected")
                  for e in events), "Interrupted forage history")
    first_move = next(r for r in rows if distance(r["pos"])>=2)
    check(any(e["type"]=="mission_ended" and e["id"]<=first_move["cursor"]
              and (e["data"].get("next") or {}).get("kind")=="forage" for e in events),
          "No autonomous forage request before movement")
    return dict(start=first["pos"],end=end["pos"],displacement=round(distance(end["pos"]),2),
                exitTicks=end["tick"]-first["tick"],movementTicks=first_move["tick"]-first["tick"],
                strategies=sorted({r["strategy"] for r in rows if r["strategy"]}),
                stalls=sum(r["strategy"]=="no_dry_forage_route" for r in rows))


def trial(proc,epoch,cancelled):
    setup(proc,epoch,cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [stair.sample(proc,epoch,cancelled,False)]
    began = time.monotonic()
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    while time.monotonic()-began < POLICY["seconds"]-5:
        time.sleep(.04)
        rows.append(stair.sample(proc,epoch,cancelled,True))
        if len(rows)%8==0:
            audit(cursors)
        if progress(rows):
            break
    else:
        raise RuntimeError(("No dry forage progress",rows[-1]))
    elapsed = time.monotonic()-began
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    field_lab.session(proc,epoch)
    audit(cursors)
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    emit("history",page=page)
    proof = verify(rows,epoch,page)
    require_test("if score @s bank_hurt matches 0")
    x,y,z = proof["end"]
    support = observe().get((x,y-1,z))
    check(support in ("grass_block","sand","gravel","dirt","stone","cobblestone","andesite",
                      "cobbled_deepslate","oak_log","birch_log","oak_leaves","birch_leaves"),
          ("Unverified landing",support))
    field.expect((x,y-1,z),support)
    return dict(proof, support=support, serverDamageTenths=0, elapsedSeconds=round(elapsed,3))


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
