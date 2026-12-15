"""Supplied wool pickup and two bed crafts in a disposable solo FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/fleece_lab.py VERSION

Add --flock for two white sheep outside reach and one pinned two-bed batch.
Use --early instead for an empty food reserve with four ingots and no shears or wool.
It requires an actual shears craft, both pickups and resumption of food gathering.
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
# Two sheep guarantee 2..6 wool. Four supplied wool covers the minimum
# roll and 20 boards leave exactly two beds after the survival reserves.
FLOCK_KIT = dict(shears=1, white_wool=4, oak_planks=20, cooked_beef=2, ender_eye=14)
EARLY_KIT = dict(iron_ingot=4, stone_axe=1, stone_pickaxe=1, furnace=1, crafting_table=1, oak_planks=3)
FLOCK_TABLE = (X+2, Y, Z+3)
GOAL = dict(goal="credits", freshWorld=True, endBeds=True, autoRespawn=False, autoShelter=False,
            allowBreak=True, allowPlace=True, maxSteps=2, seconds=60)
EARLY_GOAL = dict(GOAL, fastStart=True, surveyLakes=True, maxSteps=8)
STATS = dict(qa_hit="minecraft.custom:minecraft.damage_dealt",
             qa_hurt="minecraft.custom:minecraft.damage_taken",
             qa_kill="minecraft.killed:minecraft.sheep",
             qa_white="minecraft.crafted:minecraft.white_bed",
             qa_red="minecraft.crafted:minecraft.red_bed")


def stats(early):
    return dict(STATS, qa_shears="minecraft.crafted:minecraft.shears") if early else STATS


def prepare(flock=False, early=False):
    table, kit = (FLOCK_TABLE, FLOCK_KIT) if flock else (TABLE, KIT)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    if early:
        check(flock, "Early case requires two sheep")
        kit = EARLY_KIT
        field.expect(table, "air")
    else:
        field.cmd(f"setblock {field.xyz(table)} minecraft:crafting_table")
        field.expect(table, "crafting_table")
    field.supply(**kit)
    for key, stat in stats(early).items():
        field.cmd(f"scoreboard objectives add {key} {stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    for item, count in {"shears":0,"white_wool":0, **kit, "white_bed": 0, "red_bed": 0}.items():
        field.server_items(item, count)
    # No AI freeze, custom name, tether or protection. The floor cannot grow grass.
    animals = [(3.75, -0.1), (3.75, 1.1)] if flock else [(2.0, 0.5)]
    for dx, dz in animals:
        field.cmd(f'summon minecraft:sheep {X+dx} {Y} {Z+dz} {{Tags:["qa_fleece"],Color:0b}}')
    field.ticks(3)


def sample(proc, epoch, cancelled, active, flock=False):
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
    check(len(sheep) == (2 if flock else 1), ("Unexpected observable sheep", sheep))
    result = campaign.get("lastResult") or {}
    return dict(tick=host["ticks"], screen=host["screen"], cursor=state["cursor"],
                food=state["food"], phase=campaign.get("phase"), action=result.get("action"),
                accepted=isinstance(result.get("reply"),dict) and "error" not in result["reply"],
                hp=state["health"], pos=state["block"], sheep=sheep if flock else sheep[0], inventory=inv,
                fleece=campaign["fleece"] if active else dict(clicks=0, attempts=0, woolGained=0))


def remainder(gain, flock=False, early=False):
    if flock:
        check(type(gain) is int and 2 <= gain <= 6, "Expected 2–6 wool from two sheep")
        if early:
            return dict(EARLY_KIT, iron_ingot=2, shears=1, white_wool=gain)
        result = dict(shears=1, white_bed=2, oak_planks=14, cooked_beef=2, ender_eye=14)
        if gain > 2:
            result["white_wool"] = gain-2
        return result
    check(type(gain) is int and 1 <= gain <= 3, "Expected 1–3 wool from one sheep")
    result = dict(shears=1, white_bed=1, red_bed=1, oak_planks=14, cooked_beef=2, ender_eye=14)
    if gain > 1:
        result["white_wool"] = gain-1
    return result


def animals(row, flock):
    sheep = row["sheep"] if flock else [row["sheep"]]
    n = 2 if flock else 1
    check(len(sheep) == len({e["id"] for e in sheep}) == len({e["uuid"] for e in sheep}) == n
          and all(e["uuid"] and e["id"] > 0 and not e["hostile"] and not e["player"]
                  and e["type"] == "minecraft:sheep" and e["health"] == 8 for e in sheep),
          "Missing or injured sheep")
    return sorted((e["id"],e["uuid"]) for e in sheep)


def fixture(start, flock, early=False):
    if early:
        check(flock and start["food"] == start["hp"] == 20, "Expected a full-bar early hunt")
    identities = animals(start, flock)
    sheep = start["sheep"] if flock else [start["sheep"]]
    low, high = (2.75, 4.75) if flock else (0, 2.75)
    check(start["pos"] == [X,Y,Z] and start["inventory"] == (EARLY_KIT if early else FLOCK_KIT if flock else KIT)
          and start["screen"] == "playing" and all(low < e["distance"] <= high for e in sheep)
          and all(start["fleece"][k] == 0 for k in ("clicks","attempts","woolGained")), "Wrong fixture")
    return identities


def verify(rows, page, epoch, flock=False, early=False):
    start, end = rows[0], rows[-1]
    identities = fixture(start, flock, early)
    supplied = start["inventory"].get("white_wool",0)
    jobs = {"shears":1} if early else {"white_bed":2} if flock else {item:1 for item in BEDS}
    n = len(identities)
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in events] == list(range(start["cursor"]+1, page["cursor"]+1)),
          "Incomplete campaign history")
    previous = start
    pickup = second = None
    if flock:
        receipts = end["fleece"].get("receipts")
        check(isinstance(receipts,list) and len(receipts) == 2 and end["fleece"]["clicks"] == 2,
              "Missing per-sheep pickup receipts")
        check(sorted((r["id"],r["uuid"]) for r in receipts)==identities,
              "Fleece receipt for a different animal")
        first, last = receipts
        for r in receipts:
            check(all(type(r[k]) is int for k in ("clickTick","pickupTick","settledTick","woolBefore","woolAfter"))
                  and 0 <= r["clickTick"] < r["pickupTick"] <= r["settledTick"]
                  and 1 <= r["woolAfter"]-r["woolBefore"] <= 3, "Invalid wool receipt")
        check(first["settledTick"] < last["clickTick"] and first["woolBefore"] == supplied
              and first["woolAfter"] == last["woolBefore"]
              and last["woolAfter"] == supplied + end["fleece"]["woolGained"],
              "Unordered clicks or discontinuous wool stock")
    for row in rows:
        x, y, z = row["pos"]
        status = row["fleece"]
        check(0 <= row["tick"]-previous["tick"] <= 25 and row["cursor"] >= previous["cursor"]
              and row["hp"] == 20 and y == Y and abs(x-X) <= (5 if flock else 3) and abs(z-Z) <= 3
              and animals(row,flock) == identities, ("Damage, displacement or sample gap", row))
        check(all(type(status[k]) is int and status[k] >= previous["fleece"][k]
                  for k in ("clicks","attempts","woolGained"))
              and 0 <= status["clicks"] <= status["attempts"] <= n
              and 0 <= status["woolGained"] <= 3*status["clicks"], "Invalid shearing evidence")
        wool = row["inventory"].get("white_wool", 0)
        if flock:
            # Inventory and campaign status are separate reads. A new
            # click can occur after the inventory snapshot. Require both
            # independently sampled stocks AND ordered native receipts.
            if status["clicks"] == 1:
                check(wool <= first["woolAfter"], "Stock exceeds first shearing")
            if status["clicks"] >= 1 and wool == first["woolAfter"] and pickup is None:
                pickup = row
            if status["clicks"] == 2 and wool == last["woolAfter"] and second is None:
                second = row
        elif pickup is None and wool > supplied:
            pickup = row
        previous = row
    gain = end["fleece"]["woolGained"]
    expected = remainder(gain,flock,early)
    check(pickup and pickup["tick"] < end["tick"] and pickup["inventory"].get("white_bed",0) == 0
          and pickup["inventory"]["white_wool"] <= supplied + gain
          and end["screen"] == "playing" and end["inventory"] == expected, "Missing pickup or material mismatch")
    if flock:
        # Require separate pickups against the first and second click.
        # A single high roll is not evidence of two animals yielding wool.
        check(second and pickup["tick"] < second["tick"] and (early or second["tick"] < end["tick"])
              and pickup["pos"][0] > X and first["position"][0] > X
              and second["inventory"].get("white_bed",0) == 0
              and second["inventory"]["white_wool"] == supplied + gain
              and 1 <= pickup["inventory"]["white_wool"] - supplied <= 3
              and 1 <= second["inventory"]["white_wool"] - pickup["inventory"]["white_wool"] <= 3,
              "Missing distinct flock approach or wool pickups")
    pending, completed = None, {}
    for event in events:
        kind, data = event["type"], event["data"]
        check(kind not in ("combat_technique","target_defeated","player_died","disconnected",
                           "block_mined","block_placed","crafting_failed"), ("Unexpected activity", event))
        if kind == "mission_step_started":
            item = data["arguments"]["item"].removeprefix("minecraft:")
            authorized = (data.get("huntShears") is True and data.get("shearSupply") is True
                          and data["arguments"].get("recipeId") == "minecraft:shears"
                          and data["arguments"].get("autoCraftingTable") is False
                          if early else data.get("endBedSupply") is True)
            check(pending is None and authorized and data["tool"] == "crafting.craft"
                  and item in jobs and item not in completed and data["arguments"]["count"] == jobs[item]
                  and (not flock or bool(data["arguments"].get("recipeId"))),
                  "Unexpected mission order")
            pending = item
        elif kind == "crafting_completed":
            check(pending is not None and data["phase"] == "completed" and data["cleanupComplete"] is True
                  and data["failure"] is None and data["ownedTable"] is None
                  and len(data["completed"]) == 1, "Missing borrowed table receipt")
            receipt = data["completed"][0]
            check(receipt["item"] == "minecraft:"+pending and receipt["requestedGain"] == receipt["verifiedGain"] == jobs[pending],
                  "Unverified craft")
            completed[pending], pending = event["id"], None
    check(completed.keys() == jobs.keys() and pending is None, "Missing craft jobs")
    details = dict(secondPickupTick=second["tick"], batchSize=2, receipts=receipts) if flock else {}
    if early:
        verified = [e["id"] for e in events if e["type"]=="mission_step_verified"
                    and e["data"].get("huntShears") is True and e["data"].get("shearSupply") is True
                    and e["data"]["arguments"]["item"] == "minecraft:shears"]
        check(len(verified)==1 and completed["shears"] < verified[0] <= pickup["cursor"],
              "Missing verified early shears craft before wool pickup")
        check(any(r["tick"] < pickup["tick"] and r["screen"] == "playing"
                  and r["inventory"] == dict(EARLY_KIT,iron_ingot=2,shears=1) for r in rows),
              "No independent post-craft shears and iron observation")
        check(all(r["food"] == 20 for r in rows)
              and pickup["inventory"] == dict(EARLY_KIT,iron_ingot=2,shears=1,white_wool=first["woolAfter"])
              and second["inventory"] == expected, "Unexpected early material change")
        check(end["phase"] == "foraging" and end["accepted"] is True
              and end["action"] in ("combat.start_entity","baritone.goto")
              and any(r["phase"]=="shearing" and r["tick"]<end["tick"] for r in rows),
              "No accepted post-shearing forage handoff")
        details = dict(scenario="early", ironSpent=4-expected["iron_ingot"], receipts=receipts,
                       secondPickupTick=second["tick"], handoff=end["action"],
                       craftableBeds=min(gain//3, expected["oak_planks"]//3),
                       bedsAfterSurvivalReserves=0, bedsCrafted=0)
    return dict(sheep=[uuid for _,uuid in identities] if flock else identities[0][1],
                pickupTick=pickup["tick"], woolGained=gain, **details,
                crafts=completed, inventory=expected, elapsedTicks=end["tick"]-start["tick"])


def server_proof(expected, flock=False, early=False):
    n = 2 if flock else 1
    field.expect(FLOCK_TABLE if flock else TABLE, "air" if early else "crafting_table")
    field.inventory(expected)
    for item, count in {"white_bed":0,"white_wool":0,"red_wool":0,"red_bed":0,"mutton":0,**expected}.items():
        field.server_items(item,count)
    field.server_items(f"shears[minecraft:damage={n}]",1)
    server_check(f"execute if entity @e[type=minecraft:sheep,tag=qa_fleece,{PEN}]", f"Test passed. Count: {n}")
    require_test(f"unless entity @e[type=minecraft:item,{PEN}]")
    for key in stats(early):
        count = ({"qa_shears":1} if early else {"qa_white":n, "qa_red":int(not flock)}).get(key,0)
        require_test(f"if score @s {key} matches {count}")


def trial(proc, epoch, cancelled, flock=False, early=False):
    field_lab.session(proc,epoch)
    prepare(flock,early)
    field_lab.session(proc,epoch)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False,flock)]
    policy = EARLY_GOAL if early else GOAL
    emit("start",epoch=epoch,policy=policy,table=None if early else FLOCK_TABLE if flock else TABLE,
         flock=flock,early=early,**rows[0])
    fixture(rows[0],flock,early)
    check(mq.call("agent.campaign_start",**policy)["active"] is True,"Start refused")
    deadline=time.monotonic()+28
    while time.monotonic()<deadline:
        row=sample(proc,epoch,cancelled,True,flock)
        rows.append(row)
        done=row["screen"]=="playing" and (row["inventory"].get("white_bed")==2 if flock
                                               else all(row["inventory"].get(b)==1 for b in BEDS))
        if early:
            # Cancel on the accepted food handoff, before any attack. A
            # missed pickup or a damaged sheep fails the independent proof.
            done = row["phase"] == "foraging"
        elif done:
            # The inventory update may precede completion of the table
            # cleanup. Do not cancel the job while its receipt is pending.
            history = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
            check(history["epoch"] == epoch and history["truncated"] is False, "Lost job history")
            done = sum(e["type"] == "crafting_completed" for e in history["events"]) == (1 if flock else 2)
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
        raise RuntimeError("No early forage handoff within 28 seconds" if early else "Two bed crafts not observed within 28 seconds")
    field_lab.session(proc,epoch)
    audit(cursors)
    page=mq.call("agent.wait",after=rows[0]["cursor"],all=True,limit=128)
    proof=verify(rows,page,epoch,flock,early)
    audit(cursors)
    server_proof(proof["inventory"],flock,early)
    return proof


def run(version, cancelled, flock=False, early=False):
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
                proof = trial(proc, epoch, cancelled, flock or early, early)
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
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--early",action="store_true",help="Craft shears before a food hunt and resume foraging")
    mode.add_argument("--flock",action="store_true",help="Two sheep and one two-bed batch")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        args = parser.parse_args()
        print(json.dumps(run(args.version, lambda: interrupted, args.flock, args.early)), flush=True)
    except Exception as exc:
        print(json.dumps(dict(event="verdict", passed=False, supplied=True, creditsEligible=False, reason=str(exc))), flush=True)
        sys.exit(1)
