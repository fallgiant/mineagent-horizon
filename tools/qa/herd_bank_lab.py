"""Supplied post-respawn bank escape, distant herd and server-confirmed raw pork pickup.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 480 -- python3 -B -u tools/qa/herd_bank_lab.py VERSION

The translated 21x12x21 capture includes the initial stalled stance and
surrounding river, earth and birches. Persistent leaves, water replacing
seagrass and source water replacing four flowing cells stabilize the copy.
The western extension and adult pigs are supplied. Only the shutdown
verdict counts. This is never a credits trial.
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
from emergency_food_lab import require_test
from field import check
from portal_pit_lab import boxes, random_tick_speed, server_food
from poultry_lab import extend
from rest_lab import emit, audit
from stair_escape_lab import run as disposable

ORIGIN = (field.X, 66, field.Z)
KIT = dict(birch_planks=3, crafting_table=1, dirt=1, rotten_flesh=2, wildflowers=1)
GOAL = dict(goal="credits", freshWorld=True, fastStart=True, surveyLakes=True, seconds=150,
            autoShelter=True, autoRespawn=False, allowBreak=True, allowPlace=True)
PIGS = [(-36, -3), (-39, 0), (-37, 3)]
HP = 14.255
STATS = dict(hb_pigs="minecraft.killed:minecraft.pig",
             hb_food="minecraft.picked_up:minecraft.porkchop",
             hb_hurt="minecraft.custom:minecraft.damage_taken")

# Relative layers from y=-6 to +5, increasing z then x. No world identifiers.
LEGEND = {
    "A": "birch_leaves",
    "B": "birch_log",
    "C": "coal_ore",
    "D": "dirt",
    "E": "grass_block",
    "F": "gravel",
    "G": "lapis_ore",
    "H": "sand",
    "I": "short_grass",
    "J": "stone",
    "K": "water",
    "L": "wildflowers[facing=east,flower_amount=1]",
    "M": "wildflowers[facing=east,flower_amount=2]",
    "N": "wildflowers[facing=east,flower_amount=3]",
    "O": "wildflowers[facing=east,flower_amount=4]",
    "P": "wildflowers[facing=north,flower_amount=2]",
    "Q": "wildflowers[facing=north,flower_amount=3]",
    "R": "wildflowers[facing=north,flower_amount=4]",
    "S": "wildflowers[facing=south,flower_amount=2]",
    "T": "wildflowers[facing=south,flower_amount=3]",
    "U": "wildflowers[facing=south,flower_amount=4]",
    "V": "wildflowers[facing=west,flower_amount=2]",
    "W": "wildflowers[facing=west,flower_amount=4]",
}
LAYERS = """
HHKKKKKKKKKKKKKKKKKKK
HHHHHDDKKKKKKKKKKKKKK
JJJJJDDHHKKKKKKKKKKKK
JJJJJJJJHHHDKKKKKKKKK
JJJJJJJJJJJJDJDKKKKKK
JJJJJJJJJJJJJJJKKKKKK
JJJJJJJJJJJJJJJJKKKKK
JJJJJJJJJJJJJJJJKKKKK
JJJJJJJJJJJJJJJJKKKKK
JJJJJJJJJJJJJJJJJKKKK
JJJJJJJJJJJJJJJJJKKKK
JJJJJJJJJJJJJJJJJJKKK
JJJJJJJJJJGJJJJJDDJKK
JJJJJJJJJGJJJJJDDDJJJ
JJJJJJJJJJJJJJJJDDJJJ
JJJJJJJJJJJJJJJDDDDJJ
JJJJJJJJJJJJJJJDDDDJJ
JJJJJJJJJJJJJJJDDDDJJ
JJJJJJJJJJJJJJJDDDDJJ
JJJJJJJJJJJJJJJJDDJJJ
JJJJJJJJJJJJJJJCJJJJJ

KKKKKKKKKKKKKKKKKKKKK
HHHHKKKKKKKKKKKKKKKKK
HHHHDDDKKKKKKKKKKKKKK
HHHHDDHHHHKKKKKKKKKKK
JJJJJJJHHHDDDDKKKKKKK
JJJJJJJJJJJJJDJDDKKKK
JJJJJJJJJJJJJJJJDKKKK
JJJJJJJJJJJJJJJJJKKKK
JJJJJJJJJJJJJJJJJJKKK
JJJJJJJJJJJJJJJJJJJKK
JJJJJJJJJJJJJJJJJJJJK
JJJJJJJJJJJJJJJJJJJJJ
JJJJJJJJJJJJJJJJJJJJJ
JJJJJJJJJJJJJJJJJJJJJ
JJJJJJJJJJJJJJJJJJJJJ
JJJJJJJJJJJJJJJJJJJJJ
JCCJJJJJJJJJJJJJJJJJJ
CCCJJJJJJJJJJJJJJJJJJ
CCJJJJJJJJJJJJJJJJJJJ
CJJJJJJJJJJJJJJJJJJJJ
JJJJJJJJJJJJJJJCJJJJJ

KKKKKKKKKKKKKKKKKKKKK
KKKKKKKKKKKKKKKKKKKKK
HHHHEKKKKKKKKKKKKKKKK
HHHHEEHHKKKKKKKKKKKKK
HHHDDDDHHHEKKKKKKKKKK
HDDDDDDDHDJDEEKKKKKKK
DDDJJJJJDDJJJJKKKKKKK
JJJJJJJJJJJJJJKKKKEED
JJJJJJJJJJJJJJKKKKEEE
JJJJJJJJJJJJJJJJJEEEE
JJJJJJJJJJJJJJJJJJJJJ
JJJJJJJJJJJJJJJJJJJJJ
JJJJJJJJJJJJJJJJJJJJJ
JJJJJJJJJJJJJJJJJJJJJ
CJJJJJJJJJJJJJJJJJJJJ
CCJJJJJJJJJJJJJJJJJJJ
JCCCJJJJJJJJJJJJJJJJJ
CCCJJJJJJJJJJJJJJJJJJ
CCJJJJJJJJJJJJJJJJJJJ
CJJJJJJJJJJJJJJJJJJJJ
JJJJJJJJJJJJJJJJJJJJJ

.....................
.....................
.....................
.....................
HHHEEEE..............
HEEEEEEEHEEE.........
EEEDDDDDEEEEE........
DDDDDDDDDDJJ........B
DDDJJJJJJJJJJ........
JJJJJJJJJJJJJ......I.
JJJJJJJJJJJJJJJ.EEEEE
JJJJJJJJJJJJJJJEEEEEE
JJJJJJJJJJJJJJJEEEEEE
JJJJJJJJJJJJJJJEEDEEE
CJJJJJJJJJJJJJEEEEEEE
CCCCJJJJJJJJJJEEEEEEE
JCCCCJJJJJJJJJJEEEEEE
JJCCJJJJJJJJJJJEEEEEE
JJJJJJJJJJJJJJJJEEEEE
JJJJJJJJJJJJJJJJJJJJE
JJJJJJJJJJJJJJJJJJJJJ

.....................
.....................
.....................
.....................
.....................
..I..I...............
...EEEEE.............
EEEEEEEEEEE.........B
EEEDDDDDDJEE.........
DDDDDDDDDDJJ.........
DDJJJJJJJJJJJJ.......
JJJJJJJJJJJJJEE......
JJJJJJJJJJJJJEE......
JJJJJJJJJJJJJEE..B...
JJJJJJJJJJJJEE.......
JJCCJJJJJJJJEE...R.R.
JJCCJJJJJJJJJEE......
JJCCJJJJJJJJJEEI..S..
JJJJJJJJJJJJJEEE..Q..
JJJJJJJJJJJJJJJEEEDE.
JJJJJJJJJJJJJJJJJEEEE

.....................
.....................
.....................
.....................
.....................
.....................
.....................
...II...............B
...EEEEEEE...........
EEEEEDEEEEEE.........
EEDDDDDDDJEEE........
DDDDDDDDJJEDE.V......
DDDDDDJDJJJEE........
DDDDDDDDJJJEE....B...
DDDDDDDDJJJE.........
JDDDDJJJJJJEO........
JJJJJJJJJJJEE........
JJJJJJJJJJJEE........
JJJJJJJJJJDJE.QL.....
JJJJJJJJJJJJEEE...B..
JJJJJJJJJJJDDEEEET.I.

.....................
.....................
.....................
.....................
.....................
...................AA
...................AA
...................AB
...................AA
.I...B.............AA
..EEEEEEEE...........
EEEEEEEEEE.B.........
EEEEEEEEEEEO.........
DEEEEEDEEEE......B...
EEEEEEEEEEE..........
DEEEEDDDDJE..........
DDDDDDDDJJEQ.........
DDDDDDDDDJE..........
DDDDDDDDDDEDW........
FDDFFJJJJDDEVMU...B..
FFFJJJJJJJDEE........

.....................
.....................
.....................
.....................
...........AAAA......
...........AAA.....AA
...........A......AAA
..................AAB
...................AA
.....B............AAA
...I.................
.I....I.U..B.........
.I......PO...........
B.....BUS.R......B...
.....M.MN............
E....EEEEDO..........
EEEEEEEEEE...........
EEEEEEEEEEU.....AAAA.
EEEEEEEEEE.B....AAAAA
DEEDDDDDDEE.....AABAA
DDDDDDDDDDE.....AAAAA

.....................
.....................
.....................
.....................
............AAAA.....
...........AAAAA.....
...........AABAA....A
...........AAAA....AB
...........AAAA....AA
.....B...............
.....................
...........B...AAAAA.
...............AAAAA.
B.....B........AABAA.
...............AAAAA.
.........B......AAA..
.........T..........A
....Q............AAAA
...........B....AAAAA
E..EEEEEE.......AABAA
EEEEEEEEEE......AAAAA

.....................
.....................
.....................
.....................
.....................
............AAA......
............ABA.....A
............AAA....AA
....................A
.....B...AAAAA.......
.........AAAAA.......
AAA......AABAA..AAA..
AAA......AAAAA.AAAAA.
BAA...B...AAA..AABAA.
AAA............AAAAA.
AAA......B......AAAA.
...................AA
...................AA
...........B.....AAAA
.................ABAA
...............AAAAAA

.....................
.....................
.....................
.....................
.....................
.............A.......
............AAA......
....AAA......A.......
...AAAAA.............
...AABAA..AAAA.......
...AAAAA.AAAAA.......
AAAAAAAAAAABAA.......
AAA.AAAAAAAAAA...AA..
BAA.AABAAAAAA...ABA..
AAA.AAAAAAAA.....A...
AA...AAAABAA.........
.......AAAAA.........
........AAA..........
...........B......A.A
.................AAAA
...............AAAA..

.....................
.....................
.....................
.....................
.....................
.....................
.....................
....AAA..............
...AAAAA.............
...AABAA.............
...AAAAA..AA.........
....AAAA..ABA........
A...AAAAA..AA....A...
BA..AABAAAAA....AAA..
AA..AAAAAAAA.....A...
....AAAAABAA.........
.......AAAAAA........
.......AAAAAAA.......
.........AABAA......A
.........AAAAA.......
..........AAA........
"""


def at(x, y, z):
    return ORIGIN[0]+x, ORIGIN[1]+y, ORIGIN[2]+z


START = at(3, -1, 0)
PEN = f"x={ORIGIN[0]-48},y={ORIGIN[1]-6},z={ORIGIN[2]-10},dx=58,dy=17,dz=20"


def fixture():
    cells = {}
    layers = LAYERS.strip().split("\n\n")
    check(len(layers) == 12, "Wrong layer count")
    for y, layer in enumerate(layers, -6):
        rows = layer.splitlines()
        check(len(rows) == 21 and all(len(r) == 21 for r in rows), "Malformed capture")
        for z, row in enumerate(rows, -10):
            for x, code in enumerate(row, -10):
                if code != ".":
                    cells[at(x,y,z)] = LEGEND[code]
    check(len(cells) == 2687, "Incomplete bank")
    return cells


def layout(cells):
    def order(box):
        a, _, name = box
        return (2 if name.startswith(("short_grass","wildflowers")) else int(name == "water"), a[1])
    for a, b, name in sorted(boxes(cells), key=order):
        yield a, b, name + ("[persistent=true]" if name == "birch_leaves" else "")


def check_terrain(cells):
    blocks = mq.ctl("blocks", *at(-10,-6,-10), *at(10,5,10))["blocks"]
    seen = {}
    for x, y, z, state in blocks:
        name = state.removeprefix("minecraft:")
        if name.startswith("water["):
            check(name == "water[level=0]", "Unexpected flow")
        seen[x,y,z] = name if name.startswith("wildflowers") else name.split("[")[0]
    check(seen == cells, ("Wrong terrain", [(p,cells.get(p),seen.get(p))
          for p in cells.keys()|seen.keys() if cells.get(p) != seen.get(p)][:8]))


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    baseline = random_tick_speed()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(random_tick_speed() == 0, "Unstable terrain setup")
    field.cmd(f"fill {field.xyz(at(-49,-7,-11))} {field.xyz(at(11,12,11))} glass hollow")
    field.cmd(f"fill {field.xyz(at(-48,-6,-10))} {field.xyz(at(-11,-2,10))} dirt")
    field.cmd(f"fill {field.xyz(at(-48,-1,-10))} {field.xyz(at(-11,-1,10))} grass_block")
    cells = fixture()
    commands = 0
    for a, b, name in layout(cells):
        check(not cancelled(), "Interrupted during bank setup")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {name}")
        commands += 1
    field.tp(*START)
    field.ticks(15)
    field.cmd(f"kill @e[type=minecraft:item,{PEN}]")
    field.cmd("clear @s")
    field.ticks()
    check_terrain(cells)
    field.cmd(f"gamerule minecraft:random_tick_speed {baseline}")
    check(random_tick_speed() == baseline, "Failed to restore random ticks")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    field.cmd("difficulty normal")
    field.cmd("effect give @s minecraft:hunger 40 59 true")
    field.until("12 hunger", field.player, lambda p:p["food"]<=12, 40)
    field.cmd("effect clear @s")
    server_food(12)
    # Setup only. Reproduce the depleted health recorded on the original bank.
    field.cmd(f"damage @s {20-HP:.3f} minecraft:generic")
    field.ticks(24)
    require_test("unless data entity @s active_effects[0]")
    field.cmd("item replace entity @s hotbar.6 with minecraft:wooden_pickaxe[minecraft:damage=3]")
    field.cmd("item replace entity @s hotbar.7 with minecraft:stone_pickaxe")
    for name, n in KIT.items():
        field.give(name, n)
    field.inventory(dict(KIT, wooden_pickaxe=1, stone_pickaxe=1))
    field.server_items("wooden_pickaxe[minecraft:damage=3]", 1, slots="hotbar.6")
    field.server_items("stone_pickaxe", 1, slots="hotbar.7")
    field.server_items("porkchop", 0)
    for key, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} {stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    field_lab.session(proc, epoch)
    for dx, dz in PIGS:
        x, y, z = at(dx,0,dz)
        field.expect((x,y-1,z), "grass_block")
        field.cmd(f"summon minecraft:pig {x+.5} {y} {z+.5}")
    field.ticks(4)
    emit("fixture", epoch=epoch, start=START, terrain=len(cells), commands=commands,
         kit=KIT, pigs=PIGS, policy=GOAL)


def sample():
    state = mq.call("game.get_state")
    check(state["inWorld"] and state["player"] == "CourseQA2" and not state["creative"]
          and not state["dead"] and state["dimension"] == "minecraft:overworld", "Lost survival")
    pigs = {e["id"]: e["distance"] for e in state["entities"]
            if e["type"] == "minecraft:pig" and e["health"] and e["health"] > 0 and not e["hostile"]}
    return dict(tick=state["tick"], cursor=state["cursor"], pos=state["position"],
                ground=state["onGround"], wet=state["inWater"] or state["eyeInWater"],
                hp=state["health"], food=state["food"], pigs=pigs,
                pork=sum(i["count"] for i in state["inventory"] if i["item"] == "minecraft:porkchop"))


def check_start(r):
    check(math.dist(r["pos"], [START[0]+.5, START[1], START[2]+.5]) < .1 and r["ground"]
          and abs(r["hp"]-HP) < .01 and r["food"] == 12 and not r["pork"]
          and len(r["pigs"]) == len(PIGS) and min(r["pigs"].values()) > 32, ("Wrong start", r))


def verify(rows, events):
    first, last = rows[0], rows[-1]
    check_start(first)
    previous = first
    progress = False
    for r in rows:
        dt = r["tick"]-previous["tick"]
        x, y, z = r["pos"]
        check(0 <= dt <= 20 and not r["wet"] and r["hp"] >= first["hp"]-.01
              and previous["cursor"] <= r["cursor"] and math.dist(previous["pos"],r["pos"]) <= 1+.5*dt
              and ORIGIN[0]-48 <= x < ORIGIN[0]+11 and abs(z-ORIGIN[2]-.5) < 10.5
              and ORIGIN[1]-6 <= y <= ORIGIN[1]+10, ("Lost safe continuous travel", r))
        progress |= r["ground"] and first["pos"][0]-x >= 16 and r["pork"] == 0
        previous = r
    check(progress and last["pork"] > 0, "No grounded bank exit and distinct pork pickup")
    check([e["id"] for e in events] == list(range(first["cursor"]+1,last["cursor"]+1)),
          "Missing campaign evidence")
    types = [e["type"] for e in events]
    check(types.count("campaign_started") == 1 and not any(t in ("campaign_ended", "damage_taken",
          "player_died", "world_left", "disconnected") for t in types), "Interrupted survival campaign")
    attacked = set()
    for e in events:
        d = e["data"]
        if e["type"] == "combat_technique" and d.get("attack"):
            check(d["targetId"] in first["pigs"] and e["id"] <= last["cursor"], "Unrelated attack")
            attacked.add(d["targetId"])
    check(attacked, "No attack on supplied herd")
    return dict(elapsedTicks=last["tick"]-first["tick"], pork=last["pork"],
                attacked=sorted(attacked), end=last["pos"])


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample()]
    check_start(rows[0])
    emit("start", **rows[0])
    cursor = rows[0]["cursor"]
    events = []
    check(mq.call("agent.campaign_start", **GOAL)["active"], "Campaign refused")
    deadline = time.monotonic()+145
    while time.monotonic() < deadline:
        time.sleep(.15)
        check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME), "Lost client")
        r = sample()
        rows.append(r)
        cursor = extend(events, epoch, cursor, r["cursor"])
        if len(rows)%4 == 0 or r["pork"]:
            status = mq.call("agent.campaign_status")
            check(status["active"] and not status["creativeSeen"] and not status["respawns"], "Interrupted")
            emit("sample", **r, phase=status["phase"])
            audit(cursors)
        if r["pork"]:
            break
    else:
        raise RuntimeError("No pork pickup before timeout")
    check(not mq.call("agent.campaign_cancel")["active"], "Campaign still active")
    field_lab.session(proc, epoch)
    audit(cursors)
    proof = verify(rows, events)
    require_test("if score @s hb_hurt matches 0")
    require_test("if score @s hb_pigs matches 1..")
    require_test(f"if score @s hb_food matches {proof['pork']}")
    field.server_items("porkchop", proof["pork"])
    return dict(**proof, serverKill=True, serverPickup=proof["pork"])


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
