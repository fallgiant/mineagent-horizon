"""Supplied S27 wooden-pick desert in disposable FleetLab, never credits proof.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 420 -- python3 -B -u tools/qa/dune_lab.py VERSION --case healthy

Repeat with --case hungry for 9 hunger, no food, ordinary rabbits. Natural
drops and pursuit are variable, so a failure counts even on unlucky rolls.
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

from poultry_lab import (X, Y, Z, audit, check, disposable, emit, extend, field,
                         field_lab, mq, require_test)
from scenarios import server_food

KIT = dict(wooden_pickaxe=1, stick=2, oak_planks=3, crafting_table=1)
GOAL = dict(goal="credits", freshWorld=True, fastStart=True, surveyLakes=True,
            allowBreak=True, allowPlace=True, autoRespawn=False, seconds=270)
FOOD = dict(healthy=17, hungry=9)
RABBITS = [(dx*s, dz*t) for dx, dz in ((2, 3), (6, 1), (4, 6))
           for s in (1, -1) for t in (1, -1)]
STATS = dict(dn_hurt="custom:minecraft.damage_taken", dn_sand="mined:minecraft.sand",
             dn_cap="mined:minecraft.sandstone", dn_stone="mined:minecraft.stone",
             dn_pick="crafted:minecraft.stone_pickaxe", dn_drop="picked_up:minecraft.rabbit",
             dn_eat="used:minecraft.rabbit", dn_kill="killed:minecraft.rabbit")
R = 30


def layout():
    # Translate the observed 4 + 12 cap to the center of a fresh lab.
    # Build bottom up so no sand can drop before the first observation.
    for low, high, block in [(-23,-17,"stone"), (-16,-11,"sandstone"),
                             (-10,-5,"sandstone"), (-4,-1,"sand"),
                             (0,5,"air"), (6,10,"air")]:
        yield (X-R,Y+low,Z-R), (X+R,Y+high,Z+R), block
    for side in (-R,R):
        yield (X+side,Y,Z-R), (X+side,Y+3,Z+R), "glass"
        yield (X-R,Y,Z+side), (X+R,Y+3,Z+side), "glass"


def setup(proc, epoch, cancelled, case):
    field_lab.session(proc,epoch)
    field.reset()
    for a,b,block in layout():
        check(not cancelled(), "Interrupted setup")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {block}")
    field.ticks(15)
    for depth,block in [(1,"sand"),(4,"sand"),(5,"sandstone"),(16,"sandstone"),(17,"stone"),(22,"stone")]:
        for dx,dz in [(0,0),(depth,0),(-depth,0),(0,depth),(0,-depth)]:
            field.expect((X+dx,Y-depth,Z+dz),block)
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("difficulty normal")
    field.cmd("effect give @s minecraft:hunger 40 59 true")
    field.until("hunger",field.player,lambda p:p["food"]<=FOOD[case],40)
    field.cmd("effect clear @s")
    field.ticks(5)
    server_food(FOOD[case])
    require_test("unless data entity @s active_effects[0]")
    require_test(f"unless entity @e[type=!minecraft:player,x={X-R},y={Y-23},z={Z-R},dx={2*R},dy=33,dz={2*R}]")
    field.supply(**KIT)
    for name,n in KIT.items():
        field.server_items(name,n)
    for key,stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    if case=="hungry":
        for dx,dz in RABBITS:
            field.cmd(f"summon minecraft:rabbit {X+dx+.5} {Y} {Z+dz+.5}")
        field.ticks(4)
    field_lab.session(proc,epoch)
    emit("fixture",case=case,epoch=epoch,goal=GOAL,kit=KIT,startFood=FOOD[case])


def sample():
    s=mq.call("game.get_state")
    check(s["inWorld"] and s["player"]=="CourseQA2" and not s["creative"] and not s["dead"]
          and s["dimension"]=="minecraft:overworld","Lost Survival")
    def count(kind):
        return sum(i["count"] for i in s["inventory"] if i["item"]=="minecraft:"+kind)
    return dict(tick=s["tick"],cursor=s["cursor"],pos=s["position"],hp=s["health"],food=s["food"],
                ground=s["onGround"],wet=s["inWater"] or s["eyeInWater"],stone=count("cobblestone"),
                sand=count("sand"),sandstone=count("sandstone"),
                rabbit=count("rabbit"),pick=count("stone_pickaxe"),table=count("crafting_table"),
                rabbits=sum(e["type"]=="minecraft:rabbit" for e in s["entities"]))


def verify_start(case,r):
    check(math.dist(r["pos"],[X+.5,Y,Z+.5])<.1 and r["hp"]==20 and r["food"]==FOOD[case]
          and r["ground"] and r["table"]==1 and not (r["rabbit"] or r["stone"] or r["pick"])
          and r["rabbits"]==(len(RABBITS) if case=="hungry" else 0), ("Wrong start",r))


def verify(case,rows,events):
    start,last=rows[0],rows[-1]
    verify_start(case,start)
    previous=start
    first_step=None
    for r in rows:
        dt=r["tick"]-previous["tick"]
        x,y,z=r["pos"]
        check(0<=dt<=20 and previous["cursor"]<=r["cursor"] and r["hp"]==20 and not r["wet"]
              and math.dist(previous["pos"],r["pos"])<=1+.55*dt and Y-22<=y<=Y+2
              and abs(x-X-.5)<R and abs(z-Z-.5)<R,("Lost safe continuous travel",r))
        if first_step is None and r["ground"] and y<Y-.8:
            first_step=r
        previous=r
    check(first_step and first_step["food"]>=15 and min(r["pos"][1] for r in rows if r["ground"])<=Y-17,
          "No funded descent into the seam")
    check([e["id"] for e in events]==list(range(start["cursor"]+1,last["cursor"]+1)),
          "Missing campaign evidence")
    kinds=[e["type"] for e in events]
    check(kinds.count("campaign_started")==1 and not any(t in
          ("world_left","player_died","campaign_ended","disconnected") for t in kinds),
          "Interrupted campaign")
    check(last["pick"]==1 and last["table"]==1 and any(r["stone"]>=3 for r in rows),
          "No cobblestone, stone pick or recovered table")
    return dict(case=case,ticks=last["tick"]-start["tick"],approachTicks=first_step["tick"]-start["tick"],
                firstStepFood=first_step["food"],minFood=min(r["food"] for r in rows),
                stonePick=last["pick"],lowest=min(r["pos"][1] for r in rows))


def receipts(case):
    for name,target in dict(dn_hurt="0",dn_sand="1..",dn_cap="1..",dn_stone="3..",dn_pick="1",
                            **dict.fromkeys(("dn_kill","dn_drop","dn_eat"),"2.." if case=="hungry" else "0")).items():
        require_test(f"if score @s {name} matches {target}")
    field.server_items("stone_pickaxe",1)
    field.server_items("crafting_table",1)


def decision(state):
    last=state.get("lastResult") or {}
    hint=last.get("next") or {}
    return dict(phase=state["phase"],strategy=last.get("strategy"),duneStair=last.get("duneStair"),
                destination=last.get("destination"),step=hint.get("kind"),targets=hint.get("lookFor"))


def trial(proc,epoch,cancelled,case):
    setup(proc,epoch,cancelled,case)
    cursors={k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows=[sample()]
    verify_start(case,rows[0])
    emit("start",**rows[0])
    cursor=rows[0]["cursor"]
    events=[]
    check(mq.call("agent.campaign_start",**GOAL)["active"],"Campaign refused")
    deadline=time.monotonic()+265
    while time.monotonic()<deadline:
        time.sleep(.15)
        check(not cancelled() and field_lab.lab.owns_control(proc,field_lab.NAME),"Lost client")
        r=sample()
        rows.append(r)
        cursor=extend(events,epoch,cursor,r["cursor"])
        if len(rows)%4==0 or r["pick"]:
            state=mq.call("agent.campaign_status")
            check(state["active"] and not state["creativeSeen"] and not state["respawns"],"Campaign stopped")
            emit("sample",**r,**decision(state))
            audit(cursors)
        if r["pick"] and r["table"] and mq.ctl("state")["screen"]=="playing":
            break
    else:
        raise RuntimeError("Stone pick not secured before timeout")
    check(not mq.call("agent.campaign_cancel")["active"],"Campaign still active")
    field_lab.session(proc,epoch)
    audit(cursors)
    proof=verify(case,rows,events)
    receipts(case)
    return proof


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case",choices=tuple(FOOD),required=True)
    args=parser.parse_args()
    interrupted=False

    def cancel(*_):
        global interrupted
        interrupted=True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        print(json.dumps(disposable(args.version,lambda:interrupted,
                                    scenario=lambda *a:trial(*a,args.case))),flush=True)
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
