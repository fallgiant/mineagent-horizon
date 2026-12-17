"""Sustained live spawner trial with supplied pearls, no rods or powder.

The player receives a four-eye goal, no coordinates and no post-start help.
Use --packed to start with only two free slots. The supplied cage regenerates
ordinary blazes. Loot rolls and item pickups are unmodified.
"""
import argparse
import os
import signal
import time

if __name__=="__main__":
    os.environ["MQ_INSTANCE"]="mineagent-lab-4"

from barter_lab import inventory
from bastion_checkpoint_lab import report, run_cases
from field import check, ticks
from fortress_hunt_lab import CASES, Hunt, KIT, NETHER, SPAWNER, cage, verify, xyz
import mq
from nether_arrival_lab import audit

# Keep ordinary blaze AI and drops. 16–19 s between waves while inside the
# activation radius. If a blaze moves away from its cage another can spawn.
WAVES = SPAWNER.replace("900s","320s").replace("1000s","380s")
GOAL = dict(goal="eyes",count=4,freshWorld=True,allowBreak=True,allowPlace=True,
            explore=True,autoRespawn=False)
FILLER = ["cobbled_deepslate 64"]*3 + ["cobblestone 64"]*3 + [
    "andesite 24","diorite 31","granite 24","gravel 18","dirt 46","bucket",
    "oak_planks 21","spruce_planks 7","stick 2","iron_ingot 4","coal 8",
    "diamond_pickaxe","crafting_table","furnace","iron_axe","white_wool 2",
    "black_wool","feather 4","flint 2","string 5","leather 7"]


def prove(case, rows, scores, packed):
    facts=verify(case,rows)
    first,last=rows[0],rows[-1]
    check(first["free"]==(2 if packed else 29) and first["pearls"]==4
          and first["powder"]==first["eyes"]==first["rods"]==0, "Bad supply or capacity")
    seen={b for r in rows for b in r["ids"]}
    n=scores["kills"]
    check(2<=n<=len(seen) and n>=scores["rods"]>=2, "Unverified kills or rods")
    check(scores["eyes"]==last["eyes"]==4 and last["pearls"]==0 and last["complete"]
          and scores["powder"]>=4 and scores["powder"]%2==0
          and scores["powder"]==last["powder"]+4
          and scores["rods"]==last["rods"]+scores["powder"]//2,
          "Bad pickup, powder or eye reconciliation")
    check(any(r["rods"] and not r["eyes"] for r in rows), "No carried rod before crafting")
    check(all(0<=r["free"]<=36 and r["eyes"]+r["pearls"]<=4 for r in rows if not r["menu"]),
          "Invalid inventory")
    if packed:
        check(min(r["free"] for r in rows if r["rods"] and not r["menu"])<=1,
              "Did not exercise near-full pickup")
    facts.pop("rods")
    return dict(**facts,eye=True,packed=packed,observed=len(seen),initialFree=first["free"],
                finalFree=last["free"],**scores)


class Stock(Hunt):
    spawner=WAVES
    policy=GOAL
    packed=False

    def setup(self):
        self.kit={**KIT,"hotbar.6":"ender_pearl 4"}
        if self.packed:
            self.kit.update({f"inventory.{i}":item for i,item in enumerate(FILLER)})
        super().setup()
        for k,item in (("eyes","ender_eye"),("powder","blaze_powder")):
            name=self.tag+k
            self.command(f"scoreboard objectives add {name} minecraft.crafted:minecraft.{item}",NETHER)
            self.command(f"scoreboard players set @s {name} 0",NETHER)
            self.stats[k]=name
        for item in ("blaze_rod","blaze_powder","ender_eye"):
            self.command(f"execute unless items entity @s container.* {item}",NETHER,"Test passed")
        ticks(3)

    def fight(self,seconds):
        self.playing=True
        prior=mq.call("combat.get_entity_status")["attacks"]
        cursors={k:mq.ctl(k)["last"] for k in ("input-log","events")}
        rows,transitions=[],[]
        start=time.monotonic()
        while time.monotonic()-start<seconds:
            check(not self.cancelled(),"Interrupted")
            host=self.guard(NETHER)
            game=mq.call("game.get_state")
            status=mq.call("agent.campaign_status")
            combat=mq.call("combat.get_entity_status")
            audit(cursors,transitions,itinerary=())
            check(game["dimension"]==NETHER and not game["dead"] and host["gamemode"]=="survival"
                  and not game["creative"] and not host["paused"] and not status.get("respawns")
                  and not status.get("creativeSeen") and not game.get("inLava"),"Unsafe trial")
            last=status.get("lastResult") or {}
            mobs=[e for e in game["entities"] if e["type"]=="minecraft:blaze"]
            inv=inventory(game)
            free=36-len({i["slot"] for i in game["inventory"] if 0<=i["slot"]<36})
            row=dict(pos=game["position"],ground=game["onGround"],hp=game["health"],tick=host["ticks"],
                     elapsed=round(time.monotonic()-start,3),action=last.get("action"),
                     kind=(last.get("next") or {}).get("kind"),phase=status.get("phase"),strategy=last.get("strategy"),
                     blazes=[e["pos"] for e in mobs],ids=[e["id"] for e in mobs],
                     drops=[e["pos"] for e in game["entities"] if e["type"]=="minecraft:item"],
                     attacks=combat["attacks"]-prior,rods=inv["blaze_rod"],powder=inv["blaze_powder"],
                     pearls=inv["ender_pearl"],eyes=inv["ender_eye"],free=free,menu=host["screen"]!="playing",
                     complete=bool(status.get("complete") and not status["active"]))
            rows.append(row)
            report("sample",case=self.case,**row)
            if len(rows)==1:
                check(free==(2 if self.packed else 29) and not row["blazes"],"Incorrect initial inventory or mob")
                check(mq.call("agent.campaign_start",stages=[GOAL],seconds=seconds)["active"],"Campaign refused")
            elif not status["active"]:
                break
        if mq.call("agent.campaign_status")["active"]:
            check(not mq.call("agent.campaign_cancel")["active"],"Cancellation failed")
        audit(cursors,transitions,itinerary=())
        self.playing=False
        scores={}
        for key in ("kills","rods","powder","eyes"):
            name=self.stats[key]
            for n in range(33):
                if self.command(f"execute if score @s {name} matches {n}",NETHER)[-1:]==["Test passed"]:
                    scores[key]=n
                    break
        report("stats",case=self.case,**scores)
        check(len(scores)==4,"Missing scoreboard confirmation")
        self.metrics=prove(self.case,rows,scores,self.packed)
        self.command("execute if items entity @s container.* ender_eye",NETHER,"Test passed. Count: 4")
        self.command(f"execute if block {xyz(cage(self.case))} spawner",NETHER,"Test passed")
        self.command("execute unless entity @e[type=item,distance=..48]",NETHER,"Test passed")


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=CASES,default="gallery")
    parser.add_argument("--packed",action="store_true")
    args=parser.parse_args()
    Stock.packed=args.packed
    interrupted=False
    def cancel(*_):
        global interrupted
        interrupted=True
    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    run_cases(args.version,[args.case],0,285,True,lambda:interrupted,Stock)
