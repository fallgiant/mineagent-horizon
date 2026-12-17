"""Supplied series-18 first furnace replay. Each case gets one disposable campaign.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/poultry_lab.py VERSION --case flock
Repeat with --case blocked, packed, or scarce. The last two reproduce the
Series 19 carried furnace with three or one available oak plank.
Only a successful shutdown verdict counts.
"""
import argparse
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
from rest_lab import audit, emit, sample
from stair_escape_lab import run as disposable

# Begin immediately after the first pickup. Fund the first furnace so a
# detour must beat a ready craft, without relying on an incidental quarry.
KIT = dict(stone_pickaxe=1, crafting_table=1, stone_axe=1, birch_log=4,
           birch_planks=1, stick=2, chicken=1, cobblestone=8)
KILLS = dict(flock=2, blocked=0, packed=1, scarce=0)
PACKED = ("packed", "scarce")


def kit(case):
    if case not in PACKED:
        return KIT.copy()
    return dict(stone_pickaxe=1, crafting_table=1, stone_axe=1, furnace=1,
                chicken=1, oak_planks=3 if case == "packed" else 1)


GOAL = dict(goal="credits", freshWorld=True, fastStart=True, surveyLakes=True,
            allowBreak=True, allowPlace=True, autoRespawn=False, seconds=150)
STATS = dict(pb_kills="minecraft.killed:minecraft.chicken",
             pb_drops="minecraft.picked_up:minecraft.chicken",
             pb_craft="minecraft.crafted:minecraft.furnace",
             pb_place="minecraft.used:minecraft.furnace",
             pb_break="minecraft.mined:minecraft.furnace")
RAW, COOKED = "minecraft:chicken", "minecraft:cooked_chicken"


def setup(proc, epoch, case):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("difficulty normal")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    supplies = kit(case)
    field.supply(**supplies)
    field.server_items("cooked_chicken", 0)
    for item, count in supplies.items():
        field.server_items(item, count)
    for name, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {name} {stat}")
        field.cmd(f"scoreboard players set @s {name} 0")
        require_test(f"if score @s {name} matches 0")
    if case == "blocked":
        # Leave grazing space inside the enclosure. The barrier blocks
        # pursuit, and a normal chicken cannot leave through the roof.
        field.cmd(f"fill {X+3} {Y} {Z-2} {X+7} {Y+3} {Z+2} glass hollow")
        field.cmd(f"fill {X+4} {Y} {Z-1} {X+6} {Y} {Z+1} air")
        field.expect((X+3, Y, Z), "glass")
        offsets = [(5, 0)]
    elif case in PACKED:
        # Same reachable, unrestrained adult in both fuel conditions.
        offsets = [(2, 0)]
    else:
        offsets = [(3, -1), (4, 2)]
    for x, z in offsets:
        field.cmd(f"summon minecraft:chicken {X+x+.5} {Y} {Z+z+.5}")
    field.ticks(4)
    state = mq.call("game.get_state")
    birds = {e["id"]: e["uuid"] for e in state["entities"] if e["type"] == RAW
             and e["health"] == 4 and e["distance"] <= (5 if case in PACKED else 12) and e["uuid"] and not e["hostile"]}
    check(state["block"] == [X, Y, Z] and state["health"] == state["food"] == 20
          and len(birds) == len(offsets), ("Invalid start", birds))
    emit("fixture", case=case, epoch=epoch, kit=supplies, birds=birds, goal=GOAL)
    return birds


def extend(events, epoch, cursor, until):
    check(until >= cursor, "Regressed event cursor")
    while cursor < until:
        page = mq.call("agent.wait", after=cursor, all=True, limit=min(128, until-cursor))
        check(page["epoch"] == epoch and not page["truncated"] and page["events"], "Missing history")
        for e in page["events"]:
            cursor += 1
            check(e["id"] == cursor <= until, "Discontinuous history")
            events.append(e)
            if e["type"] in ("mission_step_started", "furnace_completed", "target_defeated",
                             "crafting_failed", "furnace_failed", "poultry_collected"):
                emit("receipt", record=e)
            elif e["type"] == "mission_ended":
                n = (e["data"].get("next") or {}).get("batchChicken")
                if n is not None:
                    emit("batch_decision", cursor=e["id"], before=n)
    return cursor


def verify(case, birds, events, load):
    kills = KILLS[case]
    count = 1 + kills
    types = [e["type"] for e in events]
    check(types.count("campaign_started") == 1 and not any(t.endswith("_failed") or t in
          ("world_left", "player_died", "disconnected", "block_mined", "campaign_ended")
          for t in types), ("Interrupted campaign", types))
    attacks, decisions, crafts, smelts, done = set(), [], [], [], []
    pickups = []
    for e in events:
        t, d = e["type"], e["data"]
        if t == "poultry_collected":
            check(case == "packed" and not smelts and not pickups and len(attacks) == 1
                  and d.get("before") == 1 and d.get("chickenLoad") == 2
                  and d.get("animal") == birds[next(iter(attacks))]
                  and isinstance(d.get("tick"), int) and d["tick"] >= 0,
                  ("Invalid inventory receipt", e))
            pickups.append(e["id"])
        if t == "mission_ended":
            n = (d.get("next") or {}).get("batchChicken")
            if n is not None:
                decisions.append((e["id"], n))
        if t == "combat_technique" and d.get("attack"):
            check(d["targetId"] in birds and not crafts and not smelts, "Unrelated or late attack")
            if case in PACKED:
                check(decisions and decisions[0][0] < e["id"], "Missing batch decision before attack")
                check(load and e["id"] <= load["cursor"], "Attack without a later raw pickup receipt")
            attacks.add(d["targetId"])
        if t == "mission_step_started":
            a = d.get("arguments", {})
            if a.get("item") == "minecraft:furnace":
                check(d["tool"] == field.CRAFT and a["count"] == 1, "Unexpected furnace craft")
                crafts.append(e["id"])
            if d.get("tool") == field.SMELT:
                check(a["input"] == RAW and a["output"] == COOKED and a["count"] == count
                      and a["cleanupAfter"] and a["privateFurnace"], ("Wrong load", a))
                if case in PACKED:
                    check(a.get("fuel") == "minecraft:oak_planks", "Unexpected fuel")
                smelts.append(e["id"])
        if t == "furnace_completed":
            check(d["requestedOutput"] == d["collectedOutput"] == count and d["input"] == RAW
                  and d["output"] == COOKED and d["phase"] == "cleaned" and d["placedByHelper"]
                  and d["ownedStations"] == [] and not d.get("failure"), ("Incomplete cook", d))
            done.append(e["id"])
    check(len(smelts) == len(done) == 1 and smelts[0] < done[0], "Expected one cleaned cook")
    if case in PACKED:
        check(not crafts and len(decisions) == kills, "Repeated hunt or replacement furnace")
        check(len(pickups) == kills and all(i < smelts[0] for i in pickups),
              "Missing native pickup receipt before cooking")
    else:
        check(len(crafts) == 1 and crafts[0] < smelts[0], "Expected one furnace craft before cooking")
    check(load and load["raw"] == count and load["cursor"] < smelts[0]
          and (not decisions or decisions[-1][0] <= load["cursor"]), "Missing raw load before cooking")
    check(len(attacks) == kills and sorted(set(n for _, n in decisions)) == list(range(1, count))
          and all(i < (crafts or smelts)[0] for i, _ in decisions), ("Missing pre-furnace hunt proof", attacks, decisions))
    return dict(kills=kills, cooked=count, decisions=decisions, load=load, furnaceCraft=crafts[0] if crafts else None,
                smelt=smelts[0], cleaned=done[0])


def verify_control():
    reply = field.cmd(f"execute if entity @e[type=minecraft:chicken,{PEN}]")
    check(reply.get("chat", [])[-1:] == ["Test passed. Count: 1"],
          ("Expected exactly one surviving chicken", reply))


def trial(proc, epoch, cancelled, case):
    birds = setup(proc, epoch, case)
    cursors = {key: mq.ctl(key)["last"] for key in ("input-log", "events")}
    first = sample(proc, epoch, cancelled)
    cursor, events = first["cursor"], []
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    deadline = time.monotonic() + 145
    load = None
    if case == "scarce":
        # The only permitted input is the single server-verified starting
        # item. An immediate cook may start before the first poll.
        load = dict(raw=1, tick=first["tick"], cursor=first["cursor"])
        emit("load", **load)
    while time.monotonic() < deadline:
        time.sleep(.03 if case in PACKED else .2)
        row = sample(proc, epoch, cancelled)
        status = mq.call("agent.campaign_status")
        check(status["active"] and not status["creativeSeen"] and not status["respawns"], "Stopped early")
        if load is None:
            state = mq.call("game.get_state", entities=False)
            raw = sum(i["count"] for i in state["inventory"] if i["item"] == RAW)
            if raw == 1 + KILLS[case]:
                load = dict(raw=raw, tick=row["tick"], cursor=state["cursor"])
                emit("load", **load)
        audit(cursors)
        previous = len(events)
        cursor = extend(events, epoch, cursor, row["cursor"])
        # A sampled cursor can already include the next mission. The native
        # inventory delta is sequenced with the attack and smelt events.
        for event in events[previous:]:
            if case == "packed" and event["type"] == "poultry_collected":
                d = event["data"]
                load = dict(raw=d["chickenLoad"], tick=d["tick"], cursor=event["id"])
                emit("load", source="native", **load)
        if any(e["type"] == "furnace_completed" for e in events):
            break
    else:
        raise RuntimeError("First cook timed out")
    check(not mq.call("agent.campaign_cancel")["active"], "Campaign still active")
    audit(cursors)
    field_lab.session(proc, epoch)
    proof = verify(case, birds, events, load)
    for name in STATS:
        expected = proof["kills"] if name in ("pb_kills", "pb_drops") else 1
        if name == "pb_craft" and case in PACKED:
            expected = 0
        require_test(f"if score @s {name} matches {expected}")
    field.server_items("chicken", 0)
    field.server_items("cooked_chicken", proof["cooked"])
    field.server_items("furnace", 1)
    field.server_items("crafting_table", 1)
    if case in PACKED:
        field.server_items("oak_planks", 1 if case == "packed" else 0)
    if case == "blocked":
        field.expect((X+3, Y, Z), "glass")
    if case in ("blocked", "scarce"):
        verify_control()
    return dict(case=case, ticks=row["tick"]-first["tick"], **proof)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=tuple(KILLS), required=True)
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
