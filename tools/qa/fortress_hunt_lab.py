"""Distant fortress search through lava and stairs, with a real active spawner.

Only a survival kit and a credits goal. No target, pre-spawned blaze, steering
or commands after handoff. Server-verified kills and actual rods are separate.
"""
import argparse
import math
import os
import signal
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-4"

from barter_lab import inventory
from bastion_checkpoint_lab import Arrival, report, run_cases
from field import check, ticks
from nether_arrival_lab import audit
from nether_field import NETHER, OVER
import mq

# Horizontal transform, bridge offset, deck lift, spawner offset, blind corner
CASES = {"rise": (1,0,6,3,-3,False), "bend": (0,-1,-6,2,4,True),
         "gallery": (-1,0,-7,0,6,False)}
POLICY = dict(goal="credits", freshWorld=True, explore=True, allowBreak=True, allowPlace=True,
              autoRespawn=False, fastStart=True, seconds=180)
KIT = {"armor.head": "iron_helmet", "armor.chest": "iron_chestplate", "armor.legs": "iron_leggings",
       "armor.feet": "iron_boots", "weapon.offhand": "shield", "hotbar.0": "iron_sword",
       "hotbar.1": "stone_axe", "hotbar.2": "cooked_beef 6", "hotbar.3": "iron_pickaxe",
       "hotbar.4": "cobblestone 48", "hotbar.5": "flint_and_steel"}
SPAWNER = 'spawner{SpawnData:{entity:{id:"minecraft:blaze"}},Delay:12s,SpawnCount:1s,MaxNearbyEntities:1s,MinSpawnDelay:900s,MaxSpawnDelay:1000s,RequiredPlayerRange:16s,SpawnRange:3s}'


def point(case, x,y,z):
    a,b,*_ = CASES[case]
    return (a*x-b*z, y, b*x+a*z)


def local(case, pos):
    a,b,*_ = CASES[case]
    x,y,z = pos
    return (a*(x-.5)+b*(z-.5),y,-b*(x-.5)+a*(z-.5))


def xyz(p):
    return " ".join(map(str,p))


def cage(case):
    _,_,_,rise,offset,_=CASES[case]
    return point(case,26,113+rise,offset)


def geometry(case, spawner=SPAWNER):
    _,_,lane,rise,offset,blind=CASES[case]
    def box(x,y,z,u,v,t,block):
        start,stop=point(case,x,y,z),point(case,u,v,t)
        return f"fill {xyz(start)} {xyz(stop)} {block}"
    yield box(-35,109,-14,36,121,14,"blackstone hollow")
    yield box(-34,110,-13,35,111,13,"netherrack")
    yield box(-18,111,-13,-11,111,13,"lava")
    yield box(-19,111,lane-3,-10,111,lane+3,"basalt")
    if blind:
        yield box(-21,112,-2,-20,120,13,"basalt")
    for i in range(rise):
        yield box(3+i,112+i,-13,35,112+i,13,"netherrack")
    yield box(9,111+rise,-13,35,111+rise,13,"nether_bricks")
    for z in (-12,12):
        yield box(9,112+rise,z,35,114+rise,z,"nether_bricks")
    yield box(24,112+rise,offset,24,113+rise,offset,"nether_bricks")
    yield f"setblock {xyz(cage(case))} {spawner}"


def verify(case, rows):
    _,_,lane,rise,_,_=CASES[case]
    crossing=deck=spawn=attack=None
    previous=rows[0]
    check(math.dist(local(case, previous["pos"]),(-30,112,0)) < .15
          and not previous["blazes"] and not previous["rods"], "Invalid start or supplied loot")
    for row in rows:
        x,y,z=local(case,row["pos"])
        dt=row["tick"]-previous["tick"]
        check(0<=dt<=25 and math.dist(row["pos"],previous["pos"]) <= 1.4+.55*dt, "Discontinuous position")
        check(0<row["hp"]<=20 and -35<x<36 and 112<=y<121 and abs(z)<14, "Fell, died or left course")
        if -18<=x<=-11:
            check(abs(z-lane)<=3.5 and y<114, "Bypassed safe basalt span")
            crossing=crossing or row["elapsed"]
        if x>=9 and y==112+rise and row["ground"]:
            deck=deck or row["elapsed"]
        if row["blazes"] and spawn is None:
            check(crossing and x>=8 and min(math.dist(p, cage(case)) for p in row["blazes"]) < 9,
                  "Blaze did not originate at cage")
            spawn=row["elapsed"]
        if row["attacks"]>0:
            check(spawn, "Attack before encounter")
            attack=attack or row["elapsed"]
        previous=row
    check(crossing and deck and spawn and attack and any(r["action"]=="baritone.goto" and r["kind"]=="fortress"
          for r in rows), "Missing autonomous fortress approach or engagement")
    return dict(case=case, crossing=crossing, deck=deck, spawned=spawn, firstHitAttempt=attack,
                minimumHealth=min(r["hp"] for r in rows), seconds=rows[-1]["elapsed"], rods=rows[-1]["rods"])


class Hunt(Arrival):
    spawner = SPAWNER
    policy = POLICY
    kit = KIT

    def setup(self):
        spawn=xyz([v+.5 if i!=1 else v for i,v in enumerate(point(self.case,-30,112,0))])
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        self.command("gamemode spectator @s",OVER)
        self.transfer(OVER,NETHER,spawn)
        for cmd in (*geometry(self.case,self.spawner),"kill @e[type=item,distance=..80]",f"tp @s {spawn} 90 0",
                    "gamemode survival @s","clear @s","effect clear @s",
                    "effect give @s instant_health 1 10 true","effect give @s saturation 1 20 true"):
            self.command(cmd,NETHER)
        for slot,stack in self.kit.items():
            self.command(f"item replace entity @s {slot} with {stack}",NETHER)
        for key,stat in [("kills","killed:minecraft.blaze"),("rods","picked_up:minecraft.blaze_rod"),
                         ("hurt","custom:minecraft.damage_dealt")]:
            name=self.tag+key
            self.command(f"scoreboard objectives add {name} minecraft.{stat}",NETHER)
            self.command(f"scoreboard players set @s {name} 0",NETHER)
            self.stats[key]=name
        self.command("difficulty normal",NETHER)
        self.command("difficulty",NETHER,"The difficulty is Normal")
        ticks(25)
        self.command(f"execute if block {xyz(cage(self.case))} spawner",NETHER,"Test passed")
        self.command("execute unless entity @e[type=blaze,distance=..75]",NETHER,"Test passed")
        hint=mq.call("agent.progression",**dict(self.policy,goal="dragon" if self.policy["goal"]=="credits" else self.policy["goal"],pinnedGather=True,creditsRun=self.policy["goal"]=="credits"))
        check(hint["next"]["kind"]=="fortress",("Unexpected goal",hint["next"]))
        report("ready", case=self.case,policy=self.policy,kit=self.kit)

    def fight(self,seconds):
        rows,transitions=[],[]
        cursors={k:mq.ctl(k)["last"] for k in ("events","input-log")}
        self.playing=True
        prior=mq.call("combat.get_entity_status")["attacks"]
        start=time.monotonic()
        last_alive=None
        while time.monotonic()-start<seconds:
            check(not self.cancelled(),"Interrupted")
            host=self.guard(NETHER)
            game=mq.call("game.get_state")
            status=mq.call("agent.campaign_status")
            combat=mq.call("combat.get_entity_status")
            audit(cursors,transitions,itinerary=())
            check(game["dimension"]==NETHER and not game["dead"] and host["gamemode"]=="survival"
                  and not game["creative"] and not host["paused"] and not status.get("respawns")
                  and not status.get("creativeSeen") and not game.get("inLava"), "Unsafe or interrupted trial")
            last=status.get("lastResult") or {}
            row=dict(pos=game["position"],ground=game["onGround"],hp=game["health"],tick=host["ticks"],
                     elapsed=round(time.monotonic()-start,3),action=last.get("action"),
                     kind=(last.get("next") or {}).get("kind"),phase=status.get("phase"),
                     blazes=[e["pos"] for e in game["entities"] if e["type"]=="minecraft:blaze"],
                     drops=[e["pos"] for e in game["entities"] if e["type"]=="minecraft:item"],
                     attacks=combat["attacks"]-prior,rods=inventory(game)["blaze_rod"])
            rows.append(row)
            report("sample",case=self.case,**row)
            if len(rows)==1:
                check(mq.call("agent.campaign_start",**POLICY)["active"],"Campaign refused")
                continue
            check(status["active"], "Premature stop")
            if row["blazes"]:
                last_alive=row["tick"]
            elif last_alive is not None and (row["rods"] or row["tick"]-last_alive>=80):
                break
        check(not mq.call("agent.campaign_cancel")["active"], "Campaign still active")
        audit(cursors,transitions,itinerary=())
        self.playing=False
        proof=verify(self.case,rows)
        for key,n in [("kills","1"),("hurt","1.."),("rods",str(proof["rods"]))]:
            self.command(f"execute if score @s {self.stats[key]} matches {n}",NETHER,"Test passed")
        self.command(f"execute if block {xyz(cage(self.case))} spawner",NETHER,"Test passed")
        self.command("execute unless entity @e[type=blaze,distance=..75]",NETHER,"Test passed")
        self.command("execute unless entity @e[type=item,distance=..50]",NETHER,"Test passed")
        check(not rows[-1]["drops"] and not rows[-1]["blazes"],"Outstanding loot or living blaze")
        self.metrics=dict(**proof,kills=1)
        # The next rotated course can leave this cage just beyond its walls.
        # Remove it only after the kill, route and drop evidence was checked.
        self.command(f"setblock {xyz(cage(self.case))} air",NETHER)


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case",choices=[*CASES,"all"],default="all")
    args=parser.parse_args()
    interrupted=False
    def cancel(*_):
        global interrupted
        interrupted=True
    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    run_cases(args.version, CASES if args.case=="all" else [args.case],0,95,False,lambda:interrupted,Hunt)
