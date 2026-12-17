"""Supplied linked portal, sealed pocket and ground cache. Never credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/nether_arrival_lab.py VERSION [--mirror]

Setup stages an arrival beside the Nether aperture. Only the return crossing
is autonomous. No waypoint, route, cache hint or command reaches the campaign.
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
from field import check
from field_lab import NAME, lab, session
from nether_field import NETHER, OVER, Trial
from emergency_food_lab import emit
import mq
from portal_spring import aperture, scan
from retreat_meal_lab import run

Y = 112
KIT = {"iron_pickaxe": 1, "bread": 5}
POLICY = dict(goal="credits", freshWorld=True, allowBreak=True, allowPlace=False,
              autoRespawn=False, seconds=90)
SCORES = (("gate_mine", "mined:minecraft.netherrack", 2),
          ("gate_cache", "picked_up:minecraft.ender_eye", 14),
          ("gate_hurt", "custom:minecraft.damage_taken", 0))
GATE = {(x, Y+h, 0) for x in (0, 1) for h in range(3)}


def geometry(sign):
    check(sign in (1,-1), "Invalid mirror")
    # Snapshot the entire sealed pocket, not only the target blocks.
    cells = {(x,y,z):"blackstone" for x in range(-2,4) for y in range(Y-1,Y+4)
             for z in range(-2,7)}
    for x in range(-1,3):
        for y in range(Y-1,Y+4):
            cells[x,y,0] = "nether_portal" if (x,y,0) in GATE else "obsidian"
    for y in (Y,Y+1):
        for z in (1,3,4,5):
            del cells[0,y,z]
        cells[0,y,2]="netherrack"
    return {(x,y,sign*z):block for (x,y,z),block in cells.items()}


def inspect(cells,sign):
    expected=geometry(sign)
    wall={(0,Y,2*sign),(0,Y+1,2*sign)}
    missing=expected.keys()-cells.keys()
    check(missing<=wall and all(expected.get(p)==v for p,v in cells.items())
          and set(aperture(cells)["gate"])==GATE,"Unexpected cut, missing frame or extra route")
    return len(missing)


def audit(cursors,transitions, *, itinerary=((NETHER, OVER),)):
    for stream,cursor in cursors.items():
        page=mq.ctl(stream,"--since",cursor)
        for event in page["events"]:
            cursor+=1
            check(event["seq"]==cursor,"Missing history")
            if stream=="input-log":
                check(event.get("origin")=="game" and event.get("kind") not in (None,"command"),
                      ("Unexpected input", event.get("origin"), event.get("kind"), cursor))
            else:
                kind=event["event"]
                check(kind not in ("user-input","teleport","death","world"),"Intervention or death")
                if kind=="screen":
                    check(event["to"] not in ("gamemode-switcher","creative"),"Unexpected menu")
                if kind=="dimension":
                    check(len(transitions) < len(itinerary)
                          and (event["from"], event["to"]) == itinerary[len(transitions)],
                          "Unexpected dimension transition")
                    transitions.append(cursor)
        check(page["last"]==cursor,"Truncated history")
        cursors[stream]=cursor


class Arrival(Trial):
    allowed_instances=(NAME,)

    def __init__(self,proc,epoch,cancelled,sign):
        super().__init__(epoch,False)
        self.proc,self.cancelled,self.sign=proc,cancelled,sign

    def guard(self,dimension=None):
        check(not self.cancelled() and lab.owns_control(self.proc,NAME),"Lost owned disposable client")
        state=super().guard(dimension)
        check(mq.call("mineagent.bridge_status")["player"]=="CourseQA2","Unexpected lab player")
        return state

    def frame(self,dim):
        self.command(f"fill -1 {Y-1} 0 2 {Y+3} 0 obsidian",dim)
        self.command(f"fill 0 {Y} 0 1 {Y+2} 0 air",dim)
        self.command(f"fill 0 {Y} 0 1 {Y+2} 0 minecraft:nether_portal[axis=x]",dim)
        field.ticks(4)
        check(set(aperture(scan(-1,Y-1,0,2,Y+3,0))["gate"])==GATE,"Portal setup failed")

    def prepare(self):
        session(self.proc,self.epoch)
        field.reset()
        self.command("gamerule minecraft:spawn_mobs false",OVER)
        self.command("gamemode spectator @s",OVER)
        self.command(f"tp @s 0.5 {Y} 4.5",OVER)
        self.command(f"fill -5 {Y-1} -5 5 {Y+5} 5 blackstone hollow",OVER)
        self.frame(OVER)
        self.transfer(OVER,NETHER,f"0.5 {Y} 1.5")
        d=self.sign
        lo,hi=sorted((-2*d,6*d))
        self.command(f"fill -2 {Y-1} {lo} 3 {Y+3} {hi} blackstone",NETHER)
        self.frame(NETHER)
        self.command(f"fill 0 {Y} {d} 0 {Y+1} {5*d} air",NETHER)
        self.command(f"fill 0 {Y} {2*d} 0 {Y+1} {2*d} netherrack",NETHER)
        self.command(f"tp @s 0.5 {Y} {d+.5} 0 0",NETHER)
        self.command("gamemode survival @s",NETHER)
        self.command("clear @s",NETHER)
        for i,(name,count) in enumerate(KIT.items()):
            self.command(f"item replace entity @s hotbar.{i} with minecraft:{name} {count}",NETHER)
        for key,stat,_ in SCORES:
            self.command(f"scoreboard objectives add {key} minecraft.{stat}",NETHER)
            self.command(f"scoreboard players set @s {key} 0",NETHER)
            self.command(f"execute if score @s {key} matches 0",NETHER,"Test passed")
        self.command("execute unless items entity @s container.* ender_eye",NETHER,"Test passed")
        self.command(f'summon minecraft:item 0.5 {Y} {4*d+.5} '
                     '{Motion:[0.0d,0.0d,0.0d],Item:{id:"minecraft:ender_eye",count:14}}',NETHER)
        field.ticks(10)
        self.command(f"execute if items entity @e[type=minecraft:item,x=0,y={Y},z={4*d},dx=0,dy=1,dz=0] "
                     "contents minecraft:ender_eye",NETHER,"Test passed. Count: 14")
        hint=mq.call("agent.progression",**dict(POLICY,goal="dragon",pinnedGather=True))
        check(hint["next"]["kind"]=="fortress","Not a fortress search")

    def snapshot(self,active):
        host=self.guard()
        state=mq.call("game.get_state")
        status=mq.call("agent.campaign_status")
        dim=host["dimension"]
        check(state["dimension"]==dim and state["inWorld"] and not state["dead"] and not state["creative"]
              and host["gamemode"]=="survival" and not host["paused"] and not host["player"]["effects"]
              and state["health"]==20 and not state["inWater"] and status["active"] is active
              and (not active or not status["creativeSeen"] and status["respawns"]==0),"Lost solo survival")
        inv={}
        for item in state["inventory"]:
            key=item["item"].removeprefix("minecraft:")
            inv[key]=inv.get(key,0)+item["count"]
        check({k:v for k,v in inv.items() if k not in ("ender_eye","netherrack")}==KIT,
              "Unexpected kit")
        cuts=None
        if dim==NETHER:
            lo,hi=sorted((-2*self.sign,6*self.sign))
            cuts=inspect(scan(-2,Y-1,lo,3,Y+3,hi),self.sign)
        else:
            check(set(aperture(scan(-1,Y-1,0,2,Y+3,0))["gate"])==GATE,"Wrong destination frame")
        return dict(tick=host["ticks"],dim=dim,pos=state["position"],cuts=cuts,
                    eyes=inv.get("ender_eye",0),rock=inv.get("netherrack",0),phase=status.get("phase"))

    def execute(self):
        self.prepare()
        start=self.snapshot(False)
        cursors={s:mq.ctl(s)["last"] for s in ("events","input-log")}
        rows,transitions=[start],[]
        emit("prepared",epoch=self.epoch,mirror=self.sign<0,policy=POLICY,**start)
        self.playing=True
        check(mq.call("agent.campaign_start",**POLICY)["active"],"Campaign refused")
        deadline=time.monotonic()+75
        while time.monotonic()<deadline:
            row=self.snapshot(True)
            rows.append(row)
            emit("sample",**row)
            audit(cursors,transitions)
            if row["dim"]==OVER:
                break
        check(not mq.call("agent.campaign_cancel")["active"],"Campaign still active")
        audit(cursors,transitions)
        proof=verify(rows,transitions,self.sign)
        self.playing=False
        session(self.proc,self.epoch)
        for key,_,count in SCORES:
            self.command(f"execute if score @s {key} matches {count}",OVER,"Test passed")
        self.command("execute if items entity @s container.* ender_eye",OVER,"Test passed. Count: 14")
        self.command(f"execute if entity @s[x=0,y={Y},z=0,dx=1,dy=2,dz=0]",OVER,"Test passed. Count: 1")
        return proof


def verify(rows,transitions,sign):
    start,end=rows[0],rows[-1]
    check(start["dim"]==NETHER and start["eyes"]==start["rock"]==start["cuts"]==0
          and math.dist(start["pos"],[.5,Y,sign+.5])<.1,"Bad sealed start")
    check(end["dim"]==OVER and len(transitions)==1 and end["eyes"]==14
          and tuple(map(math.floor,end["pos"])) in GATE,"Missing return through paired gate")
    cuts=eyes=0
    outside=contact=None
    last=start
    for r in rows[:-1]:
        x,y,z=map(math.floor,r["pos"])
        check(r["dim"]==NETHER and 0<=r["tick"]-last["tick"]<=20 and
              math.dist(r["pos"],last["pos"])<=1+.45*(r["tick"]-last["tick"])
              and y==Y and ((x,y,z) in GATE or x==0 and 1<=sign*z<=5)
              and cuts<=r["cuts"]<=2 and 0<=r["rock"]<=r["cuts"]
              and r["eyes"] in (0,14) and r["eyes"]>=eyes,"Unsafe or discontinuous passage")
        cuts,eyes=r["cuts"],r["eyes"]
        if sign*z>=3:
            check(cuts==2,"Wall bypassed")
            outside=outside or r["tick"]
        if eyes:
            check(cuts==2 and (outside is not None or sign*z>=2),"Cache collected inside pocket")
        if (x,y,z) in GATE:
            check(eyes==14 and outside is not None,"Returned before reaching cache")
            contact=contact or r["tick"]
        last=r
    check(contact is not None and contact>outside and (tuple(map(math.floor,last["pos"])) in GATE)
          and last["tick"]-contact>=10,"No sustained original aperture contact")
    return dict(outsideTick=outside,returnTick=contact,netherTicks=last["tick"]-start["tick"],
                mined=cuts,cache=eyes,naturalReturn=True,stagedArrival=True)


def trial(proc,epoch,cancelled,sign):
    return Arrival(proc,epoch,cancelled,sign).execute()


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--mirror",action="store_true")
    args=parser.parse_args()
    interrupted=False

    def cancel(*_):
        global interrupted
        interrupted=True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        print(json.dumps(run(args.version,lambda:interrupted,
                             trial_fn=lambda *a:trial(*a,-1 if args.mirror else 1))),flush=True)
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
