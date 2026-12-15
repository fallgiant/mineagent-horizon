"""Supplied series 9 emergency ascent in a disposable private FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/worn_stair_lab.py VERSION

Synthetic sealed stone pocket. Replays the four worn picks, with no handles
or timber. A passing run must reach and collect a surface log in Survival.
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
from field import X, Z, check
import field_lab
from field_lab import NAME, lab
import mq
from reserve_lab import GOAL, playing_tick
from rest_lab import audit, emit
from stair_escape_lab import AXES, run

Y, TOP = 43, 48
START = [X,Y,Z]
LOGS = {(X+11*dx,TOP,Z+11*dz) for dx,dz in AXES}
POLICY = dict(GOAL, goal="credits", seconds=120)
PICKS = {2:("iron_pickaxe",3), 7:("stone_pickaxe",3),
         8:("wooden_pickaxe",2), 14:("stone_pickaxe",3)}
MAX = dict(iron_pickaxe=250, stone_pickaxe=131, wooden_pickaxe=59)


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    field.cmd(f"fill {X-15} {Y-3} {Z-15} {X+15} {TOP-1} {Z+15} stone")
    field.cmd(f"fill {X-15} {TOP+30} {Z-15} {X+15} {TOP+30} {Z+15} glass")
    field.cmd(f"fill {X-15} {TOP} {Z-15} {X+15} {TOP+29} {Z+15} air")
    field.cmd(f"fill {X} {Y} {Z} {X} {Y+1} {Z} air")
    for p in sorted(LOGS):
        field.cmd(f"setblock {field.xyz(p)} oak_log")
        field.expect(p,"oak_log")
    field.tp(*START)
    field.ticks(10)
    field.cmd("kill @e[type=minecraft:item,distance=..18]")
    field.supply(cobblestone=16, bread=4)
    for i,(item,left) in PICKS.items():
        slot = f"hotbar.{i}" if i<9 else f"inventory.{i-9}"
        spec = f"{item}[minecraft:damage={MAX[item]-left}]"
        field.cmd(f"item replace entity @s {slot} with minecraft:{spec}")
        field.server_items(spec,1,slots=slot)
    field.server_items("oak_log",0)
    playing_tick(proc, epoch, cancelled)
    cells = mq.ctl("blocks",X-5,Y-1,Z-5,X+5,TOP-1,Z+5)["blocks"]
    rock = {(x,y,z) for x,y,z,state in cells if state=="minecraft:stone"}
    check(rock == {(x,y,z) for x in range(X-5,X+6) for y in range(Y-1,TOP)
                   for z in range(Z-5,Z+6) if (x,y,z) not in ((X,Y,Z),(X,Y+1,Z))},
          "Missing sealed stone roof or side wall")
    emit("fixture", epoch=epoch, policy=POLICY, picks=PICKS, logs=sorted(LOGS), start=START)


def sample(proc,epoch,cancelled,running):
    tick = playing_tick(proc,epoch,cancelled)
    s = mq.call("game.get_state",entities=False)
    campaign = mq.call("agent.campaign_status")
    inventory = mq.ctl("inventory")
    check(s["instance"]==NAME and s["inWorld"] and s["dimension"]==lab.credits.OVERWORLD
          and not (s["dead"] or s["creative"]) and campaign["active"] is running
          and (not running or not campaign["creativeSeen"] and campaign["respawns"]==0),
          "Lost survival campaign")
    picks = {stack["slot"]:((stack["item"]).removeprefix("minecraft:"),stack["durability_left"])
             for stack in inventory["hotbar"]+inventory["main"]
             if (stack.get("item") or "").endswith("_pickaxe")}
    row = dict(tick=tick, running=running, pos=s["block"], ground=s["onGround"], hp=s["health"],
               wet=s["inWater"], air=s["air"], cursor=s["cursor"], picks=picks,
               strategy=(campaign.get("lastResult") or {}).get("strategy"),
               logs=sum(i["count"] for i in s["inventory"] if i["item"]=="minecraft:oak_log"))
    emit("sample",**row)
    return row


def tools(row):
    # JSON object keys become strings when replaying a saved log.
    return {int(i):tuple(pick) for i,pick in row["picks"].items()}


def verify(rows,epoch,page):
    first,end = rows[0],rows[-1]
    check(first["pos"]==START and first["ground"] and first["logs"]==0 and
          tools(first)==PICKS and not first["running"], "Incorrect worn start")
    previous = previous_live = first
    stair = swapped = False
    wear = set()
    treads,held = [],[]
    last = (6,2)
    for row in rows:
        x,y,z = row["pos"]
        check(row["hp"]==20 and not row["wet"] and row["air"]==300 and
              abs(x-X)<15 and abs(z-Z)<15 and Y<=y<=TOP+1 and
              0<=row["tick"]-previous["tick"]<=30 and row["cursor"]>=previous["cursor"]
              and abs(y-previous["pos"][1])<=1, "Unsafe or discontinuous ascent")
        previous = row
        picks = tools(row)
        check(all(name in MAX and type(n) is int and 0<n<=3 for name,n in picks.values())
              and [n for name,n in picks.values() if name=="iron_pickaxe"]==[3],
              "Iron reserve lost or unknown tool wear")
        cheap = tuple(sum(n for name,n in picks.values() if name==item)
                      for item in ("stone_pickaxe","wooden_pickaxe"))
        check(all(a<=b for a,b in zip(cheap,last)) and (cheap[1]==2 or cheap[0]==0),
              "Tool gain or premature wooden use")
        last = cheap
        if row["running"]:
            previous_live = row
            check(not held and row["tick"]-first["tick"]<=2000, "Late or restarted campaign")
            stair |= row["strategy"]=="cut_return_step"
            if cheap[0] in (4,5):
                wear.add("first stone")
            if cheap[0] in (1,2):
                wear.add("second stone")
                swapped |= any(i<9 and name=="stone_pickaxe" for i,(name,_) in picks.items()) and 14 not in picks
            if cheap[1]==1:
                wear.add("wood")
            if row["ground"] and y==Y+len(treads)+1 and y<=TOP-1:
                prev = treads[-1] if treads else START
                check(stair and abs(x-prev[0])+abs(z-prev[2])==1, "Missing adjacent rising tread")
                treads.append(row["pos"])
        elif row is not first:
            check(row["ground"] and y==TOP and row["logs"]==1, "Lost pickup or landing")
            if not held:
                check(previous_live["ground"] and previous_live["logs"]==1
                      and previous_live["pos"][1]==TOP, "Missing live surface pickup")
            check(not held or row["pos"]==held[0]["pos"],"Landing moved after stop")
            held.append(row)
    check(len(treads)==TOP-Y-1 and swapped and len(wear)==3 and last==(0,0) and held and
          end["tick"]-held[0]["tick"]>=10, "No proven swap, ascent, hand fallback or hold")
    events = page["events"]
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=end["cursor"]
          and [e["id"] for e in events]==list(range(first["cursor"]+1,page["cursor"]+1))
          and not any(e["type"] in ("player_died","world_left","disconnected","block_placed")
                      for e in events), "Interrupted campaign or missing history")
    cuts = [e for e in events if e["type"]=="block_mined" and tuple(e["data"]["pos"]) in LOGS]
    check(len(cuts)==1 and cuts[0]["id"]<=end["cursor"] and any(
          e["type"]=="mission_step_started" and e["id"]<cuts[0]["id"]
          and e["data"].get("tool")=="baritone.mine"
          and e["data"].get("observedAt")==cuts[0]["data"]["pos"] for e in events),
          "Missing pinned surface log receipt")
    return dict(wear=sorted(wear), treads=treads, log=cuts[0]["data"]["pos"], end=end["pos"],
                elapsedTicks=held[0]["tick"]-first["tick"], heldTicks=end["tick"]-held[0]["tick"])


def receipts(proof):
    field.server_items("iron_pickaxe[minecraft:damage=247]",1)
    field.server_items("wooden_pickaxe",0)
    field.server_items("stone_pickaxe",0)
    field.server_items("oak_log",1)
    for p in sorted(LOGS):
        field.expect(p,"air" if list(p)==proof["log"] else "oak_log")
    for x,y,z in [START,*proof["treads"],proof["end"]]:
        field.expect((x,y-1,z),"stone")
        field.expect((x,y,z),"air")
        field.expect((x,y+1,z),"air")
    # Head clearance above the preceding riser adds three overhead
    # stone cuts. Ten cuts in all, beyond the eight cheap uses.
    for x,y,z in [START,*proof["treads"][:2]]:
        field.expect((x,y+2,z),"air")
    reply = field.cmd("execute if block ~ ~-1 ~ stone if block ~ ~ ~ air if block ~ ~1 ~ air")
    check(reply.get("chat",[])[-1:]==["Test passed"],"Server did not confirm dry footing")


def trial(proc,epoch,cancelled):
    setup(proc,epoch,cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    check(mq.call("agent.campaign_start",**POLICY)["active"] is True,"Campaign refused")
    deadline = time.monotonic()+100
    while time.monotonic()<deadline:
        time.sleep(.06)
        row = sample(proc,epoch,cancelled,True)
        rows.append(row)
        if len(rows)%10==0:
            audit(cursors)
        if row["logs"] and row["ground"] and row["pos"][1]==TOP:
            break
    else:
        raise RuntimeError("No surface wood receipt within 100 seconds")
    check(mq.call("agent.campaign_cancel")["active"] is False,"Campaign remained active")
    rows.append(sample(proc,epoch,cancelled,False))
    deadline = time.monotonic()+5
    stopped = rows[-1]["tick"]
    while rows[-1]["tick"]-stopped<10:
        check(time.monotonic()<deadline,"Frozen landing")
        time.sleep(.06)
        rows.append(sample(proc,epoch,cancelled,False))
    field_lab.session(proc,epoch)
    page = mq.call("agent.wait",after=rows[0]["cursor"],all=True,limit=128)
    audit(cursors)
    emit("history",events=[e for e in page["events"] if e["type"] in ("block_mined","mission_step_started")])
    proof = verify(rows,epoch,page)
    receipts(proof)
    return proof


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
        print(json.dumps(run(parser.parse_args().version, lambda: interrupted, scenario=trial)), flush=True)
    except Exception as exc:
        print(json.dumps(dict(event="verdict", passed=False, supplied=True, creditsEligible=False, reason=str(exc))), flush=True)
        sys.exit(1)
