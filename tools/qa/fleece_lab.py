"""Supplied wool pickup and two bed crafts in a disposable solo FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/fleece_lab.py VERSION

No game commands or additional supplies during the campaign. Never credits evidence.
"""
import argparse
import json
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
from emergency_food_lab import PEN, require_test
from rest_lab import audit, emit
from scenarios import server_check

TABLE = (X, Y, Z+2)
KIT = dict(shears=1, white_wool=2, red_wool=3, oak_planks=20, cooked_beef=2, ender_eye=14)
BEDS = {"white_bed", "red_bed"}
GOAL = dict(goal="credits", freshWorld=True, endBeds=True, autoRespawn=False, autoShelter=False,
            allowBreak=True, allowPlace=True, maxSteps=2, seconds=60)
STATS = dict(qa_hit="minecraft.custom:minecraft.damage_dealt",
             qa_hurt="minecraft.custom:minecraft.damage_taken",
             qa_kill="minecraft.killed:minecraft.sheep",
             qa_white="minecraft.crafted:minecraft.white_bed",
             qa_red="minecraft.crafted:minecraft.red_bed")


def prepare():
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    field.cmd(f"setblock {field.xyz(TABLE)} minecraft:crafting_table")
    field.expect(TABLE, "crafting_table")
    field.supply(**KIT)
    for key, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} {stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    for item, count in {**KIT, "white_bed": 0, "red_bed": 0}.items():
        field.server_items(item, count)
    # No AI freeze, custom name, tether or protection. The floor cannot grow grass.
    field.cmd(f'summon minecraft:sheep {X+2.0} {Y} {Z+0.5} {{Tags:["qa_fleece"],Color:0b}}')
    field.ticks(3)


def sample(proc, epoch, cancelled, active):
    check(not cancelled() and lab.owns_control(proc, NAME), "Interrupted or lost client")
    host = mq.ctl("state")
    server = mq.ctl("status")["server"]
    bridge = mq.call("mineagent.bridge_status")
    state = mq.call("game.get_state")
    campaign = mq.call("agent.campaign_status")
    check(host["world"] == field_lab.WORLD and server["address"] == "local"
          and host["dimension"] == server["dimension"] == state["dimension"] == lab.credits.OVERWORLD
          and server["players"] == ["CourseQA2"] and bridge["player"] == server["name"] == "CourseQA2"
          and state["instance"] == bridge["instance"] == NAME and epoch and bridge["epoch"] == epoch
          and bridge["inWorld"] and state["inWorld"] and host["gamemode"] == "survival"
          and not host["paused"] and not state["dead"] and not state["creative"]
          and not state["inWater"] and state["air"] == 300, "Lost dry solo Survival")
    check(campaign["active"] is active and (not active or (
          campaign["creativeSeen"] is False and campaign["respawns"] == 0)), "Interrupted campaign")
    inv = {}
    for stack in state["inventory"]:
        key = stack["item"].removeprefix("minecraft:")
        inv[key] = inv.get(key, 0) + stack["count"]
    sheep = [e for e in state["entities"] if e["type"] == "minecraft:sheep"
             and abs(e["pos"][0]-X-.5) <= 8.5 and abs(e["pos"][2]-Z-.5) <= 8.5
             and Y <= e["pos"][1] <= Y+8]
    check(len(sheep) == 1, ("Expected one observable sheep", sheep))
    return dict(tick=host["ticks"], screen=host["screen"], cursor=state["cursor"],
                hp=state["health"], pos=state["block"], sheep=sheep[0], inventory=inv,
                fleece=campaign["fleece"] if active else dict(clicks=0, attempts=0, woolGained=0))


def remainder(gain):
    check(type(gain) is int and 1 <= gain <= 3, "Expected 1–3 wool from one sheep")
    result = dict(shears=1, white_bed=1, red_bed=1, oak_planks=14, cooked_beef=2, ender_eye=14)
    if gain > 1:
        result["white_wool"] = gain-1
    return result


def verify(rows, page, epoch):
    start, end = rows[0], rows[-1]
    sheep = start["sheep"]
    check(start["pos"] == [X,Y,Z] and start["inventory"] == KIT and start["screen"] == "playing"
          and sheep["uuid"] and 0 < sheep["distance"] <= 2.75 and not sheep["hostile"]
          and not sheep["player"] and sheep["type"] == "minecraft:sheep", "Wrong fixture")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in events] == list(range(start["cursor"]+1, page["cursor"]+1)),
          "Incomplete campaign history")
    previous = start
    pickup = None
    for row in rows:
        x, y, z = row["pos"]
        status = row["fleece"]
        check(0 <= row["tick"]-previous["tick"] <= 25 and row["cursor"] >= previous["cursor"]
              and row["hp"] == 20 and y == Y and abs(x-X) <= 3 and abs(z-Z) <= 3
              and row["sheep"]["id"] == sheep["id"] and row["sheep"]["uuid"] == sheep["uuid"]
              and row["sheep"]["health"] == 8, ("Damage, displacement or sample gap", row))
        check(all(type(status[k]) is int and status[k] >= previous["fleece"][k]
                  for k in ("clicks","attempts","woolGained"))
              and 0 <= status["clicks"] <= status["attempts"] <= 1
              and 0 <= status["woolGained"] <= 3*status["clicks"], "Invalid shearing evidence")
        if pickup is None and row["inventory"].get("white_wool", 0) > KIT["white_wool"]:
            pickup = row
        previous = row
    gain = end["fleece"]["woolGained"]
    expected = remainder(gain)
    check(pickup and pickup["tick"] < end["tick"] and pickup["inventory"].get("white_bed",0) == 0
          and pickup["inventory"]["white_wool"] <= KIT["white_wool"] + gain
          and end["screen"] == "playing" and end["inventory"] == expected, "Missing pickup or material mismatch")
    pending, completed = None, {}
    for event in events:
        kind, data = event["type"], event["data"]
        check(kind not in ("combat_technique","target_defeated","player_died","disconnected",
                           "block_mined","block_placed","crafting_failed"), ("Unexpected activity", event))
        if kind == "mission_step_started":
            item = data["arguments"]["item"].removeprefix("minecraft:")
            check(pending is None and data.get("endBedSupply") is True and data["tool"] == "crafting.craft"
                  and item in BEDS and item not in completed and data["arguments"]["count"] == 1,
                  "Unexpected mission order")
            pending = item
        elif kind == "crafting_completed":
            check(pending is not None and data["phase"] == "completed" and data["cleanupComplete"] is True
                  and data["failure"] is None and data["ownedTable"] is None
                  and len(data["completed"]) == 1, "Missing borrowed table receipt")
            receipt = data["completed"][0]
            check(receipt["item"] == "minecraft:"+pending and receipt["requestedGain"] == receipt["verifiedGain"] == 1,
                  "Unverified craft")
            completed[pending], pending = event["id"], None
    check(set(completed) == BEDS and pending is None, "Missing bed jobs")
    return dict(sheep=sheep["uuid"], pickupTick=pickup["tick"], woolGained=gain,
                crafts=completed, inventory=expected, elapsedTicks=end["tick"]-start["tick"])


def server_proof(expected):
    field.expect(TABLE, "crafting_table")
    field.inventory(expected)
    for item, count in {"white_wool":0,"red_wool":0,"mutton":0,**expected}.items():
        field.server_items(item,count)
    field.server_items("shears[minecraft:damage=1]",1)
    server_check(f"execute if entity @e[type=minecraft:sheep,tag=qa_fleece,{PEN}]", "Test passed. Count: 1")
    require_test(f"unless entity @e[type=minecraft:item,{PEN}]")
    for key in STATS:
        require_test(f"if score @s {key} matches {int(key in ('qa_red','qa_white'))}")


def trial(proc, epoch, cancelled):
    field_lab.session(proc,epoch)
    prepare()
    field_lab.session(proc,epoch)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    emit("start",epoch=epoch,policy=GOAL,table=TABLE,**rows[0])
    check(rows[0]["inventory"]==KIT and rows[0]["sheep"]["distance"]<=2.75, "Bad start")
    check(mq.call("agent.campaign_start",**GOAL)["active"] is True,"Start refused")
    deadline=time.monotonic()+28
    while time.monotonic()<deadline:
        row=sample(proc,epoch,cancelled,True)
        rows.append(row)
        done=row["screen"]=="playing" and all(row["inventory"].get(b)==1 for b in BEDS)
        if done:
            # The inventory update may precede completion of the table
            # cleanup. Do not cancel the job while its receipt is pending.
            history = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
            check(history["epoch"] == epoch and history["truncated"] is False, "Lost job history")
            done = sum(e["type"] == "crafting_completed" for e in history["events"]) == 2
        if done:
            stopped=mq.call("agent.campaign_cancel")
        emit("sample",**row)
        if done:
            check(stopped["active"] is False and stopped["phase"]=="cancelled","No cancellation receipt")
            break
        if len(rows)%10==0:
            audit(cursors)
        time.sleep(.04)
    else:
        raise RuntimeError("Two bed crafts not observed within 28 seconds")
    field_lab.session(proc,epoch)
    audit(cursors)
    page=mq.call("agent.wait",after=rows[0]["cursor"],all=True,limit=128)
    proof=verify(rows,page,epoch)
    audit(cursors)
    server_proof(proof["inventory"])
    return proof


def run(version, cancelled):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="fleece-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="fleece-", dir="/tmp") as tmp:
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
                mq.call("agent.stop", reason="fleece complete")
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(event="verdict", version=version, passed=True, supplied=True, creditsEligible=False, instance=NAME, epoch=epoch, **proof)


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
