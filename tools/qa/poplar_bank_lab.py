"""Post-combat S19 poplar slope replay on a disposable solo FleetLab copy.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 600 -- python3 -B -u tools/qa/poplar_bank_lab.py VERSION

The translated crop preserves block identities, log axes, shelf mushrooms and
litter states. Leaves persist and an artificial dry apron extends each slope.
The centered start restores health, hunger, picks and stock. It does not
recreate combat, saturation, path history or the original mob population.
The lake budget is disabled to request the observed conventional bank search.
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

from diamond_shore_lab import GOAL, scout
from forage_bank_lab import pit, stair, field, field_lab, mq, check, emit, audit, playing_tick, require_test

ORIGIN = (field.X, 65, field.Z)
START = (field.X + .5, 65, field.Z + .5)
HP = 18.08
LEGEND = dict(zip("sdagciorbyxztuhmnp", (
    "stone", "dirt", "andesite", "grass_block", "coarse_dirt", "diorite",
    "orange_poplar_leaves", "red_poplar_leaves", "yellow_poplar_leaves",
    "poplar_log[axis=x]", "poplar_log[axis=z]", "poplar_log[axis=y]", "short_grass",
    "red_shrub", "shelf_mushroom[age=0,facing=west]", "shelf_mushroom[age=1,facing=west]", "lapis_ore")))
LEGEND.update({f"{4*i+n-1:X}": f"leaf_litter[facing={face},segment_amount={n}]"
               for i, face in enumerate(("north","east","south","west")) for n in range(1,5)})
PICKS = {0: ("stone_pickaxe", 131, 95), 2: ("iron_pickaxe", 250, 141),
         4: ("diamond_pickaxe", 1561, 1025), 9: ("wooden_pickaxe", 59, 56),
         24: ("stone_pickaxe", 131, 3)}
BAG = dict(andesite=64, bucket=1, coal=8, cobbled_deepslate=193, cobblestone=199,
           cooked_chicken=2, crafting_table=1, diorite=43, dirt=63, feather=4,
           flint_and_steel=1, furnace=1, granite=75, gravel=2, leather=1, oak_log=1,
           raw_iron=1, rotten_flesh=4, stone_axe=1, string=1, water_bucket=1, white_wool=2)
KIT = Counter(BAG) + Counter(pit.GEAR.values()) + Counter(p[0] for p in PICKS.values())
# The campaign can legitimately discard excess mined blocks when packing.
ESSENTIAL = {k: KIT[k] for k in (*pit.GEAR.values(), "diamond_pickaxe", "iron_pickaxe",
             "stone_axe", "bucket", "water_bucket", "flint_and_steel", "furnace",
             "crafting_table", "cooked_chicken", "oak_log")}


def at(x, y, z):
    return ORIGIN[0]+x, ORIGIN[1]+y, ORIGIN[2]+z


def fixture():
    layers = Path(__file__).with_name("poplar_bank_terrain.txt").read_text().strip().split("\n\n")
    check(len(layers) == 12, "Wrong poplar height")
    cells = {}
    for dy, layer in enumerate(layers, -6):
        rows = layer.splitlines()
        check(len(rows) == 21 and all(len(r) == 21 for r in rows), "Wrong poplar layer size")
        for dz, row in enumerate(rows, -10):
            for dx, label in enumerate(row, -10):
                if label != ".":
                    cells[at(dx,dy,dz)] = LEGEND[label]
    check(len(cells) == 1708, "Incomplete poplar crop")
    return cells


def layout(cells):
    terrain = dict(cells)
    # Extend the nearest edge's floor instead of adding a wall at the crop.
    soil = {"stone", "andesite", "diorite", "dirt", "grass_block", "coarse_dirt", "lapis_ore"}
    for x in range(-19,20):
        for z in range(-19,20):
            if max(abs(x), abs(z)) <= 10:
                continue
            a,b = (max(-10,min(10,v)) for v in (x,z))
            top = max((y for y in range(-6,6) if cells.get(at(a,y,b)) in soil), default=-7)
            for y in range(-6,top+1):
                terrain[at(x,y,z)] = "stone"
    plants = ("leaf_litter", "short_grass", "shelf_mushroom", "red_shrub")
    for a,b,name in sorted(pit.boxes(terrain), key=lambda box: (box[2].startswith(plants), box[0][1])):
        yield a,b,name + ("[persistent=true]" if name.endswith("_leaves") else "")


def observe():
    def normalize(name):
        state = name.removeprefix("minecraft:")
        if "_leaves" in state:
            check("persistent=true" in state, "Unstable canopy")
            return state.split("[")[0]
        return state.split("[")[0] if state.startswith("grass_block") else state
    rows = mq.ctl("blocks", *at(-10,-6,-10), *at(10,5,10))["blocks"]
    return {tuple(b[:3]): normalize(b[3]) for b in rows}


def stock(state):
    counts = Counter()
    for item in state["inventory"]:
        counts[item["item"].removeprefix("minecraft:")] += item["count"]
    return counts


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
    field.ticks()
    state = mq.call("game.get_state", entities=False)
    check(stock(state) == KIT and len({i["slot"] for i in state["inventory"]
                                       if 0 <= i["slot"] < 36}) == 34, "Incorrect poplar kit")


def setup(proc, epoch, cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    field.cmd(f"fill {field.xyz(at(-20,-8,-20))} {field.xyz(at(20,10,20))} glass hollow")
    field.cmd(f"fill {field.xyz(at(-19,-7,-19))} {field.xyz(at(19,-7,19))} grass_block")
    ticks = pit.random_tick_speed()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(pit.random_tick_speed() == 0, "Could not pause grass spread")
    cells = fixture()
    for a,b,material in layout(cells):
        check(not cancelled(), "Interrupted")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {material}")
    field.tp(*ORIGIN)
    field.ticks(12)
    field.cmd("kill @e[type=minecraft:item,distance=..25]")
    field.cmd("clear @s")
    field.expect(ORIGIN, cells[ORIGIN])
    field.expect(at(0,3,0), "red_poplar_leaves")
    field.expect(at(1,1,0), cells[at(1,1,0)])
    seen = observe()
    check(cells == seen, ("Terrain mismatch", [(p,cells.get(p),seen.get(p))
          for p in cells.keys()|seen.keys() if cells.get(p) != seen.get(p)][:8]))
    field.cmd(f"gamerule minecraft:random_tick_speed {ticks}")
    check(pit.random_tick_speed() == ticks, "Random ticks not restored")
    field.cmd("difficulty normal")
    field.cmd("effect give @s minecraft:hunger 40 59 true")
    field.until("17 hunger", field.player, lambda p:p["food"] <= 17, 40)
    field.cmd("effect clear @s")
    pit.server_food(17)
    field.cmd(f"damage @s {20-HP:.3f} minecraft:generic")
    field.ticks(24)
    require_test("unless data entity @s active_effects[0]")
    supply()
    field_lab.session(proc,epoch)
    check(not mq.call("agent.campaign_status")["active"], "Busy campaign")
    hint = mq.call("agent.progression", **dict(GOAL,goal="dragon",creditsRun=True,pinnedGather=True))["next"]
    emit("fixture", start=START, kit=KIT, picks=PICKS, blockCount=len(cells), goal=GOAL, hint=hint,
         centered=True, syntheticApron=True, combatReplayed=False, historyRestored=False)
    check(scout(hint), ("Expected post-diamond scout",hint))


def sample(proc, epoch, cancelled, running):
    playing_tick(proc, epoch, cancelled)
    state = mq.call("game.get_state", entities=False)
    status = mq.call("agent.campaign_status")
    check(state["instance"] == stair.NAME and state["dimension"] == "minecraft:overworld"
          and state["inWorld"] and not state["dead"] and not state["creative"]
          and status["active"] is running, "Lost survival session")
    current = status.get("current") or {}
    last = status.get("lastResult") or {}
    if running:
        check(status["creativeSeen"] is False and status["respawns"] == 0
              and current.get("goal") == "credits" and current.get("surveyLakes") is False
              and status["stage"] == 0, "Campaign changed")
    inventory = stock(state)
    row = dict(tick=state["tick"], pos=state["position"], hp=state["health"], food=state["food"],
               ground=state["onGround"], wet=state["inWater"] or state["eyeInWater"],
               air=state["air"], cursor=state["cursor"], strategy=last.get("strategy") if running else None,
               target=(last.get("next") or {}).get("lookFor") if running else None,
               kit={name: inventory[name] for name in ESSENTIAL})
    emit("sample", **row)
    return row


def distance(r):
    return math.hypot(r["pos"][0]-START[0], r["pos"][2]-START[2])


def progress(rows):
    # One fleeting edge crossing, a knockback or repeated hops do not count.
    end = rows[-1]
    if not end["ground"] or distance(end) < 10:
        return False
    away = []
    for row in reversed(rows):
        if distance(row) < 8 - 1e-8:
            break
        away.append(row)
    return (len(away) >= 3 and end["tick"] - away[-1]["tick"] >= 15
            and any(r["ground"] and r["tick"]+8 <= end["tick"] for r in away)
            and any(r["ground"] and 2 <= distance(r) <= 7 for r in rows))


def verify(rows, epoch, page):
    first, last = rows[0], rows[-1]
    check(math.dist(first["pos"],START) < .05 and first["ground"] and first["food"] == 17,
          "Wrong post-combat departure")
    prev = first
    for row in rows:
        x,y,z = row["pos"]
        dt = row["tick"] - prev["tick"]
        check(abs(row["hp"]-HP) < .02 and row["air"] == 300 and not row["wet"]
              and 0 <= dt <= 24 and prev["cursor"] <= row["cursor"]
              and math.dist(prev["pos"], row["pos"]) <= min(4, 1+.45*dt)
              and abs(x-START[0]) <= 18 and abs(z-START[2]) <= 18 and -6 <= y-START[1] <= 6,
              ("Unsafe or discontinuous travel", row))
        check(row["kit"] == ESSENTIAL, ("Lost expedition kit",row))
        check(row["target"] in (None, ["obsidian","lava"]), ("Changed search",row))
        prev = row
    check(progress(rows), "No sustained ten-block separation")
    departed = next(r for r in rows if distance(r) >= 2)
    check(departed["tick"]-first["tick"] <= 200 and last["tick"]-first["tick"] <= 500,
          "Delayed exit")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= last["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1,page["cursor"]+1))
          and all(e["type"] not in ("player_hurt","damage_taken","player_died","world_left",
                                    "disconnected","campaign_ended","stopped") for e in events),
          "Interrupted history")
    starts = [e for e in events if e["type"] == "campaign_started"]
    ends = [e for e in events if e["type"] == "mission_ended"]
    check(len(starts) == 1 and starts[0]["data"]["current"].get("goal") == "credits"
          and starts[0]["data"]["current"].get("surveyLakes") is False
          and ends and starts[0]["id"] < ends[0]["id"] <= departed["cursor"]
          and all(e["data"]["goal"] == "dragon" and scout(e["data"].get("next") or {}) for e in ends)
          and all(e["data"]["goal"] == "dragon" for e in events if e["type"] == "mission_started"),
          "Missing or changed autonomous bank search")
    return dict(start=first["pos"], end=last["pos"], displacement=round(distance(last),3),
                movementTicks=departed["tick"]-first["tick"], exitTicks=last["tick"]-first["tick"],
                retained=last["kit"], strategies=sorted({r["strategy"] for r in rows if r["strategy"]}),
                stalls=sum(r["strategy"]=="no_dry_forage_route" for r in rows))


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    began = time.monotonic()
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    # All observations after handoff are passive. Campaign cleanup follows scoring.
    while time.monotonic()-began < GOAL["seconds"]-5:
        time.sleep(.04)
        rows.append(sample(proc,epoch,cancelled,True))
        if len(rows)%8 == 0:
            audit(cursors)
        if progress(rows) or rows[-1]["tick"]-rows[0]["tick"] > 500:
            break
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    emit("history", page=page)
    audit(cursors)
    proof = verify(rows,epoch,page)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    return dict(proof, elapsedSeconds=round(time.monotonic()-began,3))


if __name__=="__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        proof = stair.run(parser.parse_args().version, lambda:interrupted, scenario=trial)
        emit("verdict", **{k:v for k,v in proof.items() if k not in ("event","supplied","creditsEligible")})
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
