"""Supplied full-health armored pursuit. Never eligible for credits.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/pillager_meal_lab.py VERSION [--food 13] [--pursuit zombie|spider]

The default pillager route uses cover. Melee trials require a real chase
by two uninjured mobs on open ground, no damage and resumed travel.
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
from field import X, Y, Z, check
from retreat_meal_lab import ORIGIN, PEN, POLICY, run
from emergency_food_lab import emit, require_test
from end_arena import damage_baseline, stopped_hurts
from archer_lab import read_data, server_line
from rest_lab import audit
from scenarios import server_food

MEAT = "cooked_mutton"
KIT = {37: ("armor.legs", "iron_leggings"), 38: ("armor.chest", "iron_chestplate"),
       39: ("armor.head", "iron_helmet"), 40: ("weapon.offhand", "shield")}
RAIDER = f"@e[type=minecraft:pillager,tag=chase_qa,{PEN}]"
# Inclusive horizontal offsets. Dry continuous ground, three-block walls,
# no artificial corridors or invisible barriers inside the enclosure.
WALLS = ((-8,-7,-1,1), (-16,-15,-7,-5), (-16,-15,5,7))


MELEE = {"zombie": 20, "spider": 16}


def kit(pursuit):
    check(pursuit in ("pillager", *MELEE), "Unknown pursuit")
    return KIT if pursuit == "pillager" else {**KIT, 36: ("armor.feet", "iron_boots")}


def check_kit(pursuit="pillager"):
    for slot, item in kit(pursuit).values():
        field.server_items(item, 1, slots=slot)


def prepare(food,pursuit="pillager"):
    equipment=kit(pursuit)
    check(food in (10, 13), "Unexpected food fixture")
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd(f"fill {X-34} {Y-1} {Z-16} {X+34} {Y+9} {Z+16} glass hollow")
    field.cmd(f"fill {X-33} {Y-1} {Z-15} {X+33} {Y-1} {Z+15} smooth_stone")
    if pursuit in MELEE:
        field.cmd("time set 18000")
    for a,b,c,d in (WALLS if pursuit=="pillager" else ()):
        field.cmd(f"fill {X+a} {Y} {Z+c} {X+b} {Y+2} {Z+d} stone")
        field.expect((X+a,Y+1,Z+c),"stone")
    field.cmd("difficulty normal")
    check(server_line("difficulty")=="The difficulty is Normal"
          and server_line("gamerule minecraft:spawn_mobs").endswith(" false"),"Invalid arena rules")
    for objective,stat in (("chase_hurt","custom:minecraft.damage_taken"),("chase_ate","used:minecraft.cooked_mutton")):
        field.cmd(f"scoreboard objectives add {objective} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {objective} 0")
        require_test(f"if score @s {objective} matches 0")
    # Calibrate the statistic AND hurtlog before equipping armor. Restore
    # full health before draining saturation. Never heal after handoff.
    field.cmd("damage @s 1 minecraft:generic")
    field.cmd("effect give @s minecraft:instant_health 1 10 true")
    field.ticks(25)
    require_test("if score @s chase_hurt matches 10")
    field.cmd("effect give @s minecraft:hunger 40 59 true")
    field.until("hunger",field.player,lambda p:p["food"]<=food,40)
    field.cmd("effect clear @s")
    field.cmd(f"item replace entity @s hotbar.0 with minecraft:{MEAT} 2")
    for slot,item in equipment.values():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
    check_kit(pursuit)
    field.server_items(MEAT,2)
    server_food(food)
    require_test("unless data entity @s active_effects[0]")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    check(read_data("Health")==20 and math.dist(read_data("Pos"),ORIGIN)<.1,"Bad player start")


def observe(proc,epoch,cancelled,active,pursuit="pillager"):
    check(not cancelled(),"Interrupted trial")
    field_lab.session(proc,epoch)
    host=mq.ctl("state")
    status=mq.ctl("status")
    campaign=mq.call("agent.campaign_status")
    state=mq.call("game.get_state")
    check(host["gamemode"]=="survival" and not host["paused"] and not host["player"]["effects"]
          and state["inWorld"] and not state["dead"] and not state["creative"]
          and not state["inWater"] and state["air"]==300 and campaign["active"] is active
          and (not active or campaign["respawns"]==0 and not campaign["creativeSeen"]),"Lost solo survival")
    inv={i["slot"]:(i["item"],i["count"]) for i in state["inventory"]}
    count=inv.pop(0,("minecraft:"+MEAT,0))
    check(count[0]=="minecraft:"+MEAT and inv=={i:("minecraft:"+v,1) for i,(_,v) in kit(pursuit).items()},
          "Equipment changed or unexpected supplies")
    mobs=[e for e in state["entities"] if e["hostile"] or e["player"]]
    n=2 if pursuit in MELEE else 1
    check(len(mobs)==n and len({e["id"] for e in mobs})==n
          and all(not e["player"] and e["type"]=="minecraft:"+pursuit
                  and e["health"]==MELEE.get(pursuit,24) for e in mobs),
          "Missing, injured or additional pursuer")
    mobs.sort(key=lambda e:e["id"])
    using=status.get("using")
    eating=bool(using and using[0]==0 and (status.get("held") or {}).get("item")=="minecraft:"+MEAT)
    return dict(tick=host["ticks"],pos=state["position"],hp=state["health"],food=state["food"],
                eating=eating,meat=count[1],mob=mobs[0]["id"],raider=mobs[0]["pos"],
                other={e["id"]:e["pos"] for e in mobs[1:]},
                phase=campaign.get("phase"),strategy=(campaign.get("lastResult") or {}).get("strategy"),
                cursor=state["cursor"])


def gap(row):
    return min(math.dist(row["pos"],p) for p in [row["raider"],*row.get("other",{}).values()])


def outcome(rows,pursuit="pillager"):
    # A stationary bot at its eating site does not count as renewed travel.
    end=rows[-1]
    if end["meat"]>=2 or end["eating"] or end["food"]<14:
        return None
    after=[]
    for row in reversed(rows):
        if row["eating"] or row["meat"]!=end["meat"] or row["hp"]!=end["hp"]:
            break
        after.append(row)
    if end["tick"]-after[-1]["tick"]<24:
        return None
    if pursuit in MELEE:
        # Mere separation or sprinting away with no campaign task is not a resume.
        resumed=[]
        for row in after:
            if row["phase"] not in ("exploring","mission","foraging"):
                break
            resumed.append(row)
        if (resumed and end["tick"]-resumed[-1]["tick"]>=10
                and math.dist(resumed[-1]["pos"],end["pos"])>=4 and gap(end)>5):
            return "resumed"
        return None
    if all(gap(row)>21 for row in after):
        return "escaped"
    if (end["phase"] in ("exploring","mission") and gap(end)>12 and
            math.dist(after[-1]["pos"],end["pos"])>=4):
        return "resumed"
    return None


def verify(rows,page,epoch,damage,food,pursuit="pillager"):
    melee=pursuit in MELEE
    start,end=rows[0],rows[-1]
    check(start["food"]==food and start["hp"]==20 and start["meat"]==2 and not start["eating"]
          and math.dist(start["pos"],ORIGIN)<.1 and (2.5<=gap(start)<5 if melee else 6<=gap(start)<=10),"Bad pursuit start")
    check(page["epoch"]==epoch and not page["truncated"] and page["cursor"]>=end["cursor"]
          and [e["id"] for e in page["events"]]==list(range(start["cursor"]+1,page["cursor"]+1)),
          "Missing event history")
    events=page["events"]
    check(not any(e["type"] in ("player_died","danger_died","disconnected","block_mined","block_placed",
                                "target_defeated") for e in events),"Interrupted pursuit")
    check(damage.get("available") is True and damage["scope"]=="setup_to_stop"
          and damage["method"]=="paired_drains" and not damage["possiblyTruncated"],"No reliable damage audit")
    hits=damage["records"]
    taken=sum(h["taken"] for h in hits)
    source="mob_attack" if melee else "arrow"
    check(all(h["source"].split(":")[-1]==source and 0<=h["taken"]<=6 for h in hits)
          and taken<=6 and min(r["hp"] for r in rows)>=20-taken-.01,"Excessive or unaccounted damage")
    if melee:
        check(len(start["other"])==1 and start["mob"] not in start["other"]
              and all(2.5<=math.dist(ORIGIN,p)<=10 for p in start["other"].values())
              and taken==0 and all(r["hp"]==20 for r in rows),"Damaged runner or missing second pursuer")
    prev=start
    first_use=None
    meals=[]
    pressure=[]
    made_gap=False
    for row in rows:
        dt=row["tick"]-prev["tick"]
        x,y,z=row["pos"]
        check(0<=dt<=14 and row["cursor"]>=prev["cursor"] and row["mob"]==start["mob"]
              and math.dist(row["pos"],prev["pos"])<=1+.45*dt and math.dist(row["raider"],prev["raider"])<=1+.45*dt
              and Y-.01<=y<=Y+1.5 and abs(x-X-.5)<33.5 and abs(z-Z-.5)<15.5
              and 0<row["hp"]<=20 and 0<row["food"]<=20 and 0<=prev["meat"]-row["meat"]<=1,
              "Unsafe or discontinuous chase")
        if melee:
            check(row["other"].keys()==start["other"].keys()
                  and all(math.dist(p,prev["other"][i])<=1+.45*dt for i,p in row["other"].items()),
                  "Pursuer changed or teleported")
            if (pressure and not meals and not first_use and gap(row)>=(13 if pursuit=="spider" else 9)
                    and math.dist(row["pos"],ORIGIN)>=6 and start["raider"][0]-row["raider"][0]>=1
                    and all(start["other"][i][0]-p[0]>=1 for i,p in row["other"].items())):
                made_gap=True
            if row["eating"]:
                check(made_gap and gap(row)>3, "No verified safe gap before meal")
        if row["phase"]=="evading_mobs" and gap(row)<=16 and not meals:
            pressure.append(row["tick"])
        if melee and first_use is not None and not row["eating"] and prev["meat"]==row["meat"]:
            raise RuntimeError("Meal interrupted before consumption")
        if row["eating"]:
            first_use=first_use or row["tick"]
        if prev["meat"]!=row["meat"]:
            check(pressure and pressure[-1]-pressure[0]>=10 and first_use is not None and row["tick"]-first_use>=18
                  and row["food"]>prev["food"],"Unobserved consumption")
            meals.append(row["food"])
            first_use=None
        elif not row["eating"]:
            first_use=None
        prev=row
    check(bool(hits) or max(start["raider"][0]-r["raider"][0] for r in rows)>=2,
          "No evidence of active pursuit or shooting")
    check(meals and meals==[e["data"]["food"] for e in events if e["type"]=="ate"]
          and any(e["type"]=="retreat_meal" and e["data"]["slot"]==0 for e in events),
          "Missing native meal receipts")
    if melee:
        check([e["type"] for e in events if e["type"] in ("retreat_meal","ate","eat_failed")]
              ==["retreat_meal","ate"], "Expected one clean retreat meal")
    check(end["tick"]-start["tick"]<=480 and outcome(rows,pursuit) and math.dist(end["pos"],ORIGIN)>=8,
          "No timely resumption or safe escape")
    return dict(pursuit=pursuit,outcome=outcome(rows,pursuit),serverMeals=len(meals),foodAfter=end["food"],hpAfter=end["hp"],
                damageTaken=taken,damageTenths=sum(math.floor(h["taken"]*10+.5) for h in hits),
                finalSeparation=gap(end),elapsedTicks=end["tick"]-start["tick"])


def trial(proc,epoch,cancelled,food,pursuit="pillager"):
    field_lab.session(proc,epoch)
    prepare(food,pursuit)
    field_lab.session(proc,epoch)
    baseline=damage_baseline(epoch)
    setup=baseline["setup"]
    check(setup["available"] and not setup["possiblyTruncated"] and setup["records"]
          and setup["records"][-1]["taken"]==1 and setup["records"][-1]["health"]==19,
          "Missing positive control")
    if pursuit in MELEE:
        selector=f"@e[type=minecraft:{pursuit},tag=chase_qa,{PEN}]"
        for dx,dz in ((7,-1),(8,1)):
            nbt='{Tags:["chase_qa"],IsBaby:0b}' if pursuit=="zombie" else '{Tags:["chase_qa"]}'
            line=server_line(f"summon minecraft:{pursuit} {X+dx+.5} {Y} {Z+dz+.5} {nbt}")
            check("Summoned" in line,line)
        expected="Test passed. Count: 2"
        check(server_line(f"execute if entity {selector}")==expected,"Missing melee pursuers")
    else:
        selector,expected=RAIDER,"Test passed. Count: 1"
        line=server_line(f'summon minecraft:pillager {X+9.5} {Y} {Z+.5} {{Tags:["chase_qa"]}}')
        check("Summoned" in line,line)
        field.cmd(f"item replace entity {RAIDER} weapon.mainhand with minecraft:crossbow")
        field.server_items("crossbow",1,owner=f"entity {RAIDER}",slots="weapon.mainhand")
    cursors={key:mq.ctl(key)["last"] for key in ("input-log","events")}
    deadline=time.monotonic()+6
    while True:
        start=observe(proc,epoch,cancelled,False,pursuit)
        if pursuit not in MELEE or gap(start)<5:
            break
        check(time.monotonic()<deadline, "Mobs did not close to pursuit range")
    rows=[start]
    emit("start",epoch=epoch,policy=POLICY,pursuit=pursuit,**start)
    check(mq.call("agent.campaign_start",**POLICY)["active"] is True,"Campaign refused")
    deadline=time.monotonic()+38
    while time.monotonic()<deadline:
        row=observe(proc,epoch,cancelled,True,pursuit)
        rows.append(row)
        emit("sample",**row)
        if row["tick"]-start["tick"]>=480 or outcome(rows,pursuit):
            break
    check(mq.call("agent.campaign_cancel")["active"] is False,"Campaign remained active")
    field_lab.session(proc,epoch)
    audit(cursors)
    damage=stopped_hurts(baseline,epoch)
    page=mq.call("agent.wait",after=start["cursor"],all=True,limit=128)
    emit("receipts",damage=damage,events=[(e["type"],e["id"]) for e in page["events"]])
    proof=verify(rows,page,epoch,damage,food,pursuit)
    check_kit(pursuit)
    field.server_items(MEAT,2-proof["serverMeals"])
    server_food(proof["foodAfter"])
    require_test(f'if score @s chase_ate matches {proof["serverMeals"]}')
    require_test(f'if score @s chase_hurt matches {10+proof["damageTenths"]}')
    require_test("unless data entity @s active_effects[0]")
    check(read_data("Health")>=proof["hpAfter"]-.01 and
          server_line(f"execute if entity {selector}")==expected,"Missing final server receipt")
    return proof


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--food",type=int,choices=(10,13),default=10)
    parser.add_argument("--pursuit",choices=("pillager",*MELEE),default="pillager")
    args=parser.parse_args()
    interrupted=False

    def cancel(*_):
        global interrupted
        interrupted=True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        print(json.dumps(run(args.version,lambda:interrupted,
                             trial_fn=lambda *a:trial(*a,args.food,args.pursuit))),flush=True)
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
