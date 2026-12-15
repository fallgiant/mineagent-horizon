"""Supplied series-6 melee pursuit in an isolated, disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/retreat_meal_lab.py VERSION

Two ordinary adult zombies. No driving, targeting, commands, healing or
restocking between campaign handoff and cancellation. Never credits evidence.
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
from archer_lab import read_data, server_line
from emergency_food_lab import emit, require_test
from end_arena import damage_baseline, stopped_hurts
from rest_lab import audit
from scenarios import server_food

PORK = "cooked_porkchop"
HP = 12.72
ORIGIN = [X+.5,Y,Z+.5]
PEN = f"x={X-33},y={Y},z={Z-15},dx=66,dy=8,dz=30"
ZOMBIES = f"@e[type=minecraft:zombie,tag=meal_qa,{PEN}]"
POLICY = dict(goal="credits",freshWorld=True,fastStart=True,autoRespawn=False,
              allowBreak=False,allowPlace=False,seconds=60)


def prepare():
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("time set 18000")
    field.cmd(f"fill {X-34} {Y-1} {Z-16} {X+34} {Y+9} {Z+16} glass hollow")
    field.cmd(f"fill {X-33} {Y-1} {Z-15} {X+33} {Y-1} {Z+15} smooth_stone")
    field.cmd("difficulty normal")
    check(server_line("difficulty")=="The difficulty is Normal"
          and server_line("gamerule minecraft:spawn_mobs").endswith(" false"),"Invalid arena rules")
    # A moderate pulse drains saturation and leaves about 13 ticks per hunger point.
    field.cmd("effect give @s minecraft:hunger 35 59 true")
    field.until("15 food",field.player,lambda p:p["food"]<=15,35)
    field.cmd("effect clear @s")
    server_food(15)
    # Positive control for the independent damage statistic. The integrated
    # server awards round(damage * 10) points, including the setup hit.
    field.cmd("scoreboard objectives add meal_hurt minecraft.custom:minecraft.damage_taken")
    field.cmd("scoreboard players set @s meal_hurt 0")
    require_test("if score @s meal_hurt matches 0")
    field.cmd("damage @s 7.28 minecraft:generic")
    field.ticks(25)
    require_test("if score @s meal_hurt matches 73")
    for dx in (-32,0,8):
        field.expect((X+dx,Y-1,Z),"smooth_stone")
        field.expect((X+dx,Y,Z),"air")
    require_test("unless data entity @s active_effects[0]")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    field.cmd(f"scoreboard objectives add meal_pork minecraft.used:minecraft.{PORK}")
    require_test("unless score @s meal_pork matches 1..")
    field.cmd(f"item replace entity @s hotbar.0 with minecraft:{PORK}")
    field.cmd("item replace entity @s weapon.offhand with minecraft:shield")
    field.server_items(PORK,1)
    field.server_items("shield",1,slots="weapon.offhand")
    server_food(15)
    check(math.isclose(read_data("Health"),HP,abs_tol=.001) and math.dist(read_data("Pos"),ORIGIN)<.1,
          "Incorrect initial health or position")


def spawn():
    for dx,dz in ((7,-1),(8,1)):
        line=server_line(f'summon zombie {X+dx+.5} {Y} {Z+dz+.5} {{IsBaby:0b,Tags:["meal_qa"]}}')
        check("Summoned" in line,line)
    check(server_line(f"execute if entity {ZOMBIES}")=="Test passed. Count: 2","Missing zombies")


def observe(proc,epoch,cancelled,running):
    check(not cancelled() and lab.owns_control(proc,NAME),"Lost client or cancelled")
    bridge=mq.call("mineagent.bridge_status",timeout=5)
    campaign=mq.call("agent.campaign_status")
    state=mq.call("game.get_state")
    host=mq.ctl("state",timeout=5)
    status=mq.ctl("status",timeout=5)
    server=status["server"]
    check(host["world"]==lab.WORLD and host["dimension"]==state["dimension"]==server["dimension"]==lab.credits.OVERWORLD
          and server["address"]=="local" and server["players"]==["CourseQA2"]
          and server["name"]==bridge["player"]=="CourseQA2" and bridge["instance"]==NAME
          and bridge["epoch"]==epoch and epoch and bridge["inWorld"] and state["inWorld"],
          "Session changed")
    check(host["gamemode"]=="survival" and host["screen"]=="playing" and not state["creative"]
          and not state["dead"] and not state["inWater"] and state["air"]==300
          and not host["player"]["effects"] and campaign["active"] is running
          and (not running or campaign["creativeSeen"] is False and campaign["respawns"]==0),
          "Lost unaided survival")
    entities={}
    for e in state["entities"]:
        if e["health"] is None:
            continue
        x,y,z=e["pos"]
        if abs(x-X-.5)<33.5 and abs(z-Z-.5)<15.5 and Y<=y<Y+9:
            check(e["type"]=="minecraft:zombie" and e["hostile"] and not e["player"] and e["health"]==20,
                  "Unexpected or injured pursuer")
            entities[e["id"]]=e["pos"]
    using=status.get("using")
    eating=bool(using and using[0]==0 and (status.get("held") or {}).get("item")=="minecraft:"+PORK)
    pork=sum(i["count"] for i in state["inventory"] if i["item"]=="minecraft:"+PORK)
    check(any(i["slot"]==40 and i["item"]=="minecraft:shield" for i in state["inventory"])
          and all(i["slot"] in (0,40) and i["item"] in ("minecraft:"+PORK,"minecraft:shield")
                  for i in state["inventory"]), "Unexpected supplies or lost offhand shield")
    return dict(tick=host["ticks"],pos=state["position"],hp=state["health"],food=state["food"],
                eating=eating,pork=pork,zombies=entities,phase=campaign.get("phase"),cursor=state["cursor"])


def nearest(row):
    return min(math.dist(row["pos"],p) for p in row["zombies"].values())


def verify(rows,page,epoch,damage):
    start,end=rows[0],rows[-1]
    check(len(start["zombies"])==2 and 2.5<=nearest(start)<5 and math.dist(start["pos"],ORIGIN)<.1
          and math.isclose(start["hp"],HP,abs_tol=.001) and start["food"]==15 and start["pork"]==1
          and not start["eating"],"Missing low-health pursuit")
    check(damage.get("available") is True and damage["scope"]=="setup_to_stop"
          and damage.get("method")=="paired_drains"
          and not damage["possiblyTruncated"] and not any(h["taken"]>0 for h in damage["records"]),
          "Unverified or damaging pursuit")
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=end["cursor"]
          and [e["id"] for e in page["events"]]==list(range(start["cursor"]+1,page["cursor"]+1)),
          "Mission history gap")
    events=page["events"]
    check(not any(e["type"] in ("player_died","danger_died","disconnected","block_mined","block_placed",
                                "eat_failed","target_defeated") for e in events),"Interrupted pursuit")
    meals=[e for e in events if e["type"] in ("retreat_meal","ate")]
    check([e["type"] for e in meals]==["retreat_meal","ate"] and meals[0]["data"]["slot"]==0
          and 7<=meals[0]["data"]["food"]<=15 and meals[1]["data"]["food"]==20,
          "Missing native retreat meal and verified consumption")
    previous=start
    evading=gap=first_use=last_use=None
    use_stopped=False
    for row in rows:
        x,y,z=row["pos"]
        dt=row["tick"]-previous["tick"]
        check(0<=dt<=14 and row["cursor"]>=previous["cursor"] and math.dist(row["pos"],previous["pos"])<=1+.45*dt
              and Y-.01<=y<=Y+1.5 and abs(x-X-.5)<33.5 and abs(z-Z-.5)<15.5
              and row["zombies"].keys()==start["zombies"].keys() and HP-.001<=row["hp"]<=20
              and row["pork"]<=previous["pork"] and row["food"]>0,"Unsafe or discontinuous retreat")
        if row["phase"]=="evading_mobs" and not first_use:
            evading=row["tick"]
        if not gap and evading and nearest(row)>=9 and math.dist(row["pos"],ORIGIN)>=6:
            check(all(math.dist(p,start["zombies"][i])>=1 and p[0]<start["zombies"][i][0]
                      for i,p in row["zombies"].items()),"Pursuers did not follow")
            gap=row["tick"]
        if row["eating"]:
            check(gap and not use_stopped and nearest(row)>3,"Ate without room or interrupted meal")
            first_use=first_use or row["tick"]
            last_use=row["tick"]
        elif first_use:
            use_stopped=True
        previous=row
    check(first_use and last_use-first_use>=12 and end["tick"]-start["tick"]<=300
          and end["food"]==20 and end["pork"]==0 and end["hp"]>0 and not end["eating"]
          and nearest(end)>3,"No timely safe meal")
    return dict(gapTicks=gap-start["tick"],firstUseTicks=first_use-start["tick"],
                elapsedTicks=end["tick"]-start["tick"],peakSeparation=max(map(nearest,rows)),
                finalSeparation=nearest(end),foodAfter=end["food"],hpAfter=end["hp"])


def trial(proc,epoch,cancelled):
    field_lab.session(proc,epoch)
    prepare()
    field_lab.session(proc,epoch)
    # Verify both observation channels on known setup damage before
    # admitting the pursuers. No further drain until after cancellation.
    baseline=damage_baseline(epoch)
    setup=baseline["setup"]
    check(baseline["worldTick"] is not None and setup["available"] and not setup["possiblyTruncated"]
          and setup["records"] and math.isclose(setup["records"][-1]["taken"],7.28,abs_tol=.001)
          and math.isclose(setup["records"][-1]["health"],HP,abs_tol=.001),
          "Missing setup damage control")
    spawn()
    cursors={key:mq.ctl(key)["last"] for key in ("input-log","events")}
    deadline=time.monotonic()+6
    while True:
        start=observe(proc,epoch,cancelled,False)
        if len(start["zombies"])==2 and nearest(start)<5:
            break
        check(time.monotonic()<deadline,"No pursuit")
    rows=[start]
    emit("start",epoch=epoch,policy=POLICY,**start)
    check(mq.call("agent.campaign_start",**POLICY)["active"] is True,"Campaign refused")
    deadline=time.monotonic()+24
    while time.monotonic()<deadline:
        row=observe(proc,epoch,cancelled,True)
        emit("sample",**row)
        rows.append(row)
        if row["food"]==20 and row["pork"]==0 and not row["eating"]:
            break
    check(mq.call("agent.campaign_cancel")["active"] is False,"Campaign remained active")
    field_lab.session(proc,epoch)
    audit(cursors)
    damage=stopped_hurts(baseline,epoch)
    page=mq.call("agent.wait",after=start["cursor"],all=True,limit=128)
    emit("receipts",damage=damage,events=[(e["type"],e["id"]) for e in page["events"]])
    proof=verify(rows,page,epoch,damage)
    field.server_items(PORK,0)
    field.server_items("shield",1,slots="weapon.offhand")
    server_food(20)
    require_test("if score @s meal_pork matches 1")
    require_test("if score @s meal_hurt matches 73")
    require_test("unless data entity @s active_effects[0]")
    check(read_data("Health")>=HP-.001 and server_line(f"execute if entity {ZOMBIES}")=="Test passed. Count: 2",
          "Missing live server confirmation")
    return dict(**proof,serverMeals=1,setupDamageTenths=73,finalDamageTenths=73)


def run(version, cancelled, *, trial_fn=None):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="retreat-meal-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="retreat-meal-", dir="/tmp") as tmp:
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
                proof = (trial_fn or trial)(proc, epoch, cancelled)
                field_lab.session(proc, epoch)
                mq.call("agent.stop", reason="retreat meal complete")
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
