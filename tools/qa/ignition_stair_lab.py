"""Supplied FleetLab stair to Nether. No credits eligibility or commands after setup.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 480 -- python3 -B -u tools/qa/ignition_stair_lab.py VERSION
"""
import argparse
import os
from pathlib import Path
import signal
import sys
import tempfile
import time

if __name__=="__main__":
    os.environ["MQ_INSTANCE"]="mineagent-lab-2"

import field
from field import X,Z,check
import field_lab
from field_lab import NAME,lab
import mq
from reserve_lab import playing_tick
from rest_lab import emit

OVER, NETHER = lab.credits.OVERWORLD, "minecraft:the_nether"
Y = -40
STAIR = [[X-3,Y-2,Z],[X-2,Y-2,Z],[X-1,Y-1,Z],[X,Y,Z]]
GRAVEL = [[X+5,Y,Z]]+[[X+x,Y,Z+z] for x in (5,6,7) for z in (-3,3)]
KIT = dict(obsidian=10,iron_ingot=1,diamond_pickaxe=1,shield=1,iron_chestplate=1,
           iron_leggings=1,iron_helmet=1,iron_boots=1,stone_axe=1,cooked_porkchop=2,
           crafting_table=1,furnace=1,water_bucket=1,bucket=1,feather=4,cobblestone=48)
POLICY = dict(goal="credits",freshWorld=True,fastStart=True,autoRespawn=False,allowBreak=True,
              allowPlace=True,surveyLakes=True,explore=True,seconds=300)


def chamber():
    cells = mq.ctl("blocks",X-3,Y-2,Z-6,X+12,Y+5,Z+6)["blocks"]
    return {tuple(b[:3]):b[3].split("[")[0].removeprefix("minecraft:") for b in cells}


def setup(proc,epoch):
    field_lab.session(proc,epoch)
    field.reset()
    field.cmd(f"fill {X-8} {Y-6} {Z-10} {X+16} {Y+9} {Z+10} stone")
    for x,y,z in STAIR:
        field.cmd(f"fill {x} {y} {z} {x} {y+2} {z} air")
    field.cmd(f"fill {X+1} {Y} {Z-6} {X+12} {Y+3} {Z+6} air")
    for p in GRAVEL:
        field.cmd(f"setblock {field.xyz(p)} gravel")
    field.tp(*STAIR[0])
    field.ticks(10)
    field.supply(**KIT)
    playing_tick(proc,epoch,lambda:False)
    for item in ("flint","flint_and_steel","gravel","fire_charge"):
        field.server_items(item,0)
    for item in ("iron_ingot","obsidian"):
        field.server_items(item,KIT[item])
    for x,y,z in STAIR:
        field.expect((x,y-1,z),"stone")
        for h in range(3):
            field.expect((x,y+h,z),"air")
    for p in GRAVEL:
        field.expect(p,"gravel")
    cells = chamber()
    check(not {"obsidian","nether_portal","fire"}.intersection(cells.values())
          and all(cells.get((x,y,z),"air") == ("stone" if y not in range(Y,Y+4)
              else "gravel" if [x,y,z] in GRAVEL else "air")
              for x in range(X+1,X+13) for y in range(Y-1,Y+6) for z in range(Z-6,Z+7)),
          "Invalid room, floor or low roof")
    hint = mq.call("agent.progression",**dict(POLICY,goal="dragon",pinnedGather=True))["next"]
    check(hint["kind"]=="scout" and hint.get("forFlint") is True and hint["lookFor"]==["gravel"]
          and hint["nearbyMatches"]==0, ("Expected post-iron flint search",hint))
    check(not mq.call("agent.campaign_status")["active"],"Busy campaign")
    emit("fixture",epoch=epoch,stair=STAIR,gravel=GRAVEL,kit=KIT,goal=POLICY,hint=hint)


def audit(cursors,changes):
    for stream,after in cursors.items():
        page=mq.ctl(stream,"--since",after)
        for e in page["events"]:
            after+=1
            check(e["seq"]==after,"Discontinuous audit")
            if stream=="input-log":
                check(e.get("origin")=="game" and e.get("kind") not in (None,"command"),
                      "Unexpected input after handoff")
            else:
                check(e["event"] not in ("user-input","world","death","teleport")
                      and not (e["event"]=="screen" and e["to"] in ("creative","gamemode-switcher")),
                      "Intervention or unsafe session")
                if e["event"]=="dimension":
                    check(not changes and e["from"]==OVER and e["to"]==NETHER,"Unexpected dimension")
                    changes.append(e)
        check(after==page["last"],"Missing audit tail")
        cursors[stream]=after


def gate(cells):
    portal = {p for p,b in cells.items() if b=="nether_portal"}
    obsidian = {p for p,b in cells.items() if b=="obsidian"}
    if len(portal)!=6 or len(obsidian)!=10:
        return None
    x,y,z=map(min,zip(*portal))
    dx = int(any(p[0]!=x for p in portal))
    def at(i,h):
        return x+i*dx,y+h,z+i*(1-dx)
    if portal!={at(i,h) for i in (0,1) for h in range(3)}:
        return None
    if obsidian!={at(i,h) for i in (-1,0,1,2) for h in ((0,1,2) if i in (-1,2) else (-1,3))}:
        return None
    return dict(portal=sorted(portal),frame=sorted(obsidian))


def sample(proc,epoch,running):
    check(lab.owns_control(proc,NAME),"Lost isolated client")
    state=mq.ctl("state")
    server=mq.ctl("status")["server"]
    bridge=mq.call("mineagent.bridge_status")
    dim=state["dimension"]
    check(state["world"]==lab.WORLD and dim in (OVER,NETHER) and state["gamemode"]=="survival"
          and server["address"]=="local" and server["players"]==[server["name"]]==["CourseQA2"]
          and bridge["instance"]==NAME and bridge["epoch"]==epoch,
          "Changed world, player or bridge")
    # During the client level swap the native Snapshot has no player.
    # Keep auditing the server and epoch. Never accept a nameless live sample.
    if not bridge["inWorld"] and not bridge.get("player"):
        return None
    check(bridge["player"]=="CourseQA2", "Changed native player")
    if not bridge["inWorld"] or not state.get("player") or server["dimension"]!=dim:
        return None
    status=mq.call("agent.campaign_status")
    check(status["active"] is running and (not running or status["creativeSeen"] is False
          and status["respawns"]==0),"Campaign stopped or left survival")
    # A cursor stack during an equipment swap is absent from inventory counts.
    if state["screen"] != "playing":
        return None
    items=field.counts()
    last=status.get("lastResult") or {}
    p=state["player"]
    row=dict(tick=state["ticks"],dim=dim,pos=p["block_pos"],hp=p["health"],screen=state["screen"],
             cursor=bridge["cursor"],phase=status.get("phase"),strategy=last.get("strategy"),
             action=last.get("action"),gravelRolls=status.get("gravelRolls"),**{k:items.get(k,0) for k in
             ("obsidian","iron_ingot","gravel","flint","flint_and_steel")})
    emit("sample",**row)
    return row


def verify(rows,change,lit,events):
    first,last=rows[0],rows[-1]
    check(first["pos"]==STAIR[0] and first["dim"]==OVER and first["obsidian"]==10
          and first["iron_ingot"]==1 and first["gravel"]==first["flint"]==first["flint_and_steel"]==0,
          "Invalid supplied start")
    check(change["event"]=="dimension" and change["from"]==OVER and change["to"]==NETHER and last["dim"]==NETHER
          and last["screen"]=="playing" and all(r["dim"]==OVER for r in rows[:-1])
          and len(last["pos"])==3 and all(type(x) is int for x in last["pos"]),"Missing Nether arrival")
    check(lit and any(r["tick"]==lit["tick"] and r["cursor"]==lit["cursor"]
          and r["obsidian"]==r["iron_ingot"]==0 and r["flint_and_steel"]==1 for r in rows[:-1])
          and gate({tuple(p):name for k,name in (("portal","nether_portal"),("frame","obsidian"))
                      for p in lit[k]}) and lit["tick"]<change["tick"]<=last["tick"],"No lit gate before transit")
    check(all(r["hp"]==20 for r in rows)
          and all(a["tick"]<=b["tick"] and a["cursor"]<=b["cursor"] and a["obsidian"]>=b["obsidian"]
                  for a,b in zip(rows,rows[1:])), "Damage, lost clock or unaudited inventory gain")
    check(last["obsidian"]==last["iron_ingot"]==0 and last["flint_and_steel"]==1,
          "Unverified material consumption")
    check([e["id"] for e in events]==list(range(first["cursor"]+1,last["cursor"]+1))
          and all(e["type"] not in ("player_died","world_left","disconnected") for e in events),
          "Broken mission history")
    gravel=next((e for e in events if e["type"]=="block_mined" and e["data"]["pos"] in GRAVEL),None)
    craft=[e for e in events if e["type"] in ("mission_step_started","mission_step_verified")
           and e["data"].get("tool")=="crafting.craft"
           and e["data"].get("arguments",{}).get("item")=="minecraft:flint_and_steel"]
    check(gravel and [e["type"] for e in craft]==["mission_step_started","mission_step_verified"]
          and gravel["id"] < craft[0]["id"] < craft[1]["id"] <= lit["cursor"],
          "No mined seam followed by verified ignition craft")
    ascent=next((r for r in rows if r["pos"][1]==Y and r["dim"]==OVER and r["cursor"]<gravel["id"]),None)
    tool=next((r for r in rows if r["dim"]==OVER and r["flint_and_steel"]==1 and r["iron_ingot"]==0
               and r["cursor"]>=craft[0]["id"] and r["tick"]<lit["tick"]),None)
    check(ascent and tool and ascent["tick"]<tool["tick"],"Missing ascent or carried ignition")
    return dict(gravel=gravel["data"]["pos"],ascentTick=ascent["tick"],craftEvent=craft[1]["id"],
                igniterTick=tool["tick"],lit=lit,transition=change,arrival=last["pos"],
                roofWork=any(r["strategy"]=="portal_headroom" for r in rows))


def trial(proc,epoch):
    setup(proc,epoch)
    cursors={k:mq.ctl(k)["last"] for k in ("input-log","events")}
    first=sample(proc,epoch,False)
    check(first is not None,"Missing pre-campaign sample")
    rows,events,changes=[first],[],[]
    after=first["cursor"]
    lit=None
    check(mq.call("agent.campaign_start",**POLICY)["active"] is True,"Campaign refused")
    deadline=time.monotonic()+290
    while time.monotonic()<deadline:
        time.sleep(.1)
        r=sample(proc,epoch,True)
        audit(cursors,changes)
        if r is None:
            continue
        if r["dim"]==NETHER and r["screen"]!="playing":
            continue
        rows.append(r)
        if r["cursor"]-after>=64 or r["dim"]==NETHER:
            page=mq.call("agent.wait",after=after,all=True,limit=128)
            check(page["epoch"]==epoch and not page["truncated"] and page["cursor"]>=r["cursor"],
                  "Lost native events")
            events.extend(e for e in page["events"] if e["id"]<=r["cursor"])
            after=r["cursor"]
        if r["dim"]==NETHER:
            break
        if lit is None and r["flint_and_steel"] and r["obsidian"]==0:
            observed=gate(chamber())
            if observed:
                lit=dict(observed,tick=r["tick"],cursor=r["cursor"])
                emit("ignited",**lit)
    else:
        raise RuntimeError("Timed out before Nether entry")
    check(mq.call("agent.campaign_cancel")["active"] is False,"Agent still running")
    audit(cursors,changes)
    check(len(changes)==1,"No independent dimension event")
    emit("history",events=[e for e in events if e["type"] in
         ("block_mined","mission_step_started","mission_step_verified","mine_failed")])
    return verify(rows,changes[0],lit,events)


def run(version):
    check(field.INSTANCE==mq.INSTANCE==NAME,"Wrong portal session")
    lab.private_display()
    folder=lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(),"Missing resources")
    lab.CACHE.mkdir(parents=True,exist_ok=True,mode=0o700)
    check(lab.CACHE.resolve()==lab.CACHE and lab.CACHE.stat().st_uid==os.getuid()
          and not lab.CACHE.stat().st_mode & 0o022,"Unsafe workspace")
    with tempfile.TemporaryDirectory(dir=lab.CACHE,prefix="ignition-") as home, \
         tempfile.TemporaryDirectory(dir="/tmp",prefix="ignite-") as tmp:
        game,runtime=Path(home),Path(tmp)
        lab.copy_world(game)
        previous=mq.RUN
        try:
            mq.RUN=runtime/"horizon-mineagent"
            mq.RUN.mkdir(mode=0o700)
            proc=lab.launch(game,folder,runtime)
            try:
                lab.wait_course(proc,lambda:False)
                epoch=field_lab.session(proc)
                proof=trial(proc,epoch)
            finally:
                lab.shutdown(proc,NAME)
            check(proc.returncode==0,"Unclean exit")
        finally:
            mq.RUN=previous
    return dict(passed=True,epoch=epoch,version=version,**proof)


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    def interrupt(signum, frame):
        raise KeyboardInterrupt(signal.Signals(signum).name)
    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,interrupt)
    try:
        emit("verdict",**run(parser.parse_args().version))
    except (Exception,KeyboardInterrupt) as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
