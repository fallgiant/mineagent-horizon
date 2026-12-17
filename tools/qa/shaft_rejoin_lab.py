"""Supplied S21 diamond side pocket in a disposable solo FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/shaft_rejoin_lab.py VERSION

Repeat with --wet for the blocked return. The campaign receives neither
a route nor a recorded trail. Only a verified post-shutdown verdict counts.
"""
import argparse
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from deep_lake_lab import (GOAL, NAME, X, Z, audit, check, emit, field, field_lab,
                           lab, mq, playing_tick, require_test, run)
from probe_pack_lab import GEAR

Y = -8
BASE = [X, Y, Z]
ORE = [X+4, Y, Z]
CAP = [X, 45, Z]
BAG = dict(iron_pickaxe=1, diamond=2, stick=4, stone_axe=1, crafting_table=1,
           furnace=1, flint_and_steel=1, water_bucket=1, cooked_beef=4,
           birch_log=2, cobblestone=192)
STATS = dict(sj_hit="custom:minecraft.damage_taken", sj_gem="mined:minecraft.diamond_ore",
             sj_pick="crafted:minecraft.diamond_pickaxe")
POLICY = dict(GOAL, seconds=160)


def layout(wet):
    # The original shaft ends above the branch. Gravel prevents a pillar
    # directly over every ore/workshop stance. Only the central cap varies.
    yield (X-8,Y-12,Z-8), (X+8,63,Z+8), "stone"
    yield (X-8,64,Z-8), (X+8,73,Z+8), "air"
    yield tuple(BASE), (X,20,Z), "air"
    yield (X+1,Y,Z), (X+4,Y+1,Z), "air"
    yield tuple(ORE), tuple(ORE), "diamond_ore"
    yield (X+1,35,Z), (X+4,35,Z), "gravel"
    if wet:
        yield tuple(CAP), tuple(CAP), "water"


def setup(proc, epoch, cancelled, wet):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    for a,b,block in layout(wet):
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {block}")
    field.tp(*BASE)
    field.ticks(10)
    for item,n in BAG.items():
        for i in range(0,n,64):
            field.give(item,min(n-i,64))
    field.inventory(BAG)
    for slot,name in GEAR.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{name}")
        field.server_items(name,1,slots=slot)
    for key,stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    field.expect(ORE,"diamond_ore")
    field.expect(CAP,"water[level=0]" if wet else "stone")
    field.server_items("diamond_pickaxe",0)
    field.server_items("diamond",2)
    playing_tick(proc,epoch,cancelled)
    hint = mq.call("agent.progression",**dict(POLICY,goal="dragon",pinnedGather=True,creditsRun=True))["next"]
    check(hint.get("kind")=="gather" and hint.get("observedAt")==ORE, ("No autonomous ore order",hint))
    emit("fixture",epoch=epoch,goal=POLICY,ore=ORE,base=BASE,wetCap=wet,kit=BAG,hint=hint)


def sample(proc, epoch, cancelled, active):
    # A crafting screen is part of the task. Check ownership and epoch
    # even during inventory operations rather than waiting out the menu.
    check(not cancelled() and lab.owns_control(proc, NAME), "Lost disposable client")
    host = field.guard()
    check(host["gamemode"] == "survival" and mq.call("mineagent.bridge_status")["epoch"] == epoch,
          "Changed survival session")
    tick = host["ticks"]
    state = mq.call("game.get_state",entities=False)
    status = mq.call("agent.campaign_status")
    check(state["instance"]==NAME and state["dimension"]==lab.credits.OVERWORLD
          and state["inWorld"] and not state["dead"] and not state["creative"]
          and status["active"] is active and (not active or
          status["creativeSeen"] is False and status["respawns"]==0), "Lost solo campaign")
    last = status.get("lastResult") or {}
    pick = sum(i["count"] for i in state["inventory"] if 0<=i["slot"]<36 and i["item"]=="minecraft:diamond_pickaxe")
    row = dict(tick=tick,pos=state["block"],ground=state["onGround"],hp=state["health"],
               wet=state["inWater"],cursor=state["cursor"],pick=pick,
               strategy=last.get("strategy") if active else None,
               legs=status["deepLakeLegs"] if active else 0)
    emit("sample",**row)
    return row


def verify(rows, epoch, page, wet):
    first,end = rows[0],rows[-1]
    check(first["pos"]==BASE and first["ground"] and first["pick"]==first["legs"]==0,
          "Not a fresh shaft handoff")
    events = page["events"]
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=end["cursor"]
          and [e["id"] for e in events]==list(range(first["cursor"]+1,page["cursor"]+1)),
          "Incomplete campaign history")
    crafts = [e["data"] for e in events if e["type"]=="crafting_completed"]
    check(len(crafts)==1 and crafts[0]["cleanupComplete"] and len(crafts[0]["completed"])==1
          and not any(e["type"] in ("player_hurt","world_left","player_died","disconnected",
                                    "workshop_interrupted","damage_taken") for e in events),
          "Missing workshop cleanup or interrupted run")
    gain = crafts[0]["completed"][0]
    check(gain["item"]=="minecraft:diamond_pickaxe" and gain["verifiedGain"]==gain["requestedGain"]==1,
          "Unverified diamond craft")
    made = join = base = flight = ascent = None
    prev = first
    for r in rows:
        x,y,z = r["pos"]
        check(not r["wet"] and r["hp"]==20 and 0<=r["tick"]-prev["tick"]<=35
              and prev["cursor"]<=r["cursor"] and prev["pick"]<=r["pick"]<=1,
              "Wet, damage, lost tool or clock regression")
        if r["pick"] and made is None:
            check(X<x<=X+4 and y==Y and z==Z,"Craft was not in the side pocket")
            made = r["tick"]
        if r["strategy"]=="rejoin_lake_probe":
            check(not wet and made is not None and r["legs"]==0 and y==Y,
                  "Missing funded rejoin or took blocked return")
            join = join or r["tick"]
        if join and r["ground"] and r["pos"]==BASE:
            base = base or r["tick"]
        if r["legs"] or r["strategy"]=="deep_lake_probe":
            check(not wet and base is not None and r["strategy"]=="deep_lake_probe",
                  "Unverified descent")
            flight = flight or r["tick"]
        if y<Y:
            check(not wet and flight is not None,"Descended without a safe exit")
        if y>Y and r["ground"]:
            check(wet and made is not None,"Premature ascent")
            ascent = r["tick"]
        prev = r
    check(made and end["ground"], "No crafted pick or supported arrival")
    if wet:
        check(ascent and end["pos"][1]>Y and made<ascent,"No safe alternative ascent")
        return dict(wetCap=True,crafted=made,refused=True,ascent=ascent)
    check(join and base and flight and made<=join<=base<=flight<end["tick"]
          and end["pos"][1]==Y-4 and end["legs"]>=1, "Incomplete rejoin and descent")
    return dict(wetCap=False,crafted=made,rejoining=join,returned=base,probe=flight,landing=end["pos"])


def trial(proc, epoch, cancelled, wet):
    setup(proc,epoch,cancelled,wet)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    start = time.monotonic()
    check(mq.call("agent.campaign_start",**POLICY)["active"] is True,"Campaign refused")
    try:
        while time.monotonic()-start < POLICY["seconds"]-10:
            r = sample(proc,epoch,cancelled,True)
            rows.append(r)
            if len(rows)%10==0:
                audit(cursors)
            y = r["pos"][1]
            if r["ground"] and (y>Y or y<=Y-4):
                break
            time.sleep(.03)
        else:
            raise RuntimeError("No supported departure")
    finally:
        check(mq.call("agent.campaign_cancel")["active"] is False,"Cancellation failed")
        audit(cursors)
    field_lab.session(proc,epoch)
    page = mq.call("agent.wait",after=rows[0]["cursor"],all=True,limit=128)
    emit("history",page=page)
    proof = verify(rows,epoch,page,wet)
    for name,n in (("sj_hit",0),("sj_gem",1),("sj_pick",1)):
        require_test(f"if score @s {name} matches {n}")
    field.server_items("diamond_pickaxe",1)
    field.server_items("diamond",0)
    field.expect(CAP,"water[level=0]" if wet else "stone")
    if wet:
        for dx,dz in ((0,1),(0,-1),(1,0),(-1,0)):
            field.expect((X+dx,Y-1,Z+dz),"stone")
    else:
        x,y,z = proof["landing"]
        field.expect((x,y-1,z),"stone")
        field.expect((x,y,z),"air")
        field.expect((x,y+1,z),"air")
    return proof


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--wet",action="store_true")
    args=parser.parse_args()
    interrupted=False

    def cancel(signum,frame):
        global interrupted
        interrupted=True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        result=run(args.version,lambda:interrupted,scenario=lambda *a:trial(*a,wet=args.wet))
        emit("verdict",**{k:v for k,v in result.items() if k not in ("event","supplied","creditsEligible")})
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
