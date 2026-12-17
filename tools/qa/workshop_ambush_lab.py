"""Require proactive furnace closure and a sword counterhit against a real zombie.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2030 --seconds 210 -- python3 -B -u tools/qa/workshop_ambush_lab.py VERSION

Supplied disposable solo lab only. The unmodified zombie is summoned before
the campaign begins. No commands, damage injection or outside assistance
during the trial. Server damage history covers the entire interval.
"""
import argparse
import json
import math
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import field_lab
import mq
from archer_lab import server_line
from end_arena import damage_baseline, stopped_hurts
from field import X, Y, Z, check
from field_lab import NAME, lab
from furnace_defense_lab import loaded
from pillager_meal_lab import kit
from rest_lab import audit, emit
from retreat_meal_lab import ORIGIN, PEN, run

POLICY = dict(goal="iron", count=1, freshWorld=True, seconds=60,
              autoRespawn=False, allowBreak=True, allowPlace=True)
KIT = dict(iron_sword=1, raw_iron=1, coal=1, stone_pickaxe=1, furnace=1)
GEAR = kit("zombie")
REASON = "workshop_interrupted_by_threat"


def prepare():
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("time set 18000")
    field.cmd(f"fill {X-34} {Y-1} {Z-16} {X+34} {Y+9} {Z+16} glass hollow")
    field.cmd(f"fill {X-33} {Y-1} {Z-15} {X+33} {Y-1} {Z+15} smooth_stone")
    field.cmd("difficulty normal")
    check(server_line("difficulty")=="The difficulty is Normal"
          and server_line("gamerule minecraft:spawn_mobs").endswith(" false"),
          "Invalid arena rules")
    field.supply(**KIT)
    for slot, item in GEAR.values():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
        field.server_items(item, 1, slots=slot)
    check(server_line(f"execute unless entity @e[type=!minecraft:player,{PEN}]")=="Test passed",
          "Occupied arena")
    field.ticks(5)


def observe(proc, epoch, cancelled, active):
    check(not cancelled() and lab.owns_control(proc,NAME), "Interrupted or lost client")
    host = field.guard()
    bridge = mq.call("mineagent.bridge_status")
    state = mq.call("game.get_state")
    campaign = mq.call("agent.campaign_status")
    check(bridge["player"]==state["player"]=="CourseQA2" and bridge["epoch"]==epoch
          and bridge["instance"]==NAME and state["dimension"]==lab.credits.OVERWORLD
          and host["gamemode"]=="survival" and not host["paused"] and not host["player"]["effects"]
          and state["inWorld"] and not state["creative"] and not state["dead"]
          and campaign["active"] is active
          and (not active or campaign["respawns"]==0 and not campaign["creativeSeen"]),
          "Session or player changed")
    inv = {i["slot"]:i["item"] for i in state["inventory"]}
    check(all(inv.get(i)=="minecraft:"+item for i,(_,item) in GEAR.items())
          and "minecraft:iron_sword" in inv.values(), "Armor, shield or sword missing")
    mobs = [e for e in state["entities"] if e["hostile"] or e["player"]]
    check(len(mobs)==1 and mobs[0]["type"]=="minecraft:zombie" and not mobs[0]["player"],
          "Missing zombie or extra attacker")
    e = mobs[0]
    job = state.get("job") or {}
    burning = None
    if host["screen"]=="container" and job.get("tool")=="furnace.smelt":
        menu = mq.call("inventory.get")
        if loaded(state,menu):
            cells = mq.ctl("blocks",X-5,Y,Z-5,X+5,Y+2,Z+5)["blocks"]
            furnaces = [b for b in cells if b[3].split("[")[0]=="minecraft:furnace"]
            if len(furnaces)==1 and "lit=true" in furnaces[0][3]:
                burning = furnaces[0][:3]
    return dict(tick=host["ticks"], host=host["screen"], screen=state["screen"], hp=state["health"],
                pos=state["position"], cursor=state["cursor"], job=job.get("id"), lit=burning,
                held=inv.get(state["selected"]), mob=e["id"], uuid=e["uuid"],
                mobPos=e["pos"], mobHP=e["health"], gap=math.dist(state["position"],e["pos"]))


def verify(rows, job, damage, page, epoch):
    start = rows[0]
    check(start["hp"]==start["mobHP"]==20 and start["uuid"] and start["gap"]>=14
          and start["host"]=="playing" and not start["job"]
          and math.dist(start["pos"],ORIGIN)<.1, "Missing genuine pursuit start")
    check(all((r["mob"],r["uuid"])==(start["mob"],start["uuid"]) and r["hp"]==20
              and 0<=r["mobHP"]<=20 and math.isclose(r["gap"],math.dist(r["pos"],r["mobPos"]))
              for r in rows) and all(0<=b["tick"]-a["tick"]<=18 and b["cursor"]>=a["cursor"]
              for a,b in zip(rows,rows[1:])), "Discontinuous observation, damage or changed mob")
    check(damage["available"] is True and damage["method"]=="paired_drains"
          and damage["scope"]=="setup_to_stop" and damage["possiblyTruncated"] is False
          and all(hit["taken"]==0 for hit in damage["records"]), "Unverified or damaging encounter")
    work = next((r for r in rows if r["lit"] and r["job"] and r["host"]=="container"
                 and r["screen"] and r["mobHP"]==20 and r["gap"]>8), None)
    check(work, "Never observed raw iron in an open, burning furnace before contact")
    result = job["result"]
    check(job["id"]==work["job"] and job["tool"]=="furnace.smelt" and job["state"]=="failed"
          and result["failure"]==REASON and result["threatId"]==start["mob"]
          and result["closedScreen"] is True and result["cleanupComplete"] is False
          and 1<=result["closeAttempts"]<=3, "Missing proactive close receipt")
    events = page["events"]
    check(page["epoch"]==epoch and not page["truncated"] and page["cursor"]>=rows[-1]["cursor"]
          and [e["id"] for e in events]==list(range(start["cursor"]+1,page["cursor"]+1))
          and not any(e["type"] in ("player_died","player_damaged","world_left","disconnected")
                      for e in events), "Lost or damaging native history")
    receipts = [e for e in events if e["type"]=="workshop_interrupted"]
    check(len(receipts)==1 and receipts[0]["data"]["failure"]==REASON
          and receipts[0]["data"]["threatId"]==start["mob"]
          and work["cursor"]<receipts[0]["id"], "Unmatched threat interruption")
    closed = next((r for r in rows if r["cursor"]>=receipts[0]["id"] and r["host"]=="playing"
                   and not r["screen"] and not r["job"]), None)
    check(closed and closed["gap"]<=9 and closed["mobHP"]==20
          and math.dist(work["mobPos"],closed["mobPos"])>=2,
          "Missing advancing enemy and verified close before combat")
    hit = rows[-1]
    check(hit["host"]=="playing" and not hit["screen"] and hit["held"]=="minecraft:iron_sword"
          and hit["mobHP"]<20 and hit["gap"]<6 and 0<hit["tick"]-closed["tick"]<=120
          and all(r["mobHP"]==20 for r in rows[:-1]), "No prompt sword counterhit")
    return dict(job=job["id"], threatId=start["mob"], furnace=work["lit"],
                closeGap=closed["gap"], counterTicks=hit["tick"]-closed["tick"],
                health=hit["hp"], zombieHealth=hit["mobHP"])


def trial(proc, epoch, cancelled):
    field_lab.session(proc,epoch)
    prepare()
    field_lab.session(proc,epoch)
    baseline = damage_baseline(epoch)
    check(baseline["setup"]["available"] and not baseline["setup"]["possiblyTruncated"],
          "Missing server hurt log")
    check("Summoned" in server_line(f"summon minecraft:zombie {X+22.5} {Y} {Z+.5}"),
          "Zombie summon failed")
    cursors = {key:mq.ctl(key)["last"] for key in ("input-log","events")}
    start = observe(proc,epoch,cancelled,False)
    rows = [start]
    emit("start",epoch=epoch,policy=POLICY,kit=KIT,gear=GEAR,**start)
    check(mq.call("agent.campaign_start",**POLICY)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+35
    while time.monotonic()<deadline:
        row = observe(proc,epoch,cancelled,True)
        rows.append(row)
        emit("sample",**row)
        if row["mobHP"]<20 or row["hp"]<20:
            break
        time.sleep(.05)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign remained active")
    audit(cursors)
    damage = stopped_hurts(baseline,epoch)
    page = mq.call("agent.wait",after=start["cursor"],all=True,limit=128)
    job_id = next((r["job"] for r in rows if r["lit"]),None)
    emit("history",damage=damage,events=[(e["id"],e["type"]) for e in page["events"]])
    check(job_id,"No loaded furnace before combat")
    job = mq.call("agent.job_get",id=job_id)
    emit("job",job=job)
    return verify(rows,job,damage,page,epoch)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        print(json.dumps(run(parser.parse_args().version, lambda: interrupted, trial_fn=trial)),flush=True)
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
