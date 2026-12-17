"""One table for a fully funded survival armor batch on disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/armor_batch_lab.py VERSION

Only the shutdown verdict counts. This supplied step never qualifies for credits.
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
from field import X, Y, Z, check
from rest_lab import emit
from stair_escape_lab import run as disposable

POLICY = dict(goal="dragon", freshWorld=True, allowBreak=True, allowPlace=True,
              autoRespawn=False, surveyLakes=False, fastStart=False, explore=False,
              maxSteps=1, maxAttempts=1, seconds=90)
ARMOR = dict(chest="iron_chestplate", legs="iron_leggings", head="iron_helmet", feet="iron_boots")
BASE = dict(iron_pickaxe=1, stone_axe=1, cooked_beef=3, crafting_table=1)
KIT = dict(BASE, iron_ingot=24)
ITEMS = [dict(item="minecraft:" + item, count=1) for item in ARMOR.values()]
TABLE = "minecraft:crafting_table"
# A nested table cleanup job starts with placementClicks=0. Count successful
# placements, breaks, pickups and recipes independently on the server.
STATS = dict(ab_placed="minecraft.used:" + TABLE.replace(":", "."), ab_broken="minecraft.mined:" + TABLE.replace(":", "."),
             ab_recovered="minecraft.picked_up:" + TABLE.replace(":", "."),
             **{"ab_" + slot: "minecraft.crafted:minecraft." + item for slot, item in ARMOR.items()})


def receipt(predicate):
    reply = field.cmd("execute " + predicate)
    check(reply.get("chat", [])[-1:] == ["Test passed"], (predicate, reply))
    return predicate


def station():
    blocks = mq.ctl("blocks", X-8, Y, Z-8, X+8, Y+8, Z+8)["blocks"]
    check(not blocks or len(blocks) == 1 and blocks[0][3].split("[")[0] == TABLE,
          ("Unexpected worksite", blocks))
    return blocks[0][:3] if blocks else None


def batch(step):
    args = step["arguments"]
    check(step["tool"] == field.CRAFT and step["kind"] == "craft"
          and args["items"] == ITEMS and args["autoCraftingTable"] is True
          and args["cleanupPlacedTable"] is True
          and step["verify"] == [dict(i, kind="inventory") for i in ITEMS],
          ("Expected four funded armor recipes and inventory conditions", step))


def setup(proc, epoch):
    field_lab.session(proc, epoch)
    field.reset()
    field.supply(**KIT)
    for item, n in KIT.items():
        field.server_items(item, n)
    field.server_items("*", 0, slots="armor.*")
    check(station() is None, "Existing table")
    for key, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} {stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        receipt(f"if score @s {key} matches 0")
    hint = mq.call("agent.progression", **POLICY, pinnedGather=True)["next"]
    emit("fixture", epoch=epoch, kit=KIT, policy=POLICY, hint=hint, stats=STATS)
    batch(hint)


def verify(epoch, cursor, page, site):
    check(site and len(site) == 3 and abs(site[0]-X) <= 8 and Y <= site[1] <= Y+8
          and abs(site[2]-Z) <= 8, ("Missing live table", site))
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False
          and [e["id"] for e in events] == list(range(cursor+1, page["cursor"]+1)),
          "Discontinuous history")
    order = ["campaign_started", "mission_started", "job_started", "mission_step_started",
             "crafting_started", "crafting_completed", "job_completed", "mission_step_verified",
             "mission_ended", "campaign_ended"]
    types = [e["type"] for e in events]
    check([t for t in types if t in order] == order and not any(
        t.endswith("_failed") or t in ("player_died", "world_left", "disconnected", "job_cancelled")
        for t in types), ("Expected one uninterrupted craft job", types))
    d = {e["type"]: e["data"] for e in events if e["type"] in order}
    step = d["mission_step_started"]
    batch(step)
    job = d["job_started"]
    result = d["crafting_completed"]
    check(job["id"] and job["id"] == d["job_completed"]["id"] and job["tool"] == field.CRAFT
          and d["job_completed"]["result"] == result and step == d["mission_step_verified"]
          and d["mission_ended"]["steps"] == d["campaign_ended"]["steps"] == 1
          and d["campaign_ended"]["phase"] == "attempt_limit"
          and d["crafting_started"]["items"] == result["requested"] == ITEMS,
          "Inconsistent job, step or campaign boundary")
    completed = result["completed"]
    check(len(completed) == len(ITEMS) and all(
        row["index"] == i and row["item"] == ITEMS[i]["item"]
        and row["verifiedGain"] == row["requestedGain"] == 1 for i, row in enumerate(completed)),
        ("Missing armor gain", completed))
    clean = result["cleanup"]
    check(result["phase"] == "completed" and result["cleanupComplete"] is True
          and result["ownedTable"] is None and result["ownedStations"] == clean["ownedStations"] == []
          and clean["station"] == TABLE and clean["placedByHelper"] is True
          and clean["position"] == ", ".join(map(str, site)) and clean["phase"] == "cleaned"
          and not clean.get("failure") and not result.get("failure"), ("Incomplete pickup", result))
    return dict(job=job["id"], position=site, crafted=completed, cleanup=clean)


def finish(site):
    check(station() is None and mq.ctl("state")["screen"] == "playing", "Stranded helper or open menu")
    field.expect(site, "air")
    field.inventory(dict(BASE, **dict.fromkeys(ARMOR.values(), 1)))
    for item, n in BASE.items():
        field.server_items(item, n)
    field.server_items("iron_ingot", 0)
    for slot, item in ARMOR.items():
        field.server_items(item, 1, slots="armor." + slot)
    receipt("unless entity @e[type=minecraft:item,distance=..15]")
    proofs = {}
    for key in STATS:
        proofs[key] = receipt(f"if score @s {key} matches 1")
    return dict(server=proofs, equipped=ARMOR, placements=1, recovered=1)


def trial(proc, epoch, cancelled):
    def guard():
        check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME),
              "Interrupted or lost isolated client")
        state = field.guard()
        check(state["gamemode"] == "survival" and state["player"]["health"] == 20
              and mq.call("mineagent.bridge_status")["epoch"] == epoch, "Session changed")
        return state["ticks"]

    check(not cancelled(), "Interrupted before setup")
    setup(proc, epoch)
    start = guard()
    cursor = mq.call("game.get_state", entities=False)["cursor"]
    check(mq.call("agent.campaign_start", **POLICY).get("active") is True, "Campaign refused")
    site = None
    deadline = time.monotonic() + 95
    while time.monotonic() < deadline:
        tick = guard()
        status = mq.call("agent.campaign_status")
        check(status["creativeSeen"] is False and status["respawns"] == 0, "Creative mode or respawn")
        pos = station()
        if pos and not site:
            field.expect(pos, "crafting_table")
            site = pos
            emit("placed", tick=tick, position=site)
        if pos:
            check(pos == site, "Table moved")
        if status["active"] is False:
            break
        time.sleep(.1)
    else:
        raise RuntimeError("Campaign timeout")
    page = mq.call("agent.wait", after=cursor, all=True, limit=128)
    emit("history", events=page["events"])
    proof = verify(epoch, cursor, page, site)
    field_lab.session(proc, epoch)
    result = finish(site)
    guard()
    return dict(**proof, **result, ticks=tick-start)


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
