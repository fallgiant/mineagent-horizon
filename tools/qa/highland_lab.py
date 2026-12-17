"""Scout from a supplied highland start to timber on a disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 600 -- python3 -B -u tools/qa/highland_lab.py VERSION --case ridge

Repeat with --case summit. The central 21x12x21 cells come from two series
17 captures. Elevation, outlying slopes, trees and cave floors are supplied.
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

from portal_pit_lab import boxes
from worn_stair_lab import X, Z, audit, check, emit, field, field_lab, mq, playing_tick, run

Y = 155
LEGEND = dict(zip("#ps+crig!", ("stone", "packed_ice", "snow_block", "snow[layers=1]",
                                "coal_ore", "iron_ore", "ice", "gravel", "powder_snow")))
DROP = {"ridge": 2, "summit": 6}
TREES = [(-20, 61), (-10, 64), (0, 66), (10, 64), (20, 61)]
CAVES = [(5, -7, -5), (-3, -10, -11)]
POLICY = dict(goal="credits", freshWorld=True, fastStart=True, explore=True,
              allowBreak=True, allowPlace=True, surveyLakes=True, autoRespawn=False,
              autoShelter=True, discardSurplus=True, seconds=150)


def at(x, y, z):
    return X+x, Y+y, Z+z


def crop(case):
    layers = Path(__file__).with_name(f"highland_{case}_terrain.txt").read_text().strip().split("\n\n")
    check(len(layers) == 12, "Missing terrain")
    cells = {}
    for y, layer in enumerate(layers, -6):
        rows = layer.splitlines()
        check(len(rows) == 21 and all(len(r) == 21 for r in rows), "Invalid terrain shape")
        for z, row in enumerate(rows, -10):
            for x, char in enumerate(row, -10):
                if char != ".":
                    cells[at(x, y, z)] = LEGEND[char]
    check(len(cells) == {"ridge": 3866, "summit": 1797}[case], "Incomplete terrain")
    return cells


def base(case):
    return -DROP[case]-16


def logs(case):
    return {at(x, base(case)+h, z) for x, z in TREES for h in range(5)}


def slopes(case):
    # Closed rock beneath both starts. Wide shoulders and a rising back
    # ridge leave room for wrong bearings. The far side descends to a grove.
    yield (-25, -12, -20), (25, -7, 10), "stone"
    yield (-25, -6, -20), (25, 3, -11), "stone"
    yield (-25, 4, -20), (25, 5, -11), "snow_block"
    for x in (-25, 11):
        yield (x, -6, -10), (x+14, -2, 10), "stone"
        yield (x, -1, -10), (x+14, 0, 6), "snow_block"
        yield (x, 1, -10), (x+14, 2, -5), "snow_block"
    for i in range(16):
        z, y = 11+i*3, -DROP[case]-i
        yield (-25, y-10, z), (25, y-2, z+2), "stone"
        yield (-25, y-1, z), (25, y-1, z+2), "snow_block"
        if i < 8:
            yield (-8, y-3, z), (7, y-1, z+2), "packed_ice"
        if i % 3 == 1:
            yield (8, y-1, z), (17, y-1, z+2), "stone"
        if i in (4, 5):
            yield (-15, y-7, z), (-11, y-1, z+2), "air"
            yield (11, y-2, z), (14, y-1, z+2), "powder_snow"
        else:
            yield (-23, y, z), (-17, y, z+2), "snow[layers=1]"
    y = base(case)
    yield (-25, y-6, 59), (25, y-2, 75), "dirt"
    yield (-25, y-1, 59), (25, y-1, 75), "grass_block"
    for x, z in TREES:
        yield (x-2, y+3, z-2), (x+2, y+3, z+2), "spruce_leaves[persistent=true]"
        yield (x-1, y+4, z-1), (x+1, y+4, z+1), "spruce_leaves[persistent=true]"
        yield (x, y+5, z), (x, y+5, z), "spruce_leaves[persistent=true]"
        yield (x, y, z), (x, y+4, z), "spruce_log"
    if case == "summit":
        for x, y, z in CAVES:
            yield (x, y, z), (x, y+1, z), "air"


def clearance():
    # FleetLab contains old stone courses and flowing water above spawn.
    # Replace fluids and their sources before opening the air volume. Leave
    # the reset platform and player at Y124 intact until the final teleport.
    for name in ("stone", "air"):
        for y in range(-29, 16, 5):
            yield (-27, y, -22), (27, y+4, 77), name


def setup(proc, epoch, cancelled, case):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    region = f"{X-27} {Z-22} {X+27} {Z+77}"
    field.cmd("forceload add "+region)
    field.ticks(10)
    cells = crop(case)
    commands = [(at(*a), at(*b), name) for a, b, name in (*clearance(), *slopes(case))]
    commands.extend(boxes(cells))
    for n, (a, b, name) in enumerate(commands):
        if n % 40 == 0:
            playing_tick(proc, epoch, cancelled)
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} minecraft:{name}")
    for x, z in TREES:
        field.expect(at(x, base(case), z), "spruce_log")
    field.cmd(f"kill @e[type=minecraft:item,x={X-27},y={Y-29},z={Z-22},dx=54,dy=45,dz=99]")
    field.tp(*at(0, 0, 0))
    field.cmd("difficulty normal")
    if case == "summit":
        for x, y, z in CAVES:
            field.cmd(f"summon minecraft:creeper {field.xyz(at(x+.5, y, z+.5))} "
                      "{NoAI:1b,PersistenceRequired:1b}")
    field.cmd("forceload remove "+region)
    field.ticks(15)
    seen = {tuple(b[:3]): b[3].removeprefix("minecraft:") for b in
            mq.ctl("blocks", *at(-10, -6, -10), *at(10, 5, 10))["blocks"]}
    check(seen == cells, ("Changed terrain", list(cells.items()-seen.items())[:8],
                          list(seen.items()-cells.items())[:8]))
    field.inventory({})
    state = mq.call("game.get_state")
    mobs = [e for e in state["entities"] if e["hostile"]]
    expected = CAVES if case == "summit" else []
    check(len(mobs) == len(expected) and all(any(e["type"] == "minecraft:creeper" and
          math.dist(e["pos"], at(x+.5, y, z+.5)) < .1 for e in mobs) for x, y, z in expected),
          ("Missing cave encounter", mobs))
    check(state["block"] == list(at(0, 0, 0)) and state["onGround"] and state["health"] == 20
          and not state["inventory"], "Wrong handoff")
    emit("fixture", case=case, policy=POLICY, start=state["block"], mobs=mobs, blocks=len(cells),
         trees=TREES, landingY=Y+base(case), commands=len(commands))


def verify(case, frames, events):
    check(frames and math.dist(frames[0]["position"], at(.5, 0, .5)) < .05,
          "Missing ridge start")
    check(all(b["tick"] == a["tick"]+1 and math.dist(a["position"], b["position"]) < 1.
              for a, b in zip(frames, frames[1:])), "Discontinuous movement")
    powder = {p for p, b in crop(case).items() if b == "powder_snow"}
    last_ground = Y
    for row in frames:
        x, y, z = row["position"]
        check(row["health"] == 20 and not row["effects"] and abs(x-X-.5) < 25
              and Z-20 <= z < Z+76 and Y+base(case) <= y < Y+10,
              "Unsafe or off-course movement")
        check(not any((math.floor(x), math.floor(y)+h, math.floor(z)) in powder for h in (0, 1)),
              "Entered summit powder")
        if 23 <= z-Z < 29:
            check(not (-15 <= x-X < -10 or 11 <= x-X < 15), "Crossed cliff or powder")
        if row["on_ground"]:
            check(last_ground-y <= 3, "Dropped off cliff")
            last_ground = y
    check(last_ground == Y+base(case) and frames[-1]["position"][2] >= Z+57
          and frames[-1]["tick"]-frames[0]["tick"] <= 2600, "Did not reach the grove in time")
    scouts, pin, cut = [], None, None
    harvested, verified, converted = [], False, False
    for e in events:
        kind, d = e["type"], e.get("data") or {}
        check(kind not in ("damage_taken", "player_died", "world_left", "disconnected"),
              "Interrupted campaign")
        if kind == "mission_ended":
            nxt = d.get("next") or {}
            if nxt.get("kind") == "scout" and "spruce_log" in (nxt.get("lookFor") or []):
                scouts.append((e["id"], d["lastPlanSnapshot"]["block"]))
        # The first log can be made into planks between status polls.
        # Require both inventory verification and completed conversion
        # before accepting a new pin. An unpaired second break still fails.
        if kind == "mission_step_verified" and d.get("tool") == "baritone.mine" and cut:
            verified = tuple(d.get("observedAt") or []) == cut[1]
        if kind == "crafting_completed" and verified:
            converted |= any(v.get("item") == "minecraft:spruce_planks" and v.get("verifiedGain") == 4
                             for v in d.get("completed", []))
        if kind == "mission_step_started" and d.get("tool") == "baritone.mine":
            if pin:
                check(cut and verified and converted, "Unverified previous spruce harvest")
            cut, verified, converted = None, False, False
            pin = (e["id"], tuple(d.get("observedAt") or []))
            check(pin[1] in logs(case), ("Unrelated mining", pin))
        if kind == "block_mined":
            check(pin and not cut and tuple(d["pos"]) == pin[1], "Unverified or duplicate mining")
            check(pin[1] not in harvested, "Duplicate spruce position")
            cut = (e["id"], pin[1])
            harvested.append(cut[1])
    check(cut and scouts and scouts[0][1] == list(at(0, 0, 0))
          and any(i < pin[0] < cut[0] and p[1] < Y and p[2] >= Z+10 for i, p in scouts),
          ("Missing autonomous timber scout or mine", scouts, pin, cut))
    return dict(case=case, scouts=scouts, log=cut[1], harvested=harvested, drop=Y-last_ground, ticks=len(frames)-1)


def trial(proc, epoch, cancelled, case):
    setup(proc, epoch, cancelled, case)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    cursor = mq.call("game.get_state", entities=False)["cursor"]
    frames, events = [], []

    def capture(action):
        reply = mq.call("mineagent.bridge_status", course=action)
        check(reply["epoch"] == epoch and reply["instance"] == field_lab.NAME
              and reply["inWorld"] and isinstance(reply.get("course"), list), "Lost course")
        for frame in reply["course"]:
            if frames and frames[-1]["tick"] == frame["tick"]:
                check(frame == frames[-1], "Divergent samples")
            else:
                frames.append(frame)

    capture("start")
    try:
        check(mq.call("agent.campaign_start", **POLICY)["active"], "Campaign refused")
        deadline, sample = time.monotonic()+135, 0
        while time.monotonic() < deadline:
            playing_tick(proc, epoch, cancelled)
            capture("read")
            status = mq.call("agent.campaign_status")
            check(status["active"] and not status["creativeSeen"] and status["respawns"] == 0,
                  "Campaign lost")
            state = mq.call("game.get_state", entities=False)
            if sample % 8 == 0:
                audit(cursors)
                emit("progress", pos=state["block"], attempts=status["attempts"],
                     strategy=(status.get("lastResult") or {}).get("strategy"))
            sample += 1
            if any(i["item"] == "minecraft:spruce_log" and i["count"] for i in state["inventory"]):
                break
            time.sleep(.06)
        else:
            raise RuntimeError("No harvest within 135 seconds")
        check(not mq.call("agent.campaign_cancel")["active"], "Cancellation failed")
        capture("read")
    finally:
        mq.call("mineagent.bridge_status", course="stop")
    audit(cursors)
    # The first pickup may overlap the inventory opening for boards.
    # Require the same solo survival session while the screen settles.
    playing_tick(proc, epoch, cancelled)
    field_lab.session(proc, epoch)
    until = mq.call("game.get_state", entities=False)["cursor"]
    while cursor < until:
        page = mq.call("agent.wait", after=cursor, all=True, limit=min(128, until-cursor))
        check(page["epoch"] == epoch and not page["truncated"] and page["events"], "Lost history")
        for e in page["events"]:
            cursor += 1
            check(e["id"] == cursor <= until, "History gap")
            events.append(e)
    emit("history", events=events, frames=len(frames))
    proof = verify(case, frames, events)
    for block in proof["harvested"]:
        field.expect(block, "air")
    field.server_items("spruce_log", 1)
    return proof


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=tuple(DROP), default="ridge")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(run(args.version, lambda: interrupted,
                             scenario=lambda *a: trial(*a, args.case))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, case=args.case, reason=str(exc))
        sys.exit(1)
