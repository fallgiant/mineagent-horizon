"""Supplied quiet-bank meal before a lava survey in disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/bank_meal_lab.py VERSION --case funded
Repeat independently with --case short-fuel and --case short-food.
Only a passing verdict after shutdown counts. No controls during the campaign.
"""
import argparse
from collections import Counter
import json
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import field_lab
import mq
from emergency_food_lab import PEN, require_test
from field import X, Y, Z, check
from poultry_lab import extend
from rest_lab import audit, emit, sample
from stair_escape_lab import run as disposable

CASES = ("funded", "short-fuel", "short-food")
GOAL = dict(goal="credits", freshWorld=True, fastStart=True, surveyLakes=True, explore=True,
            allowBreak=True, allowPlace=True, autoRespawn=False, seconds=100)
KIT = dict(stone_pickaxe=1, iron_pickaxe=1, stone_axe=1, crafting_table=1, furnace=1,
           birch_log=2, stick=2, cobblestone=48, water_bucket=1, bucket=1, flint_and_steel=1,
           leaf_litter=12, cooked_beef=1, mutton=2, egg=1)
EQUIPPED = {"armor.chest": "iron_chestplate", "weapon.offhand": "shield"}
STATS = dict(bm_place="used", bm_break="mined", bm_pickup="picked_up", bm_make="crafted")
FURNACE = "minecraft:furnace"


def kit(case, final=False):
    check(case in CASES, "Unknown trial")
    bag = KIT.copy()
    if case == "short-food":
        bag["mutton"] = 1
    elif case == "short-fuel":
        bag["leaf_litter"] = 3
    elif final:
        bag["cooked_mutton"] = bag.pop("mutton")
        bag["leaf_litter"] -= 4
    return bag


def station():
    blocks = mq.ctl("blocks", X-7, Y, Z-7, X+7, Y+4, Z+7)["blocks"]
    check(len(blocks) <= 1 and all(b[3].split("[")[0] == FURNACE for b in blocks),
          "Unexpected construction or second station")
    if not blocks:
        return None
    b = blocks[0]
    return dict(at=b[:3], lit="lit=true" in b[3])


def check_gear(case, final):
    bag = kit(case, final)
    state = mq.call("game.get_state", entities=False)
    actual = Counter()
    for stack in state["inventory"]:
        actual[stack["item"].removeprefix("minecraft:")] += stack["count"]
    expected = dict(bag, **dict.fromkeys(EQUIPPED.values(), 1))
    check(dict(actual) == expected, ("Wrong inventory", actual, expected))
    for slot, item in EQUIPPED.items():
        field.server_items(item, 1, slots=slot)
    for item in KIT.keys() | {"cooked_mutton"}:
        field.server_items(item, bag.get(item, 0))
    for key in STATS:
        count = int(final and case == "funded" and key != "bm_make")
        require_test(f"if score @s {key} matches {count}")


def setup(proc, epoch, case):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("difficulty normal")
    # Dry bank with a recessed water strip, no spawning or incidental drops.
    field.cmd(f"fill {X-8} {Y-2} {Z+5} {X+8} {Y-2} {Z+8} stone")
    field.cmd(f"fill {X-8} {Y-1} {Z+5} {X+8} {Y-1} {Z+8} water")
    field.expect((X, Y-1, Z+5), "water")
    field.expect((X, Y-1, Z), "smooth_stone")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    field.supply(**kit(case))
    for slot, item in EQUIPPED.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
    for key, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} minecraft.{stat}:minecraft.furnace")
        field.cmd(f"scoreboard players set @s {key} 0")
    field.ticks(5)
    check_gear(case, False)
    check(station() is None and not mq.call("agent.campaign_status")["active"], "Busy start")
    emit("fixture", epoch=epoch, case=case, kit=kit(case), equipped=EQUIPPED, goal=GOAL)


def verify(case, events, rows):
    check(case in CASES and rows and rows[0]["pos"] == [X, Y, Z], "Invalid start")
    types = [e["type"] for e in events]
    check(types.count("campaign_started") == 1 and not any(
        t.endswith("_failed") or t in ("player_died", "world_left", "disconnected", "ate",
            "job_cancelled", "campaign_ended", "block_mined") for t in types), ("Interrupted", types))
    check(all(a["tick"] <= b["tick"] and a["cursor"] <= b["cursor"] for a,b in zip(rows, rows[1:]))
          and all(row["food"] == 20 and not row["wet"] for row in rows), "Hunger, immersion or trace gap")
    scout = next((e for e in events if e["type"] == "mission_ended"
                  and (e["data"].get("next") or {}).get("seekLake") is True), None)
    check(scout and scout["data"]["next"].get("lookFor") == ["lava"], "No autonomous lava search")
    walk = next((r for r in rows if r["phase"] == "exploring" or
                 max(abs(r["pos"][0]-X), abs(r["pos"][2]-Z)) >= 2), None)
    check(walk and walk["cursor"] >= scout["id"] and rows[-1]["phase"] == "exploring"
          and max(abs(rows[-1]["pos"][0]-X), abs(rows[-1]["pos"][2]-Z)) >= 3
          and not rows[-1]["station"], "No verified departure")
    steps = [e for e in events if e["type"] == "mission_step_started"]
    cooks = [e for e in events if e["type"] == "furnace_completed"]
    sites = [row for row in rows if row["station"]]
    if case != "funded":
        check(not steps and not sites and not cooks and "furnace_started" not in types,
              "Control spent supplies or deployed a station")
        return dict(scout=scout["id"], cooked=0)
    check(len(steps) == len(cooks) == types.count("mission_step_verified") == 1,
          "Expected one verified batch")
    step, done = steps[0], cooks[0]
    check(step["id"] < done["id"] < scout["id"] and step["data"].get("portalMeal") is True
          and step["data"]["tool"] == field.SMELT, "Late or unrelated load")
    a, d = step["data"]["arguments"], done["data"]
    check(a["input"] == d["input"] == "minecraft:mutton"
          and a["output"] == d["output"] == "minecraft:cooked_mutton"
          and a["count"] == d["requestedOutput"] == d["collectedOutput"] == 2
          and a["fuel"] == "minecraft:leaf_litter" and a["privateFurnace"] and a["cleanupAfter"]
          and d["placedByHelper"] and d["phase"] == "cleaned" and not d.get("failure")
          and d["station"] == FURNACE and d["ownedStations"] == [], ("Wrong receipt", a, d))
    pos = [int(v) for v in d["position"].split(",")]
    check(sites and all(r["station"]["at"] == pos for r in sites)
          and any(r["station"]["lit"] and step["id"] <= r["cursor"] < done["id"] for r in sites),
          "No lit station at recorded position")
    return dict(scout=scout["id"], cooked=2, station=pos, cleaned=done["id"])


def trial(proc, epoch, cancelled, case):
    setup(proc, epoch, case)
    field_lab.session(proc, epoch)
    cursors = {key: mq.ctl(key)["last"] for key in ("input-log", "events")}
    rows, events = [], []
    start = sample(proc, epoch, cancelled)
    before = mq.call("game.get_state", entities=False)
    check(before["block"] == [X,Y,Z] and before["health"] == before["food"] == 20
          and before["onGround"] and not before["inWater"], "Invalid starting stance")
    cursor = before["cursor"]
    rows.append(dict(pos=before["block"], tick=start["tick"], cursor=cursor,
                     phase="ready", food=20, wet=False, station=None))
    check(mq.call("agent.campaign_start", **GOAL)["active"], "Campaign refused")
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        frame = sample(proc, epoch, cancelled)
        status = mq.call("agent.campaign_status")
        state = mq.call("game.get_state", entities=False)
        check(status["active"] and not status["respawns"] and not status["creativeSeen"]
              and state["health"] == 20 and not state["creative"] and not state["dead"],
              "Changed survival session")
        row = dict(pos=state["block"], tick=frame["tick"], cursor=state["cursor"],
                   phase=status["phase"], food=state["food"], wet=state["inWater"], station=station())
        if not rows or row["phase"] != rows[-1]["phase"] or row["station"] != rows[-1]["station"]:
            emit("sample", **row)
        rows.append(row)
        cursor = extend(events, epoch, cursor, row["cursor"])
        audit(cursors)
        if row["phase"] == "exploring" and max(abs(row["pos"][0]-X), abs(row["pos"][2]-Z)) >= 3:
            break
        time.sleep(.12)
    else:
        raise RuntimeError("No autonomous departure within 90 seconds")
    check(not mq.call("agent.campaign_cancel")["active"], "Still active")
    audit(cursors)
    field_lab.session(proc, epoch)
    proof = verify(case, events, rows)
    check_gear(case, True)
    check(station() is None, "Stranded station")
    return dict(case=case, ticks=rows[-1]["tick"]-start["tick"], retained=kit(case,True), **proof)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=CASES, required=True)
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(disposable(args.version, lambda: interrupted,
                                    scenario=lambda *a: trial(*a, args.case))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
