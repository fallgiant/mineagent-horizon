"""Supplied series 19 post-diamond ration handoff in disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/deep_meal_lab.py VERSION

Inventory counts, pick wear and Y level are from t=2016.84. The mine is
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


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    for a, b, block in layout():
        check(not cancelled(), "Interrupted setup")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {block}")
    field.tp(*START)
    field.ticks(10)
    for i, (name, maximum, left) in PICKS.items():
        slot = f"hotbar.{i}" if i < 9 else f"inventory.{i-9}"
        item = name if maximum == left else f"{name}[minecraft:damage={maximum-left}]"
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
        field.server_items(item, 1, slots=slot)
    for slot, name in GEAR.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{name}")
        field.server_items(name, 1, slots=slot)
    for name, n in BAG.items():
        for offset in range(0, n, 64):
            field.give(name, min(64, n-offset))
    field.inventory(KIT)
    state = mq.call("game.get_state", entities=False)
    check(len({i["slot"] for i in state["inventory"] if 0 <= i["slot"] < 36}) == 28,
          "Expected eight free slots")
    for item in LEFT:
        field.server_items(item, KIT.get(item, 0))
    for name, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {name} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {name} 0")
        require_test(f"if score @s {name} matches 0")
    stairs(False)
    for h in (3, 4):
        field.expect((START[0], START[1]+h, Z), "deepslate")
    field_lab.session(proc, epoch)
    check(not mq.call("agent.campaign_status")["active"], "Busy campaign")
    emit("fixture", epoch=epoch, kit=KIT, picks=PICKS, start=START, goal=GOAL)


def sample(proc, epoch, cancelled, active):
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
              and prev["legs"] <= r["legs"] <= 2 and not r["wet"]
              and START[1]-4 <= y <= START[1]+1 and z == Z and START[0]-1 <= x <= START[0]+4
              and abs((x-START[0])+(y-START[1])) <= 1 and abs(y-prev["pos"][1]) <= 1
              and r["strategy"] in (None, "deep_lake_probe"), ("Ascent, detour or discontinuity", r))
        if y > START[1] or x < START[0]:
            # A furnace on the first return tread forces a pickup jump.
            # Confirm the actual site, cooked food and return to the seam.
            if pickup is None:
                pickup = r["tick"]
            check(cooked.get("position") == ", ".join(map(str, tread(-1)))
                  and r["tick"]-pickup <= 30 and r["cursor"] >= smelt["id"]
                  and r["items"]["cooked_beef"] == 1 and x <= START[0]
                  and (not r["ground"] or r["pos"] == tread(-1)),
                  "Unrelated or sustained ascent during furnace pickup")
        if r["legs"]:
            check(r["strategy"] == "deep_lake_probe" and r["cursor"] >= smelt_ok["id"]
                  and r["items"] == LEFT, "Unfunded probe")
            if probe is None:
                check(r["legs"] == 1, "Skipped first probe")
                probe = r["tick"]
        else:
            check(r["pos"] == START or y > START[1] or x < START[0], "Moved before provisioning")
        prev = r
    check(probe is not None and end["pos"] == tread(4) and end["ground"] and end["tick"] > probe,
          "Missing first grounded probe landing")
    return dict(boardReceipt=boards["id"], mealReceipt=stove["id"], probeTick=probe,
                descentTicks=end["tick"]-probe, landing=end["pos"])


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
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
        if row["ground"] and row["pos"] == tread(4):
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
    stairs(True)
    for item, n in LEFT.items():
        field.server_items(item, n)
    for key, count in dict(dm_hurt=0, dm_cut=12, dm_furnace=1, dm_planks=4).items():
        require_test(f"if score @s {key} matches {count}")
    return dict(proof, seconds=round(time.monotonic()-start, 3))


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
        print(json.dumps(run(parser.parse_args().version,
              lambda: interrupted, scenario=trial)), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
