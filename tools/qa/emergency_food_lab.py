"""Disposable low-health food recovery with an ordinary AI sheep.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/emergency_food_lab.py VERSION

The credits goal enables emergency provisioning. This supplied fixture is
never credits evidence. Server setup ends before the campaign starts.
"""
import argparse
import json
import math
import os
from pathlib import Path
import signal
import sys
import tempfile
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
from field import X, Y, Z, check
import field_lab
from field_lab import NAME, lab
import mq
from scenarios import server_food

KIT = dict(stone_axe=1, shield=1)
GOAL = dict(goal="credits", freshWorld=True, fastStart=True, allowBreak=True,
            allowPlace=True, autoRespawn=False, seconds=60)
STATS = {"qa_dealt": "minecraft.custom:minecraft.damage_dealt",
         "qa_sheep": "minecraft.killed:minecraft.sheep",
         "qa_meals": "minecraft.used:minecraft.mutton"}
PEN = f"x={X-8},y={Y},z={Z-8},dx=16,dy=8,dz=16"


def emit(event, **row):
    print(json.dumps(dict(event=event, supplied=True, creditsEligible=False, **row)), flush=True)


def require_test(predicate):
    reply = field.cmd("execute " + predicate)
    check(reply.get("chat", [])[-1:] == ["Test passed"], (predicate, reply))


def prepare():
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    check(field.cmd("gamerule minecraft:spawn_mobs")["chat"][-1].endswith(" false"),
          "Unexpected mob spawning")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    field.hungry({})
    check(field.cmd("difficulty")["chat"][-1] == "The difficulty is Normal", "Difficulty")
    # The fast drain ends around 14. A second, slower pulse leaves ample
    # time to remove the effect at exactly ten even at low frame rates.
    if field.player()["food"] > 10:
        field.cmd("effect give @s minecraft:hunger 12 39 true")
        field.until("ten hunger", field.player, lambda p: p["food"] <= 10, 13)
    field.cmd("effect clear @s")
    field.ticks(8)
    server_food(10)
    field.cmd("damage @s 14.6 minecraft:generic")
    field.ticks(24)
    require_test("unless data entity @s active_effects[0]")
    field.supply(**KIT)
    for key, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} {stat}")
        require_test(f"unless score @s {key} matches 1..")
    field.server_items("mutton", 0)
    server_food(10)
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    field.cmd(f"summon minecraft:sheep {X+2.5} {Y} {Z+0.5}")
    field.ticks(4)


def observe(proc, epoch, cancelled, running):
    check(not cancelled() and lab.owns_control(proc, NAME), "Interrupted or lost client")
    server = mq.ctl("status", instance=NAME, timeout=5)["server"]
    bridge = mq.call("mineagent.bridge_status", instance=NAME, timeout=5)
    campaign = mq.call("agent.campaign_status")
    host = mq.ctl("state", instance=NAME, timeout=5)
    state = mq.call("game.get_state")
    check(host["world"] == lab.WORLD and host["dimension"] == server["dimension"]
          == state["dimension"] == lab.credits.OVERWORLD and server["address"] == "local"
          and server["players"] == ["CourseQA2"] and server["name"] == bridge["player"] == "CourseQA2"
          and bridge["instance"] == NAME and bridge["inWorld"] is True
          and epoch and bridge["epoch"] == epoch, "Changed food session")
    check(host["gamemode"] == "survival" and host["screen"] in ("playing", "inventory")
          and not state["dead"] and not state["creative"] and state["inWorld"]
          and not state["inWater"] and state["air"] == 300, "Lost dry survival")
    check(campaign["active"] is running and (not running or
          (not campaign["creativeSeen"] and campaign["respawns"] == 0)), "Interrupted campaign")
    counts = {}
    for stack in state["inventory"]:
        key = stack["item"].removeprefix("minecraft:")
        counts[key] = counts.get(key, 0) + stack["count"]
    x, y, z = state["block"]
    check(abs(x-X) <= 8 and abs(z-Z) <= 8 and Y <= y <= Y+2, "Left test pen")
    living = [e for e in state["entities"] if e["health"] is not None and e["health"] > 0
              and abs(e["pos"][0]-X-.5) <= 8.5 and abs(e["pos"][2]-Z-.5) <= 8.5
              and Y <= e["pos"][1] <= Y+8]
    return dict(tick=host["ticks"], hp=state["health"], food=state["food"], inventory=counts,
                pos=state["block"], living=living, cursor=state["cursor"], phase=campaign.get("phase"))


def initial_target(row):
    check(row["pos"] == [X, Y, Z] and math.isclose(row["hp"], 5.4, abs_tol=.001)
          and row["food"] == 10 and row["inventory"] == KIT and len(row["living"]) == 1,
          ("Invalid emergency start", row))
    target = row["living"][0]
    check(target["type"] == "minecraft:sheep" and target["health"] == 8 and target["uuid"]
          and 0 < target["distance"] <= 7 and not target["hostile"] and not target["player"],
          "Expected one healthy nearby sheep")
    return target


def verify(rows, page, epoch):
    first = rows[0]
    target = initial_target(first)
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= rows[-1]["cursor"]
          and [e["id"] for e in page["events"]] == list(range(first["cursor"]+1, page["cursor"]+1)),
          "Incomplete session history")
    hits = []
    for e in page["events"]:
        data = e["data"]
        check(e["type"] not in ("player_died", "disconnected", "block_mined", "block_placed"),
              ("Interrupted or edited test", e))
        if e["type"] == "combat_technique" and data.get("attack"):
            check(data["targetId"] == target["id"], "Unrelated attack")
            hits.append(e["id"])
        if e["type"] == "target_defeated":
            victim = data["target"]
            check(victim["uuid"] == target["uuid"] and victim["id"] == target["id"]
                  and victim["health"] == 0, "Unrelated defeat")
    check(hits, "Missing target-specific attack")
    pickup = None
    prev = first
    for row in rows:
        check(0 <= row["tick"]-prev["tick"] <= 18 and row["hp"] >= first["hp"]
              and all(e["id"] == target["id"] and e["uuid"] == target["uuid"] for e in row["living"]),
              ("Unsafe or unobserved interval", row))
        check(all(k in KIT or k == "mutton" or k.endswith("_wool") for k in row["inventory"]),
              "Unexpected inventory")
        if pickup is None and row["inventory"].get("mutton", 0):
            check(row["food"] <= 10 and row["cursor"] >= hits[0], "Missing distinct pickup")
            pickup = row
        prev = row
    final = rows[-1]
    check(pickup and pickup["tick"] < final["tick"] and not final["living"]
          and final["food"] > first["food"] and final["food"] > pickup["food"]
          and pickup["inventory"]["mutton"] == final["inventory"].get("mutton", 0)+1,
          "No verified meal from the sheep")
    return dict(sheepId=target["id"], attacks=len(hits), pickupTick=pickup["tick"],
                eatTick=final["tick"], foodBefore=first["food"], foodAfter=final["food"],
                healthBefore=first["hp"], healthAfter=final["hp"])


def trial(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    prepare()
    rows = [observe(proc, epoch, cancelled, False)]
    emit("start", **rows[0])
    initial_target(rows[0])
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    # Observation only until the first gain. No commands, movement, item
    # injection, forced target selection, healing or cleanup during the run.
    deadline = time.monotonic()+45
    pickup_count = gain_tick = None
    while time.monotonic() < deadline:
        row = observe(proc, epoch, cancelled, True)
        rows.append(row)
        emit("sample", **row)
        count = row["inventory"].get("mutton", 0)
        if pickup_count is None and count:
            pickup_count = count
        if row["food"] > 10:
            # Food and inventory updates can arrive in adjacent packets.
            if gain_tick is None:
                gain_tick = row["tick"]
            if count != pickup_count or row["tick"] - gain_tick >= 10:
                break
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still active")
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    proof = verify(rows, page, epoch)
    field_lab.session(proc, epoch)
    # One eight-HP sheep accounts for all credited damage. The server
    # independently confirms a kill and consumption of exactly one drop.
    for key, count in (("qa_dealt", 80), ("qa_sheep", 1), ("qa_meals", 1)):
        require_test(f"if score @s {key} matches {count}")
    field.server_items("mutton", rows[-1]["inventory"].get("mutton", 0))
    server_food(proof["foodAfter"])
    return dict(**proof, damageTenths=80, serverMeals=1, serverKills=1)


def run(version, cancelled):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="emergency-food-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="emergency-food-", dir="/tmp") as tmp:
        game, runtime = Path(home), Path(tmp)
        lab.copy_world(game)
        previous = mq.RUN
        try:
            mq.RUN = runtime/"horizon-mineagent"
            mq.RUN.mkdir(mode=0o700)
            check(not cancelled(), "Interrupted")
            proc = lab.launch(game, folder, runtime)
            try:
                lab.wait_course(proc, cancelled)
                epoch = field_lab.session(proc)
                proof = trial(proc, epoch, cancelled)
                field_lab.session(proc, epoch)
                mq.call("agent.stop", reason="emergency food complete")
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(event="verdict", passed=True, supplied=True, creditsEligible=False, instance=NAME, epoch=epoch, **proof)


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
        print(json.dumps(run(parser.parse_args().version, lambda: interrupted)), flush=True)
    except Exception as exc:
        print(json.dumps(dict(event="verdict", passed=False, supplied=True, creditsEligible=False, reason=str(exc))), flush=True)
        sys.exit(1)
