"""Supplied Y=-6 mine decision and 48-level descent. Never credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 840 -- python3 -B -u tools/qa/post_diamond_lab.py VERSION

python3 -B tools/qa/bounded.py --mib 2336 --seconds 1140 -- python3 -B -u tools/qa/post_diamond_lab.py VERSION --nether

The pick is supplied, as in the post-crafting snapshot. No destination, trail
or mining task is supplied. Default checks a dry return path after pickup.
--nether keeps the same campaign active through construction and transit.
--shelf includes --nether and adds a two-high overhang and live lava trap.
"""
import argparse
import math
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import deep_lake_lab as deep
import ignition_stair_lab as stair
from deep_lake_lab import X, Z, BANK, VEIN, field, field_lab, check, mq, playing_tick, audit, emit, require_test

TOP = -6
DEPTH = TOP - BANK
MOUTH = X + 4 - DEPTH
START = [MOUTH, TOP, Z]
GOAL = dict(deep.GOAL, seconds=660, fastStart=True)
KIT = {k:v for k,v in deep.KIT.items() if k not in ("iron_sword", "cooked_beef")}
KIT.update(stone_axe=1, cooked_chicken=1, cooked_mutton=1, bucket=1, iron_pickaxe=1)


def tread(d):
    return MOUTH+d, TOP-d, Z


# This closer piece of obsidian is not a free block. Removing it opens
# a second live pool. Its exact position must also be excluded from frame
# scoring, which otherwise requires exactly ten obsidian in the gate scan.
LID = (X+6, BANK-1, Z-2)
TRAP = (X+6, BANK-2, Z-2)
ROOF = {(x, BANK+h, z) for x in range(X+8, X+11)
        for z in range(Z-2, Z+3) for h in (2,3)}


def layout(shelf=False):
    # Natural rock roof and apron. Calcite on each flank is excluded from
    # probe excavation. This isolates the choice between an open ascending
    # return stair and a new descending seam without passing a route to QA.
    for low in (-59, -35, -11):
        yield (MOUTH-10, low, Z-6), (X+14, low+23, Z+6), "deepslate"
    for side in (-1, 1):
        yield (MOUTH, BANK-1, Z+side), (X+4, TOP+2, Z+side), "calcite"
    for d in range(-6, 1):
        x,y,z = tread(d)
        yield (x,y,z), (x,y+2,z), "air"
    yield (X+5, BANK, Z-3), (X+11, BANK+3, Z+3), "air"
    yield (X+5, BANK-2, Z-3), (X+11, BANK-1, Z+3), "stone"
    yield tuple(VEIN[0]), tuple(VEIN[-1]), "lava"
    if shelf:
        yield min(ROOF), max(ROOF), "calcite"
        yield LID, LID, "obsidian"
        yield TRAP, TRAP, "lava"


def shelf_audit(phase):
    # Read-only local observations. Missing cells cannot satisfy a positive
    # witness. At pickup require that all ten shafts have drained too.
    cells = mq.ctl("blocks", X+5, BANK-2, Z-3, X+11, BANK+3, Z+3)["blocks"]
    seen = {tuple(c[:3]): c[3].removeprefix("minecraft:") for c in cells}
    check(len(seen) == len(cells), "Duplicate shelf observations")
    for x in range(X+5, X+12):
        for z in range(Z-3, Z+4):
            floor = x, BANK-1, z
            base = x, BANK-2, z
            if floor == LID:
                check(seen.get(LID) == "obsidian" and seen.get(TRAP) in ("lava","lava[level=0]"),
                      "Opened or drained the live lava pocket")
                continue
            check(seen.get(base) == "stone", "Undercut shelf support")
            if list(floor) not in VEIN:
                check(seen.get(floor) == "stone", "Damaged bank")
            elif phase == "start":
                check(seen.get(floor) in ("lava", "lava[level=0]")
                      and all(seen.get((x,BANK+h,z), "air") == "air" for h in (0,1)),
                      "Expected two clear cells over each live source")
            elif phase == "pickup":
                check(seen.get(floor,"air") == "air", "Uncollected or wet seam")
    check(all(seen.get(p) == "calcite" for p in ROOF), "Missing protective roof")
    if phase == "pickup":
        stock = field.counts()
        check(stock.get("water_bucket") == stock.get("diamond_pickaxe") == 1,
              "Did not recover bucket and pick")
    emit("shelf", phase=phase, roof=len(ROOF), lid=LID, liveSource=TRAP)


def check_stairs(opened):
    # Verify the support plus head and jump clearance on the actual server.
    for d in range(-6, DEPTH+1):
        x,y,z = tread(d)
        cells = ["deepslate"] + ["air" if opened or d <= 0 else "deepslate"]*3
        require_test(" ".join(f"if block {x} {y+h} {z} minecraft:{b}"
                              for h,b in enumerate(cells, -1)))


def setup(proc, epoch, cancelled, goal=GOAL, shelf=False):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    for a,b,block in layout(shelf):
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {block}")
    field.tp(*START)
    field.ticks(10)
    field.supply(**KIT)
    playing_tick(proc, epoch, cancelled)
    check_stairs(False)
    for h in (3,4):
        field.expect((MOUTH, TOP+h, Z), "deepslate")
    for x,y,z in VEIN:
        field.expect((x,y,z), "lava[level=0]")
        field.expect((x,y-1,z), "stone")
    for item in ("obsidian", "diamond_pickaxe", "water_bucket", "flint_and_steel"):
        field.server_items(item, KIT.get(item,0))
    if shelf:
        for name, block in [("pd_roof","calcite"),("pd_floor","stone")]:
            field.cmd(f"scoreboard objectives add {name} minecraft.mined:minecraft.{block}")
            field.cmd(f"scoreboard players set @s {name} 0")
            require_test(f"if score @s {name} matches 0")
        field.expect(TRAP, "lava[level=0]")
        field.expect(LID, "obsidian")
    for name, stat in (("pd_hurt", "custom:minecraft.damage_taken"),
                       ("pd_mined", "mined:minecraft.obsidian"),
                       ("pd_rock", "mined:minecraft.deepslate")):
        field.cmd(f"scoreboard objectives add {name} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {name} 0")
        require_test(f"if score @s {name} matches 0")
    field_lab.session(proc, epoch)
    check(not mq.call("agent.campaign_status")["active"], "Unexpected active campaign")
    plan = mq.call("agent.progression", **dict(goal, goal="dragon", pinnedGather=True))["next"]
    check(plan.get("kind") == "scout" and set(plan["lookFor"]) == {"lava", "obsidian"},
          ("Not a conventional post-diamond scout", plan))
    emit("fixture", epoch=epoch, start=START, kit=KIT, goal=goal, plan=plan, vein=VEIN,
         priorStair=[tread(d) for d in range(-6,1)], shelf=shelf)


def verify(rows, epoch, page):
    first, end = rows[0], rows[-1]
    check(first["pos"] == START and first["ground"] and first["legs"] == first["count"] == 0
          and first["pool"] == ["lava"]*len(VEIN), "Missing empty start with live deep pool")
    previous = first
    probes, arrivals = {}, {}
    for row in rows:
        x,y,z = row["pos"]
        d = x-MOUTH
        check(row["hp"] == 20 and row["air"] == 300 and not row["fire"] and not row["lava"]
              and 0 <= row["tick"]-previous["tick"] <= 45 and row["cursor"] >= previous["cursor"]
              and previous["count"] <= row["count"] <= len(VEIN)
              and previous["legs"] <= row["legs"] <= DEPTH//4
              and MOUTH <= x <= X+11 and BANK-1 <= y <= TOP and abs(z-Z) <= 3
              and previous["pos"][1]-y <= 2 and abs(x-previous["pos"][0]) <= 5
              and row["strategy"] not in ("shaft_up", "leave_stone_stair", "survey_bank"),
              ("Unsafe descent or attempted return to surface", row))
        if row["strategy"] == "deep_lake_probe" and row["legs"]:
            probes.setdefault(row["legs"], row["tick"])
        if DEPTH not in arrivals:
            check(z == Z and d <= DEPTH and y >= BANK and abs(TOP-d-y) <= 1
                  and not row["wet"] and row["count"] == 0 and row["pool"] == first["pool"],
                  "Left dry stair before reaching the bank")
            if row["ground"] and tuple(row["pos"]) == tread(d):
                arrivals.setdefault(d, row["tick"])
        previous = row
    check(set(probes) == set(range(1, DEPTH//4+1)) and set(range(0,DEPTH+1,4)) <= arrivals.keys()
          and all(probes[n] < arrivals[4*n] for n in probes),
          ("Missing descending probe or grounded landing", probes, arrivals))
    check(end["count"] == len(VEIN) and end["ground"] and not end["wet"]
          and end["pool"] == ["air"]*len(VEIN) and end["pos"][1] <= BANK,
          "No dry full pickup")
    history = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in history] == list(range(first["cursor"]+1, page["cursor"]+1))
          and not any(e["type"] in ("mine_failed","disconnected","world_left","player_died",
                                     "player_hurt","damage_taken") for e in history),
          "Interrupted or incomplete event history")
    mines = [e for e in history if e["type"] == "block_mined"]
    pins = [e for e in history if e["type"] == "mission_step_started"
            and e["data"].get("tool") == "baritone.mine"]
    check(len(mines) == len(pins) == len(VEIN), "Missing mine steps")
    receipts = deep.verify_pool(rows, pins, mines)
    return dict(start=START, end=end["pos"], landingTick=arrivals[DEPTH], pickupTick=end["tick"],
                descentTicks=arrivals[DEPTH]-first["tick"], pickupTicks=end["tick"]-first["tick"],
                legs=len(probes), groundContacts=len(arrivals), obsidian=end["count"], receipts=receipts)


def nether_session(proc, epoch):
    row = stair.sample(proc, epoch, False)
    check(row and row["dim"] == stair.NETHER and row["hp"] == 20, "Lost clean Nether arrival")


def observe_gate(pos, shelf=False):
    x, y, z = pos
    cells = mq.ctl("blocks", x-7, max(-64, y-7), z-7, x+7, min(319, y+7), z+7)["blocks"]
    blocks = {tuple(c[:3]): c[3].split("[")[0].removeprefix("minecraft:") for c in cells}
    if shelf:
        check(len(blocks) == len(cells), "Duplicate gate observations")
        check(blocks.pop(LID, None) == "obsidian" and blocks.get(TRAP) == "lava",
              "Missing protected trap inside gate scan")
    return stair.gate(blocks)


def verify_transit(pickup, rows, changes, events):
    check(rows and len(changes) == 1, "Missing unique transition")
    change, arrival = changes[0], rows[-1]
    check(change["event"] == "dimension" and change["from"] == stair.OVER and change["to"] == stair.NETHER
          and arrival["dim"] == stair.NETHER and arrival["obsidian"] == 0
          and all(r["dim"] == stair.OVER for r in rows[:-1]), "Wrong dimension sequence")
    check([e["id"] for e in events] == list(range(pickup["cursor"]+1, arrival["cursor"]+1))
          and all(e["type"] not in ("player_died","player_hurt","damage_taken","disconnected","world_left")
                  for e in events), "Lost or unsafe return history")
    previous = dict(pickup, obsidian=pickup["count"])
    lit = entered = None
    for r in rows:
        dt = r["tick"]-previous["tick"]
        check(r["hp"] == 20 and r["screen"] == "playing" and r["cursor"] >= previous["cursor"]
              and 0 <= r["obsidian"] <= previous["obsidian"] and dt >= 0
              and len(r["pos"]) == 3 and all(type(x) is int for x in r["pos"]), "Unsafe return")
        if r["dim"] == stair.NETHER:
            break
        check(dt <= 60 and math.dist(previous["pos"], r["pos"]) <= min(12, 2 + .55*dt),
              "Discontinuous return")
        if not lit and r.get("gate"):
            gate = r["gate"]
            check(r["obsidian"] == 0 and r["flint_and_steel"] == 1 and stair.gate(
                {tuple(p): name for key, name in (("frame", "obsidian"), ("portal", "nether_portal"))
                 for p in gate[key]}), "Incomplete or unfunded gate")
            lit = dict(gate, tick=r["tick"])
        if lit and tuple(r["pos"]) in map(tuple, lit["portal"]):
            entered = r["tick"]
        previous = r
    check(lit and entered and pickup["tick"] < lit["tick"] <= entered < change["tick"] <= arrival["tick"]
          and previous["tick"] < change["tick"] and change["tick"]-entered <= 60,
          "Missing lit frame and observed entry before transit")
    return dict(gate=lit, entryTick=entered, transition=change, arrival=arrival["pos"],
                highestReturnY=max(r["pos"][1] for r in rows[:-1]),
                pickupToNetherTicks=change["tick"]-pickup["tick"])


def follow(proc, epoch, cancelled, cursors, pickup, deadline, shelf=False):
    changes, rows, events = [], [], []
    after = pickup["cursor"]
    lit = False
    while time.monotonic() < deadline:
        check(not cancelled(), "Interrupted")
        time.sleep(.08)
        row = stair.sample(proc, epoch, True)
        stair.audit(cursors, changes)
        if row is None:
            continue
        rows.append(row)
        if row["cursor"]-after >= 64 or row["dim"] == stair.NETHER:
            page = mq.call("agent.wait", after=after, all=True, limit=128)
            check(page["epoch"] == epoch and not page["truncated"] and page["cursor"] >= row["cursor"],
                  "Lost return events")
            events.extend(e for e in page["events"] if e["id"] <= row["cursor"])
            after = row["cursor"]
        if row["dim"] == stair.NETHER:
            break
        if shelf:
            x,y,z = row["pos"]
            check(X+4 <= x <= X+11 and BANK-1 <= y <= BANK+4 and abs(z-Z) <= 3,
                  "Left the deep gallery before gate transit")
        if not lit and row["obsidian"] == 0:
            row["gate"] = observe_gate(row["pos"], shelf)
            if row["gate"]:
                if shelf:
                    shelf_audit("ignition")
                lit = True
                emit("ignited", tick=row["tick"], **row["gate"])
    else:
        raise RuntimeError(("No Nether transit after pickup", rows[-1:] or pickup))
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    stair.audit(cursors, changes)
    nether_session(proc, epoch)
    emit("return_history", events=events, changes=changes)
    proof = verify_transit(pickup, rows, changes, events)
    require_test("if score @s pd_hurt matches 0")
    require_test(f"if score @s pd_mined matches {len(VEIN)}")
    require_test(f"if score @s pd_rock matches {3*DEPTH}..")
    field.server_items("obsidian", 0)
    if shelf:
        require_test("if score @s pd_roof matches 0 if score @s pd_floor matches 0")
        field.server_items("water_bucket", 1)
        field.server_items("diamond_pickaxe", 1)
        proof.update(shelf=True, roofMined=0, floorMined=0, liveCoveredLava=TRAP)
    return proof


def trial(proc, epoch, cancelled, nether=False, shelf=False):
    nether = nether or shelf
    goal = dict(GOAL, seconds=960) if nether else GOAL
    setup(proc, epoch, cancelled, goal, shelf)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [deep.sample(proc, epoch, cancelled, False, True)]
    shelf_cooled = False
    history = []
    after = rows[0]["cursor"]
    began = time.monotonic()
    if shelf:
        shelf_audit("start")
    check(mq.call("agent.campaign_start", **goal)["active"] is True, "Campaign refused")
    while time.monotonic()-began < GOAL["seconds"]-10:
        row = deep.sample(proc, epoch, cancelled, True, True)
        rows.append(row)
        if shelf and not shelf_cooled and "obsidian" in row["pool"]:
            shelf_audit("cooling")
            shelf_cooled = True
        if row["cursor"]-after >= 64:
            part = mq.call("agent.wait", after=after, all=True, limit=128)
            check(part["epoch"] == epoch and part["truncated"] is False, "Lost descent history")
            history.extend(part["events"])
            after = part["cursor"]
        if len(rows)%10 == 0:
            audit(cursors)
        if row["pos"][1] > TOP or row["strategy"] in ("shaft_up", "leave_stone_stair"):
            raise RuntimeError(("Returned toward the surface", row))
        if row["count"] == len(VEIN) and row["ground"] and not row["wet"]:
            break
        time.sleep(.025)
    else:
        raise RuntimeError("No dry full obsidian pickup before timeout")
    elapsed = time.monotonic()-began
    if nether:
        # Keep one campaign and both audit streams live across the handoff.
        # No server commands until after cancellation in the Nether.
        audit(cursors)
        page = mq.call("agent.wait", after=after, all=True, limit=128)
        check(page["cursor"] >= row["cursor"], "Missing pickup history")
        page["cursor"] = row["cursor"]
        page["events"] = [e for e in history + page["events"] if e["id"] <= row["cursor"]]
        emit("history", page=page)
        proof = verify(rows, epoch, page)
        if shelf:
            check(shelf_cooled, "No observed shelf cooling")
            shelf_audit("pickup")
        transit = follow(proc, epoch, cancelled, cursors, row, began+goal["seconds"]-10, shelf)
        return dict(proof, **transit, serverDamageTenths=0, serverMined=len(VEIN),
                    elapsedSeconds=round(time.monotonic()-began, 3))
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    field_lab.session(proc, epoch)
    audit(cursors)
    page = mq.call("agent.wait", after=after, all=True, limit=128)
    page["events"] = history + page["events"]
    emit("history", page=page)
    proof = verify(rows, epoch, page)
    require_test("if score @s pd_hurt matches 0")
    require_test(f"if score @s pd_mined matches {len(VEIN)}")
    require_test(f"if score @s pd_rock matches {3*DEPTH}")
    field.server_items("obsidian", len(VEIN))
    field.server_items("water_bucket", 1)
    field.server_items("diamond_pickaxe", 1)
    check_stairs(True)
    for x,y,z in VEIN:
        field.expect((x,y,z), "air")
        field.expect((x,y-1,z), "stone")
    # Dry, level access from the mined two-wide basin to the first riser.
    for x in range(X+5, X+8):
        require_test(f"if block {x} {BANK-1} {Z} stone if block {x} {BANK} {Z} air "
                     f"if block {x} {BANK+1} {Z} air if block {x} {BANK+2} {Z} air")
    return dict(proof, serverDamageTenths=0, serverMined=len(VEIN), rockMined=3*DEPTH,
                dryReturnSteps=DEPTH+6, elapsedSeconds=round(elapsed,3))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--nether", action="store_true", help="Continue through autonomous Nether entry")
    parser.add_argument("--shelf", action="store_true", help="Low roof, protected lava lid and underground Nether transit")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        args = parser.parse_args()
        def scenario(proc, epoch, cancelled):
            return trial(proc, epoch, cancelled, args.nether, args.shelf)
        result = deep.run(args.version, lambda: interrupted, scenario=scenario,
                          final_session=nether_session if args.nether or args.shelf else None)
        emit("verdict", **{k:v for k,v in result.items() if k not in ("event","supplied","creditsEligible")})
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
