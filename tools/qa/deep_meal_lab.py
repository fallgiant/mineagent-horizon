"""Supplied series 19 post-diamond ration handoff in disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/deep_meal_lab.py VERSION

Add --surface for the t=2179.84 kit on a dry surface above natural stone.
The default inventory counts, pick wear and Y level are from t=2016.84. The mine is
synthetic. No destination, recipe, mining instruction or trail is supplied.
Only the verdict after shutdown counts. This never qualifies for credits.
"""
import argparse
import json
import os
import signal
import sys
import time
from collections import Counter

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import post_diamond_lab as mine
from portal_pit_lab import GEAR
from deep_lake_lab import Z, field, field_lab, check, emit, mq, audit, require_test, run

START = list(mine.tread(-1))
GOAL = dict(mine.GOAL, seconds=135)
PICKS = {0: ("stone_pickaxe", 131, 95), 2: ("iron_pickaxe", 250, 141),
         8: ("diamond_pickaxe", 1561, 1561), 9: ("wooden_pickaxe", 59, 56),
         24: ("stone_pickaxe", 131, 3)}
BAG = dict(andesite=29, beef=3, bucket=1, cobbled_deepslate=41, cobblestone=248,
           cooked_chicken=1, crafting_table=1, diorite=25, dirt=30, feather=3,
           flint_and_steel=1, furnace=1, granite=56, gravel=2, leather=1, oak_log=1,
           oak_planks=2, stone_axe=1, string=1, water_bucket=1)
KIT = dict(BAG, **dict.fromkeys(GEAR.values(), 1), **Counter(v[0] for v in PICKS.values()))
LEFT = dict(oak_planks=5, oak_log=0, beef=2, cooked_beef=1, cooked_chicken=1,
            furnace=1, crafting_table=1, stick=0, water_bucket=1, diamond_pickaxe=1)
STATS = dict(dm_hurt="custom:minecraft.damage_taken", dm_planks="crafted:minecraft.oak_planks",
             dm_cut="mined:minecraft.deepslate", dm_furnace="mined:minecraft.furnace")


def tread(d):
    return list(mine.tread(d-1))


def layout():
    yield from mine.layout()
    # Start one level up from the original lab. Restore the former mouth
    # as unbroken rock, with a dry side alcove for a private furnace.
    x, y, z = START
    yield (x+1, y-1, z), (x+1, y+1, z), "deepslate"
    for side in (-1, 1):
        yield (x, y-3, z+side), (x, y+2, z+side), "calcite"
    yield (x, y, z+1), (x, y, z+1), "air"


def stairs(opened):
    for d in range(-5, 5):
        x, y, z = tread(d)
        kind = "air" if d <= 0 or opened else "deepslate"
        require_test(f"if block {x} {y-1} {z} deepslate " +
                     " ".join(f"if block {x} {y+h} {z} {kind}" for h in range(3)))
    field.expect((START[0], START[1], Z+1), "air")


def supply(picks, bag, kit, check_items, stats, free):
    for i, (name, maximum, left) in picks.items():
        slot = f"hotbar.{i}" if i < 9 else f"inventory.{i-9}"
        item = name if maximum == left else f"{name}[minecraft:damage={maximum-left}]"
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
        field.server_items(item, 1, slots=slot)
    for slot, name in GEAR.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{name}")
        field.server_items(name, 1, slots=slot)
    for name, n in bag.items():
        for offset in range(0, n, 64):
            field.give(name, min(64, n-offset))
    field.inventory(kit)
    state = mq.call("game.get_state", entities=False)
    check(len({i["slot"] for i in state["inventory"] if 0 <= i["slot"] < 36}) == 36-free,
          f"Expected {free} free slots")
    for item in check_items:
        field.server_items(item, kit.get(item, 0))
    for name, stat in stats.items():
        field.cmd(f"scoreboard objectives add {name} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {name} 0")
        require_test(f"if score @s {name} matches 0")


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    for a, b, block in layout():
        check(not cancelled(), "Interrupted setup")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {block}")
    field.tp(*START)
    field.ticks(10)
    supply(PICKS, BAG, KIT, LEFT, STATS, 8)
    stairs(False)
    for h in (3, 4):
        field.expect((START[0], START[1]+h, Z), "deepslate")
    field_lab.session(proc, epoch)
    check(not mq.call("agent.campaign_status")["active"], "Busy campaign")
    emit("fixture", epoch=epoch, kit=KIT, picks=PICKS, start=START, goal=GOAL)


def sample(proc, epoch, cancelled, active, surface=False):
    # Inventory and furnace menus are normal during this scenario.
    check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME), "Lost disposable client")
    host = field.guard()
    bridge = mq.call("mineagent.bridge_status")
    state = mq.call("game.get_state", entities=False)
    status = mq.call("agent.campaign_status")
    check(host["gamemode"] == "survival" and bridge["epoch"] == epoch
          and state["instance"] == field_lab.NAME and state["inWorld"]
          and not state["dead"] and not state["creative"] and state["health"] == 20
          and status["active"] is active and (not active or
              status["creativeSeen"] is False and status["respawns"] == 0), "Changed survival session")
    bag = Counter()
    for item in state["inventory"]:
        bag[item["item"].removeprefix("minecraft:")] += item["count"]
    last = status.get("lastResult") or {}
    row = dict(tick=host["ticks"], pos=state["block"], cursor=state["cursor"],
               ground=state["onGround"], wet=state["inWater"], food=state["food"],
               items={k: bag[k] for k in LEFT}, legs=status["deepLakeLegs"] if active else 0,
               strategy=last.get("strategy") if active else None)
    if surface:
        row.update(items={k: bag[k] for k in SURFACE_LEFT},
                   misses=status["conventionalBankMisses"] if active else 0,
                   destination=last.get("destination") if active else None)
    emit("sample", **row)
    return row


def verify(rows, epoch, page):
    first, end = rows[0], rows[-1]
    check(first["pos"] == START and first["ground"] and first["food"] == 20 and not first["legs"]
          and first["items"] == {k: KIT.get(k, 0) for k in LEFT}, "Wrong inventory handoff")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1)),
          "Lost campaign history")
    order = ["campaign_started", "mission_step_started", "crafting_completed", "mission_step_verified",
             "mission_step_started", "furnace_completed", "mission_step_verified"]
    proof = [e for e in events if e["type"] in order]
    check([e["type"] for e in proof] == order and not any(
        e["type"].endswith("_failed") or e["type"] in ("workshop_interrupted", "world_left",
        "player_died", "disconnected", "player_hurt", "damage_taken", "job_cancelled") for e in events),
        ("Extra work or incomplete receipts", [e["type"] for e in events]))
    _, craft, boards, craft_ok, smelt, stove, smelt_ok = proof
    step, result = craft["data"], boards["data"]
    check(step == craft_ok["data"] and step["tool"] == field.CRAFT and step.get("deepMealBoards")
          and step.get("portalMeal") and step["arguments"]["item"] == "minecraft:oak_planks"
          and step["arguments"]["count"] == 4 and result["cleanupComplete"]
          and result["phase"] == "completed" and len(result["completed"]) == 1,
          "Missing conversion from carried log")
    gain = result["completed"][0]
    check(gain["item"] == "minecraft:oak_planks" and gain["requestedGain"] == gain["verifiedGain"] == 4,
          "Incorrect plank receipt")
    step, cooked = smelt["data"], stove["data"]
    a = step["arguments"]
    check(step == smelt_ok["data"] and step["tool"] == field.SMELT and step.get("portalMeal")
          and a["input"] == cooked["input"] == "minecraft:beef"
          and a["output"] == cooked["output"] == "minecraft:cooked_beef"
          and a["fuel"] == "minecraft:oak_planks" and a["privateFurnace"] and a["cleanupAfter"]
          and a["count"] == cooked["requestedOutput"] == cooked["collectedOutput"] == 1
          and cooked["phase"] == "cleaned" and cooked["ownedStations"] == []
          and cooked["placedByHelper"] and not cooked.get("failure"), "Wrong meal or lost furnace")
    prev = first
    probe = pickup = None
    for r in rows:
        x, y, z = r["pos"]
        check(0 <= r["tick"]-prev["tick"] <= 35 and r["cursor"] >= prev["cursor"]
              and prev["legs"] <= r["legs"] <= 3 and not r["wet"]
              and START[1]-4 <= y <= START[1]+1 and abs(x-START[0])+abs(z-Z) <= 7
              and abs(x-prev["pos"][0])+abs(z-prev["pos"][2]) <= 2 and abs(y-prev["pos"][1]) <= 1
              and r["strategy"] in (None, "deep_lake_probe", "recover_footing"),
              ("Ascent, detour or discontinuity", r))
        if y > START[1]:
            # A furnace on the first return tread forces a pickup jump.
            # Once the new probe starts, cutting its first step can take
            # longer than the pickup. It still cannot go any higher.
            if pickup is None:
                pickup = r["tick"]
            check(cooked.get("position") == ", ".join(map(str, tread(-1)))
                  and (r["legs"] or r["tick"]-pickup <= 30) and r["cursor"] >= smelt["id"]
                  and r["items"]["cooked_beef"] == 1 and z == Z and x in (START[0], START[0]-1)
                  and (not r["ground"] or r["pos"] == tread(-1))
                  and (probe is None or prev["pos"][1] == y),
                  "Unrelated or sustained ascent during furnace pickup")
        if r["legs"]:
            check(r["cursor"] >= smelt_ok["id"] and r["items"] == LEFT, "Unfunded probe")
            if probe is None:
                check(r["legs"] == 1 and r["strategy"] == "deep_lake_probe", "Skipped first probe")
                probe = r["tick"]
        else:
            check(r["pos"] == START or y > START[1], "Moved before provisioning")
        prev = r
    check(probe is not None and end["pos"][1] == START[1]-4 and end["ground"]
          and end["tick"] > probe, "Missing first grounded probe landing")
    descent(rows)
    return dict(boardReceipt=boards["id"], mealReceipt=stove["id"], probeTick=probe,
                descentTicks=end["tick"]-probe, landing=end["pos"])


def descent(rows):
    # Recover the actual treads, including a possible turn after a short
    # first flight. A jump or drop through already open air cannot score.
    route = []
    for r in rows:
        if not r["legs"] or not r["ground"]:
            continue
        x, y, z = r["pos"]
        if not route:
            check(r["pos"] in (START, tread(-1)), "Unknown probe origin")
        else:
            px, py, pz = route[-1]
            if py == y:
                continue
            check(py-y == 1 and abs(x-px)+abs(z-pz) == 1, "Unproved stair transition")
        route.append(r["pos"])
    check(len(route) >= 5 and route[-1] == rows[-1]["pos"], "Missing grounded treads")
    return route


def verify_terrain(rows, before):
    route = descent(rows)
    cuts = 0
    for x, y, z in route:
        check(before.get((x, y-1, z)) == "deepslate", "Missing original support")
        field.expect((x, y-1, z), "deepslate")
        for h in range(3):
            pos = (x, y+h, z)
            material = before.get(pos, "air")
            check(material in ("deepslate", "air"), "Unexpected material on route")
            cuts += int(material == "deepslate")
            field.expect(pos, "air")
    check(cuts >= 12, "Too few independently witnessed cuts")
    require_test(f"if score @s dm_cut matches {cuts}..{cuts+3}")
    return dict(route=route, confirmedCuts=cuts)


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    x, y, z = START
    before = {tuple(b[:3]): b[3].split("[")[0].removeprefix("minecraft:") for b in
              mq.ctl("blocks", x-7, y-5, z-7, x+7, y+3, z+7)["blocks"]}
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    rows = [sample(proc, epoch, cancelled, False)]
    start = time.monotonic()
    check(mq.call("agent.campaign_start", **GOAL)["active"], "Refused campaign")
    while time.monotonic()-start < GOAL["seconds"]-5:
        row = sample(proc, epoch, cancelled, True)
        rows.append(row)
        if len(rows) % 10 == 0:
            audit(cursors)
        check(row["pos"][1] <= START[1]+1, "Climbed out of supplied mine")
        if row["ground"] and row["pos"][1] == START[1]-4:
            break
        time.sleep(.035)
    else:
        raise RuntimeError("Timed out before first descent")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Cancellation failed")
    audit(cursors)
    field_lab.session(proc, epoch)
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    emit("history", page=page)
    proof = verify(rows, epoch, page)
    proof.update(verify_terrain(rows, before))
    for item, n in LEFT.items():
        field.server_items(item, n)
    for key, count in dict(dm_hurt=0, dm_furnace=1, dm_planks=4).items():
        require_test(f"if score @s {key} matches {count}")
    return dict(proof, seconds=round(time.monotonic()-start, 3))


# After ascending the series 19 return stair, coal and an incidental ore
# stack remain in inventory. The second case must earn its own 12 misses.
SURFACE_BAG = dict(BAG, coal=8, raw_iron=1, granite=75, andesite=39,
                   cobbled_deepslate=47, cobblestone=235)
SURFACE_PICKS = {**PICKS, 8: ("diamond_pickaxe", 1561, 1431)}
SURFACE_KIT = dict(KIT, **SURFACE_BAG)
SURFACE_LEFT = dict(LEFT, oak_log=1, oak_planks=2, coal=7, raw_iron=1, iron_ingot=0)
SURFACE_STATS = dict(STATS, dm_cut="mined:minecraft.stone")
SURFACE_GOAL = dict(GOAL, seconds=185, stride=12)
SURFACE_START = [-64, 64, 0]


def prepare_surface(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    # Cover a wide strip along the ordinary starting bearing. No visible
    # fluid, survey waypoints, counters or preloaded campaign state.
    # The second survey crosses Z=47 before the ninth leg. Keep the
    # entire approach on prepared stone, within the 256 chunk limit.
    region = "-96 -80 159 143"
    field.cmd("forceload add "+region)
    field.ticks(25)
    for x in range(-96, 160, 16):
        check(not cancelled(), "Interrupted surface setup")
        for z in (-80, 32):
            field.cmd(f"fill {x} 52 {z} {x+15} 63 {z+111} stone")
            field.cmd(f"fill {x} 64 {z} {x+15} 79 {z+111} air")
            field.expect((x, 63, z+111), "stone")
            field.expect((x, 64, z+111), "air")
        field.expect((x, 63, 0), "stone")
        field.expect((x, 64, 0), "air")
    field.cmd("kill @e[type=minecraft:item,x=-96,y=52,z=-80,dx=255,dy=27,dz=223]")
    field.tp(*SURFACE_START)
    field.ticks(10)
    field.cmd("forceload remove "+region)
    supply(SURFACE_PICKS, SURFACE_BAG, SURFACE_KIT, SURFACE_LEFT, SURFACE_STATS, 5)
    field_lab.session(proc, epoch)
    check(not mq.call("agent.campaign_status")["active"], "Unexpected active campaign")
    emit("fixture", epoch=epoch, case="surface", kit=SURFACE_KIT, picks=SURFACE_PICKS,
         start=SURFACE_START, goal=SURFACE_GOAL)


def verify_surface(rows, epoch, page):
    first, end = rows[0], rows[-1]
    start_items = {k: SURFACE_KIT.get(k, 0) for k in SURFACE_LEFT}
    check(first["pos"] == SURFACE_START and first["food"] == 20 and first["ground"]
          and first["items"] == start_items and first["legs"] == first["misses"] == 0,
          "Invalid surface handoff")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1)),
          "Lost surface history")
    order = ["campaign_started", "mission_step_started", "furnace_completed", "mission_step_verified"]
    steps = [e for e in events if e["type"] in order]
    check([e["type"] for e in steps] == order and not any(e["type"].endswith("_failed")
          or e["type"] in ("workshop_interrupted", "world_left", "player_died", "disconnected",
                           "damage_taken", "crafting_completed", "job_cancelled") for e in events),
          ("Unexpected surface work", [e["type"] for e in events]))
    _, load, done, verified = steps
    step, result = load["data"], done["data"]
    a = step["arguments"]
    check(step == verified["data"] and step["tool"] == field.SMELT and step.get("portalMeal")
          and a["privateFurnace"] and a["cleanupAfter"] and a["fuel"] == "minecraft:coal"
          and a["input"] == result["input"] == "minecraft:beef"
          and a["output"] == result["output"] == "minecraft:cooked_beef"
          and a["count"] == result["requestedOutput"] == result["collectedOutput"] == 1
          and result["phase"] == "cleaned" and result["placedByHelper"]
          and not result.get("failure") and result["ownedStations"] == [], "Wrong surface meal")
    prev, probe, misses = first, None, []
    for r in rows:
        x, y, z = r["pos"]
        check(not r["wet"] and 0 <= r["tick"]-prev["tick"] <= 35 and r["cursor"] >= prev["cursor"]
              and prev["misses"] <= r["misses"] <= min(12, prev["misses"]+1)
              and prev["legs"] <= r["legs"] <= 2 and 60 <= y <= 64 and -96 <= x <= 159 and -80 <= z <= 143
              and abs(y-prev["pos"][1]) <= 1 and abs(x-prev["pos"][0])+abs(z-prev["pos"][2]) <= 8,
              ("Discontinuous or unsafe surface run", r))
        if r["misses"] > prev["misses"]:
            check(r["strategy"] == "survey_bank" and r["cursor"] < load["id"]
                  and y == 64 and r["items"] == start_items and not r["legs"]
                  and all((x-u)**2+(z-v)**2 > 36 for u,v in misses), "Missing distinct dry survey")
            misses.append((x,z))
        if r["legs"]:
            check(r["misses"] == 12 and r["cursor"] >= verified["id"] and r["items"] == SURFACE_LEFT
                  and r["strategy"] == "deep_lake_probe", "Probe before verified meal or lost reserve")
            if probe is None:
                check(r["legs"] == 1 and y == 64, "Missing first probe dispatch")
                probe = r
        else:
            check(y == 64 and r["strategy"] in (None, "survey_bank"), "Left surface before probe")
        prev = r
    check(len(misses) == 12 and probe and end["ground"] and end["pos"] == probe["destination"]
          and end["pos"][1] == 60 and end["tick"] > probe["tick"], "Missing four-level descent")
    return dict(case="surface", misses=len(misses), surveyOrigins=misses, mealReceipt=done["id"],
                probeTick=probe["tick"], landing=end["pos"], reservedCoal=end["items"]["coal"])


def surface_trial(proc, epoch, cancelled):
    prepare_surface(proc, epoch, cancelled)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    rows = [sample(proc, epoch, cancelled, False, True)]
    after, events = rows[0]["cursor"], []
    start = time.monotonic()
    check(mq.call("agent.campaign_start", **SURFACE_GOAL)["active"], "Refused surface campaign")
    while time.monotonic()-start < SURFACE_GOAL["seconds"]-5:
        r = sample(proc, epoch, cancelled, True, True)
        rows.append(r)
        if len(rows) % 10 == 0:
            audit(cursors)
        if r["cursor"]-after >= 64:
            page = mq.call("agent.wait", after=after, all=True, limit=128)
            check(page["epoch"] == epoch and page["truncated"] is False, "Lost surface events")
            events.extend(page["events"])
            after = page["cursor"]
        if r["ground"] and r["pos"][1] == 60:
            break
        time.sleep(.035)
    else:
        raise RuntimeError("No grounded surface descent after the bank search")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Surface cancellation failed")
    audit(cursors)
    field_lab.session(proc, epoch)
    page = mq.call("agent.wait", after=after, all=True, limit=128)
    page["events"] = events+page["events"]
    emit("history", page=page)
    proof = verify_surface(rows, epoch, page)
    for item, n in SURFACE_LEFT.items():
        field.server_items(item, n)
    for key, count in dict(dm_hurt=0, dm_cut=9, dm_furnace=1, dm_planks=0).items():
        require_test(f"if score @s {key} matches {count}")
    field.expect(tuple(v-d for v,d in zip(proof["landing"], (0,1,0))), "stone")
    return dict(proof, seconds=round(time.monotonic()-start, 3))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--surface", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(run(args.version,
              lambda: interrupted, scenario=surface_trial if args.surface else trial)), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
