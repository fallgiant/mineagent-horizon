"""S22 supplied swamp canopy escape in a disposable solo FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 600 -- python3 -B -u tools/qa/swamp_tree_lab.py VERSION

Add --stone for a longer run through the next pick upgrade. Translated
21x12x21 crop with a synthetic stone subsoil and glass boundary. The start
is centered, without old path memory, mobs or assistance after handoff.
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

from deep_lake_lab import X, Z, audit, check, emit, field, field_lab, mq, playing_tick, require_test, run
from poplar_bank_lab import stock
from portal_pit_lab import boxes, random_tick_speed
from poultry_lab import extend

Y = 66
BAG = dict(crafting_table=1, oak_planks=2, stick=6)
GOAL = dict(goal="credits", freshWorld=True, autoRespawn=False, fastStart=True,
            autoShelter=True, discardSurplus=True, portalCamp=True, seconds=210)
WOOD, STONE = "wooden_pickaxe", "stone_pickaxe"
STATS = dict(st_hit="custom:minecraft.damage_taken", st_logs="mined:minecraft.oak_log",
             st_drop="picked_up:minecraft.oak_log", st_boards="crafted:minecraft.oak_planks",
             st_wood="crafted:minecraft.wooden_pickaxe", st_stone="crafted:minecraft.stone_pickaxe")
LEGEND = dict(zip("ABCDEFGHIJKLMNOPQRSTU", [
    "clay", "dirt", "grass_block[snowy=false]", "lily_pad",
    *(f"oak_leaves[distance={n},persistent=false,waterlogged=false]" for n in range(1,7)),
    "oak_log[axis=y]", "sand", "seagrass", "short_grass",
    "tall_seagrass[half=lower]", "tall_seagrass[half=upper]",
    *("vine[" + ",".join(k+"="+str(k == face).lower() for k in
       ("east","north","south","up","west")) + "]" for face in ("west","south","north","east")),
    "water[level=0]"], strict=True))


def at(x,y,z):
    return (X+x,Y+y,Z+z)


def fixture():
    layers = Path(__file__).with_name("swamp_tree_terrain.txt").read_text().strip().split("\n\n")
    check(len(layers) == 12, "Invalid height")
    cells = {}
    for dy, layer in enumerate(layers, -6):
        rows = layer.splitlines()
        check(len(rows) == 21 and all(len(row) == 21 for row in rows), "Invalid layer")
        for dz, row in enumerate(rows, -10):
            for dx, key in enumerate(row, -10):
                if key != ".":
                    cells[at(dx,dy,dz)] = LEGEND[key]
    check(len(cells) == 1921 and cells[at(0,-1,0)] == LEGEND["E"]
          and cells[at(0,-4,0)] == LEGEND["U"], "Incomplete swamp crop")
    return cells


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    field.cmd(f"fill {field.xyz(at(-11,-13,-11))} {field.xyz(at(11,9,11))} glass hollow")
    field.cmd(f"fill {field.xyz(at(-10,-12,-10))} {field.xyz(at(10,-7,10))} stone")
    ticks = random_tick_speed()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(random_tick_speed() == 0, "Random ticks not paused")
    cells = fixture()
    # Strict placement preserves disconnected vine faces, source levels,
    # both halves of seagrass and the natural nonpersistent canopy.
    for i, (a, b, state) in enumerate(boxes(cells)):
        if i % 30 == 0:
            playing_tick(proc, epoch, cancelled)
        command = f"setblock {field.xyz(a)}" if a == b else f"fill {field.xyz(a)} {field.xyz(b)}"
        field.cmd(f"{command} minecraft:{state} strict")
    field.tp(X,Y,Z)
    field.ticks(10)
    field.cmd("kill @e[type=minecraft:item,distance=..22]")
    field.cmd("clear @s")
    field.supply(**BAG)
    for key, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    field.cmd("difficulty normal")
    field.ticks(6)
    field_lab.session(proc, epoch)
    seen = {tuple(b[:3]): b[3].removeprefix("minecraft:") for b in
            mq.ctl("blocks", *at(-10,-6,-10), *at(10,5,10))["blocks"]}
    check(cells == seen, ("Swamp changed", list(cells.items()-seen.items())[:8],
                         list(seen.items()-cells.items())[:8]))
    field.cmd(f"gamerule minecraft:random_tick_speed {ticks}")
    check(random_tick_speed() == ticks, "Random ticks not restored")
    state = mq.call("game.get_state", entities=False)
    check(state["block"] == [X,Y,Z] and state["onGround"] and state["health"] == state["food"] == 20
          and stock(state) == BAG and not mq.call("agent.campaign_status")["active"], "Invalid tree start")
    emit("fixture", epoch=epoch, start=state["position"], terrain=len(cells), goal=GOAL, kit=BAG)
    return state["cursor"]


def verify(frames, events, stone):
    cells = fixture()
    check(frames and math.dist(frames[0]["position"],at(.5,0,.5)) < .05, "Missing canopy start")
    last = frames[0]
    height = Y
    landing = None
    for i, row in enumerate(frames):
        x,y,z = row["position"]
        check(row["tick"] == frames[0]["tick"]+i and math.dist(last["position"],row["position"]) < 1
              and row["health"] == 20 and not row["effects"] and abs(x-X-.5)<10.5
              and abs(z-Z-.5)<10.5 and Y-11 <= y <= Y+6, "Unsafe or discontinuous route")
        if row["on_ground"]:
            check(height-y <= 3.01, "Unsafe drop")
            height = y
            support = (math.floor(x), round(y)-1, math.floor(z))
            if landing is None and y <= Y-2 and cells.get(support) in ("dirt","sand",LEGEND["C"]):
                landing = row["tick"]
        last = row
    check(landing is not None, "No dry bank landing")
    check(sum(e["type"] == "campaign_started" for e in events) == 1, "Expected one campaign")
    logs, crafts = [], {}
    for event in events:
        t, d = event["type"], event.get("data") or {}
        check(t not in ("damage_taken","player_died","player_hurt","world_left","disconnected"),
              "Interrupted campaign")
        if t == "block_mined" and cells.get(tuple(d["pos"])) == LEGEND["K"]:
            logs.append(event["id"])
        if t == "crafting_completed":
            for gain in d["completed"]:
                item = gain["item"].removeprefix("minecraft:")
                if item in ("oak_planks", WOOD, STONE):
                    check(gain["verifiedGain"] == gain["requestedGain"] > 0
                          and d["cleanupComplete"], "Unverified gain or abandoned station")
                    crafts.setdefault(item, event["id"])
    check(logs and logs[0] < crafts.get("oak_planks", -1) < crafts.get(WOOD, -1)
          and (not stone or crafts[WOOD] < crafts.get(STONE, -1)), ("Missing bootstrap",logs,crafts))
    return dict(bankTicks=landing-frames[0]["tick"], ticks=len(frames)-1,
                logReceipt=logs[0], crafts=crafts, stone=stone)


def trial(proc, epoch, cancelled, stone):
    cursor = setup(proc, epoch, cancelled)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log","events")}
    frames, events = [], []
    target = STONE if stone else WOOD

    def capture(action):
        bridge = mq.call("mineagent.bridge_status", course=action)
        check(bridge["epoch"] == epoch and bridge["instance"] == field_lab.NAME and bridge["inWorld"]
              and isinstance(bridge.get("course"), list), "Lost course")
        for frame in bridge["course"]:
            if frames and frame["tick"] == frames[-1]["tick"]:
                check(frame == frames[-1], "Divergent ticks")
            else:
                frames.append(frame)

    capture("start")
    try:
        check(mq.call("agent.campaign_start", **GOAL)["active"], "Campaign refused")
        deadline = time.monotonic()+195
        while time.monotonic() < deadline:
            playing_tick(proc, epoch, cancelled)
            capture("read")
            status = mq.call("agent.campaign_status")
            state = mq.call("game.get_state", entities=False)
            check(status["active"] and not status["creativeSeen"] and status["respawns"] == 0
                  and not state["inWater"] and not state["dead"], "Unsafe harvest or campaign loss")
            audit(cursors)
            cursor = extend(events, epoch, cursor, state["cursor"])
            bag = stock(state)
            emit("progress", pos=state["block"], phase=status["phase"], log=bag["oak_log"],
                 strategy=(status.get("lastResult") or {}).get("strategy"), pick=bag[target])
            if bag[target] and bag["crafting_table"] and state["onGround"] and any(
                e["type"] == "crafting_completed" and any(
                g["item"] == "minecraft:"+target for g in e["data"]["completed"]) for e in events):
                break
            time.sleep(.08)
        else:
            raise RuntimeError("No verified pick and recovered table within 195 seconds")
    finally:
        mq.call("agent.campaign_cancel")
        capture("read")
        mq.call("mineagent.bridge_status", course="stop")
        audit(cursors)
    playing_tick(proc, epoch, cancelled)
    check(not mq.call("agent.campaign_status")["active"], "Cancellation failed")
    proof = verify(frames, events, stone)
    for name, count in dict(st_hit="0", st_logs="1..", st_drop="1..", st_boards="4..",
                            st_wood="1", st_stone="1" if stone else "0..").items():
        require_test(f"if score @s {name} matches {count}")
    field.server_items(target, 1)
    field.server_items("crafting_table", 1)
    return proof


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--stone", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(run(args.version, lambda: interrupted,
              scenario=lambda *a: trial(*a, stone=args.stone))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
