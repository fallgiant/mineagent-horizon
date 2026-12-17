"""Supplied replay of a stalled post-diamond shore survey in disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 480 -- python3 -B -u tools/qa/diamond_shore_lab.py VERSION

Restore the translated 21x12x21 capture at its original height, including
the mined lip. Preserve wildflower states, keep leaves persistent and use
source water for 21 submerged grass cells. A dry apron outside the crop
allows the navigator to choose a distant goal. Disable the initial lake
survey to reproduce its expiration. No history, paths or targets supplied.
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

from forage_bank_lab import ORIGIN, at, pit, stair, field, field_lab, mq, check, emit, audit, playing_tick, require_test

START = (ORIGIN[0]+.75390207138, ORIGIN[1], ORIGIN[2]+.45827561927)
LEGEND = dict(zip("sd~GagbJuhtcpv", ("stone", "dirt", "water", "grass_block", "sand", "gravel",
    "birch_leaves", "birch_log", "andesite", "short_grass", "granite", "cobblestone", "coal_ore", "diorite")))
LEGEND.update({f"{4*i+n-1:X}": f"wildflowers[facing={face},flower_amount={n}]"
               for i, face in enumerate(("north","east","south","west")) for n in range(1,5)})
PICKS = {2: ("iron_pickaxe", 250, 59), 8: ("diamond_pickaxe", 1561, 1478),
         9: ("wooden_pickaxe", 59, 56), 21: ("stone_pickaxe", 131, 3)}
BAG = dict(andesite=10, birch_planks=1, birch_sapling=1, bucket=1, cobbled_deepslate=65,
           cobblestone=273, cooked_chicken=1, cooked_porkchop=1, crafting_table=1, diorite=6,
           dirt=13, egg=1, flint_and_steel=1, furnace=1, granite=80, raw_iron=1, rotten_flesh=2,
           stick=2, stone_axe=1, water_bucket=1, wheat_seeds=2, white_wool=6, wildflowers=1)
GOAL = dict(goal="credits", freshWorld=True, fastStart=True, autoShelter=True, discardSurplus=True,
            portalCamp=True, autoRespawn=False, allowBreak=True, allowPlace=True,
            speedcast=True, explore=True, surveyLakes=False, seconds=60)


def fixture():
    layers = Path(__file__).with_name("diamond_shore_terrain.txt").read_text().strip().split("\n\n")
    check(len(layers) == 12, "Wrong shore height")
    cells = {}
    for y, layer in enumerate(layers,-6):
        lines = layer.splitlines()
        check(len(lines) == 21 and all(len(row)==21 for row in lines), "Wrong shore cross section")
        for z,row in enumerate(lines,-10):
            for x,ch in enumerate(row,-10):
                if ch != ".":
                    cells[at(x,y,z)] = LEGEND[ch]
    check(len(cells) == 3094, "Incomplete shore")
    return cells


def layout(cells):
    def order(box):
        a, _, name = box
        return (2 if name.startswith(("wildflowers","short_grass")) else int(name=="water"), a[1])
    for a,b,name in sorted(pit.boxes(cells), key=order):
        yield a,b,name + ("[persistent=true]" if name.endswith("_leaves") else "")


def observe():
    blocks = mq.ctl("blocks", *at(-10,-6,-10), *at(10,5,10))["blocks"]
    def normalize(state):
        name = state.removeprefix("minecraft:")
        if name.startswith("wildflowers"):
            return name
        if name.startswith("water["):
            check(name == "water[level=0]", "Flowing shore")
        return name.split("[")[0]
    return {tuple(b[:3]):normalize(b[3]) for b in blocks}


def supply():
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
    field.server_items("obsidian",0)
    state = mq.call("game.get_state",entities=False)
    check(len({v["slot"] for v in state["inventory"] if 0<=v["slot"]<36})==33, "Expected three free slots")


def scout(plan):
    return (plan.get("kind") == "scout" and plan.get("lookFor") == ["obsidian","lava"]
            and plan.get("nearbyMatches") == 0 and not plan.get("seekLake"))


def setup(proc, epoch, cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    field.cmd(f"fill {field.xyz(at(-17,-7,-17))} {field.xyz(at(17,12,17))} glass hollow")
    field.cmd(f"fill {field.xyz(at(-16,-6,-16))} {field.xyz(at(16,-1,16))} stone")
    field.cmd(f"fill {field.xyz(at(-10,-6,-10))} {field.xyz(at(10,-1,10))} air")
    ticks = pit.random_tick_speed()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(pit.random_tick_speed()==0, "Could not pause grass spread")
    cells = fixture()
    for a,b,material in layout(cells):
        check(not cancelled(), "Interrupted")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {material}")
    field.cmd(f"tp @s {START[0]} {START[1]} {START[2]}")
    field.ticks(12)
    field.cmd("kill @e[type=minecraft:item,distance=..20]")
    field.cmd("clear @s")
    supply()
    field.cmd("difficulty normal")
    field.cmd("scoreboard objectives add lip_hurt minecraft.custom:minecraft.damage_taken")
    field.cmd("scoreboard players set @s lip_hurt 0")
    require_test("if score @s lip_hurt matches 0")
    playing_tick(proc, epoch, cancelled)
    pit.server_food(20)
    field.expect(at(-1,-1,0),"air")
    field.expect(at(0,-1,0),"grass_block")
    field.expect(at(3,-1,0),"water[level=0]")
    seen = observe()
    check(seen == cells, ("Terrain mismatch", [(p,cells.get(p),seen.get(p)) for p in cells.keys()|seen.keys()
                                               if cells.get(p)!=seen.get(p)][:8]))
    field.cmd(f"gamerule minecraft:random_tick_speed {ticks}")
    check(pit.random_tick_speed()==ticks, "Random ticks not restored")
    field_lab.session(proc,epoch)
    check(not mq.call("agent.campaign_status")["active"], "Busy campaign")
    hint = mq.call("agent.progression", **dict(GOAL,goal="dragon",creditsRun=True,pinnedGather=True))["next"]
    emit("fixture", start=START, kit=BAG, picks=PICKS, equipment=pit.GEAR, blockCount=len(cells),
         goal=GOAL, hint=hint)
    check(scout(hint), ("Expected post-diamond scout",hint))


def sample(proc,epoch,cancelled,running):
    playing_tick(proc,epoch,cancelled)
    state = mq.call("game.get_state",entities=False)
    status = mq.call("agent.campaign_status")
    check(state["instance"]==stair.NAME and state["dimension"]=="minecraft:overworld" and state["inWorld"]
          and not state["dead"] and not state["creative"] and status["active"] is running
          and (not running or status["creativeSeen"] is False and status["respawns"]==0),
          "Lost survival campaign")
    row = dict(tick=state["tick"], pos=state["position"], hp=state["health"], ground=state["onGround"],
               wet=state["inWater"] or state["eyeInWater"], air=state["air"], cursor=state["cursor"],
               strategy=(status.get("lastResult") or {}).get("strategy") if running else None)
    emit("sample",**row)
    return row


def distance(r):
    return math.hypot(r["pos"][0]-START[0],r["pos"][2]-START[2])


def progress(rows):
    end = rows[-1]
    return (end["ground"] and distance(end)>=10
            and any(r["ground"] and 2<=distance(r)<=6 for r in rows)
            and any(r["ground"] and 7<=distance(r)<10 and r["tick"]+4<=end["tick"] for r in rows))


def verify(rows,epoch,page):
    first,last = rows[0],rows[-1]
    check(math.dist(first["pos"],START)<.05 and first["ground"], "Wrong shore departure")
    prev = first
    for r in rows:
        x,y,z = r["pos"]
        dt = r["tick"]-prev["tick"]
        check(r["hp"]==20 and r["air"]==300 and not r["wet"] and 0<=dt<=24
              and prev["cursor"]<=r["cursor"] and math.dist(prev["pos"],r["pos"]) <= min(4,1+.45*dt)
              and abs(x-START[0])<=15 and abs(z-START[2])<=15 and -2<=y-START[1]<=6,
              ("Unsafe or discontinuous movement",r))
        prev = r
    check(progress(rows), "No sustained ten-block dry exit")
    first_move = next(r for r in rows if distance(r)>=2)
    check(first_move["tick"]-first["tick"]<=200 and last["tick"]-first["tick"]<=500, "Delayed exit")
    events = page["events"]
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=last["cursor"]
          and [e["id"] for e in events]==list(range(first["cursor"]+1,page["cursor"]+1))
          and all(e["type"] not in ("player_hurt","damage_taken","player_died","world_left","disconnected")
                  for e in events), "Interrupted shore history")
    check(any(e["type"]=="mission_ended" and e["id"]<=first_move["cursor"]
              and scout(e["data"].get("next") or {}) for e in events),
          "Missing autonomous obsidian search before departure")
    return dict(start=first["pos"],end=last["pos"],displacement=round(distance(last),3),
                exitTicks=last["tick"]-first["tick"],movementTicks=first_move["tick"]-first["tick"],
                strategies=sorted({r["strategy"] for r in rows if r.get("strategy")}),
                stalls=sum(r["strategy"]=="no_dry_forage_route" for r in rows))


def trial(proc,epoch,cancelled):
    setup(proc,epoch,cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    began = time.monotonic()
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    while time.monotonic()-began < GOAL["seconds"]-5:
        time.sleep(.04)
        rows.append(sample(proc,epoch,cancelled,True))
        if len(rows)%8==0:
            audit(cursors)
        if progress(rows) or rows[-1]["tick"]-rows[0]["tick"]>500:
            break
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    field_lab.session(proc,epoch)
    audit(cursors)
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    emit("history",page=page)
    proof = verify(rows,epoch,page)
    require_test("if score @s lip_hurt matches 0")
    x,y,z = map(math.floor, proof["end"])
    support = (x,y-1,z)
    block = mq.ctl("blocks", *support, *support)["blocks"]
    check(len(block)==1 and tuple(block[0][:3])==support, "Missing landing support")
    name = block[0][3].removeprefix("minecraft:").split("[")[0]
    check(name in ("grass_block","sand","gravel","dirt","stone","cobblestone","andesite",
                   "cobbled_deepslate","birch_log","birch_leaves","diorite","granite"), "Unsafe landing")
    field.expect(support,name)
    return dict(proof, support=name, serverDamageTenths=0, elapsedSeconds=round(time.monotonic()-began,3))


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
