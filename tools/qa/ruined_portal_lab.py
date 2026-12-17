"""Disposable supplied portal patch through Nether arrival. No scaffold stock.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 360 -- python3 -B -u tools/qa/ruined_portal_lab.py VERSION --case base
Use --case side for a hanging middle gap, --turn 0..3 for orientation.
"""
import argparse
import os
import signal
import sys
import time

if __name__=="__main__":
    os.environ["MQ_INSTANCE"]="mineagent-lab-2"

from portal_recovery_lab import at, box, ORIGIN, field, field_lab, mq, check, emit, stair
from stair_escape_lab import run
from post_diamond_lab import nether_session

POLICY = dict(stair.POLICY, speedcast=True, surveyLakes=False, lakeSearchLegs=0, seconds=90)
KIT = dict(flint_and_steel=1,iron_pickaxe=1,shield=1,iron_chestplate=1,
           stone_axe=1,cooked_porkchop=3)


def geometry(turn,case):
    check(case in ("base","side") and turn in range(4),"Unknown repair")
    rim = {at(turn,x,y,2) for x in (-1,0,1,2)
           for y in ((0,4) if x in (0,1) else (1,2,3))}
    inside = {at(turn,x,y,2) for x in (0,1) for y in (1,2,3)}
    gaps = {at(turn,x,0,2) for x in (0,1)} if case=="base" else {at(turn,-1,2,2)}
    return rim,inside,gaps


def chamber(turn,case,filled=False,lit=False):
    rim,inside,gaps = geometry(turn,case)
    cells = {at(turn,x,-1,z):"stone" for x in range(-6,7) for z in range(-6,7)}
    cells.update({p:"obsidian" for p in (rim if filled else rim-gaps)})
    if lit:
        cells.update({p:"nether_portal" for p in inside})
    return cells


def observe(turn):
    rows = mq.ctl("blocks", *box(turn,(-6,-1,-6),(6,5,6)))["blocks"]
    return {tuple(v[:3]):v[3].split("[")[0].removeprefix("minecraft:") for v in rows}


def setup(proc,epoch,turn,case,cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    rim,inside,gaps = geometry(turn,case)
    for low,high,name in [((-9,-3,-9),(9,8,9),"stone"),((-8,0,-8),(8,7,8),"air")]:
        field.cmd(f"fill {field.xyz(box(turn,low,high))} {name}")
    for p in sorted(rim-gaps):
        field.cmd(f"setblock {field.xyz(p)} obsidian")
    field.tp(*ORIGIN)
    field.ticks(12)
    field.cmd("kill @e[type=minecraft:item,distance=..14]")
    kit = dict(KIT,obsidian=len(gaps))
    field.supply(**kit)
    stair.playing_tick(proc,epoch,cancelled)
    field_lab.session(proc,epoch)
    check(field.player()["block_pos"]==list(ORIGIN) and observe(turn)==chamber(turn,case),
          "Incorrect chamber, extra stock or pre-lit aperture")
    field.inventory(kit)
    for item in ("obsidian","flint_and_steel","fire_charge","cobblestone","dirt","diamond_pickaxe"):
        field.server_items(item,kit.get(item,0))
    for p in rim|inside:
        field.expect(p,"obsidian" if p in rim-gaps else "air")
    for x in (0,1):
        field.expect(at(turn,x,-1,2),"stone")
    check(not mq.call("agent.campaign_status")["active"],"Unexpected active campaign")
    hint = mq.call("agent.progression", **dict(POLICY, goal="dragon", pinnedGather=True, creditsRun=True))["next"]
    emit("fixture",case=case,quarterTurns=turn,epoch=epoch,kit=kit,goal=POLICY,
         frame=sorted(rim-gaps),missing=sorted(gaps),aperture=sorted(inside),hint=hint)
    check(hint["kind"]=="build_portal",("No repair handoff",hint))


def clicks(builder,turn,case):
    rim,_,gaps = geometry(turn,case)
    cells = builder["cells"]
    check(builder["tool"]=="baritone.build" and builder["completed"] is True and
          builder["finished"] is True and len(cells)==10 and {tuple(c["pos"]) for c in cells}==rim,
          "Missing ten-cell repair receipt")
    receipts = []
    for c in cells:
        p = tuple(c["pos"])
        check(c["verified"] is True and c["block"]==c["observed"]=="minecraft:obsidian"
              and c["original"]==("minecraft:air" if p in gaps else "minecraft:obsidian")
              and c["breakConfirmed"] is False and c["placementConfirmed"] is (p in gaps),
              ("Unauthorized edit or unverified gap",p))
        if p not in gaps:
            check(all(c.get(key) is None for key in
                  ("clickedTick","clickedSupport","clickedFace","clickedFrom","beforeCount")),
                  "Unnecessary click on existing frame")
            continue
        face = (0,1,0) if case=="base" else (0,-1,0)
        support = tuple(a-b for a,b in zip(p,face))
        check(tuple(c["clickedSupport"])==support and tuple(c["clickedFace"])==face
              and tuple(c["clickedFrom"])==ORIGIN and type(c["clickedTick"]) is int
              and type(c["beforeCount"]) is int and support in chamber(turn,case),
              ("Placement outside the authorized face or stance",p))
        receipts.append(c)
    receipts.sort(key=lambda c:c["clickedTick"])
    check(len({c["clickedTick"] for c in receipts})==len(gaps)
          and [c["beforeCount"] for c in receipts]==list(range(len(gaps),0,-1)),
          "Missing inventory delta or duplicate click")
    return receipts


def verify(turn,case,rows,lit,changes,events):
    first,end = rows[0],rows[-1]
    rim,aperture,gaps = geometry(turn,case)
    check(first["pos"]==list(ORIGIN) and first["obsidian"]==len(gaps) and end["obsidian"]==0
          and all(r["hp"]==20 and r["flint_and_steel"]==1 and r["screen"]=="playing" for r in rows)
          and all(a["cursor"]<=b["cursor"] and a["tick"]<=b["tick"] and a["obsidian"]>=b["obsidian"]
                  for a,b in zip(rows,rows[1:])), "Bad start, damage or alternate stock")
    check(all(r["dim"]==stair.OVER for r in rows[:-1]) and end["dim"]==stair.NETHER
          and len(changes)==1 and changes[0]["event"]=="dimension"
          and changes[0]["from"]==stair.OVER and changes[0]["to"]==stair.NETHER
          and len(end["pos"])==3 and all(type(v) is int for v in end["pos"]), "No physical transit")
    ids=[e["id"] for e in events]
    check(ids==list(range(first["cursor"]+1,end["cursor"]+1)),
          ("Lost native history",first["cursor"],end["cursor"],ids))
    starts=[e["id"] for e in events if e["type"]=="campaign_started"]
    check(len(starts)==1,("Campaign start count",starts))
    # campaign_tick detaches the active campaign, stops stale movement and
    # clicks on dimension change, then resumes the same campaign. Require
    # that exact reset between the last Overworld sample and proven arrival.
    stops=[(e["id"],e["data"].get("reason")) for e in events if e["type"]=="stopped"]
    check(len(stops)==1 and stops[0][1]=="dimension_changed"
          and starts[0]<=rows[-2]["cursor"]<stops[0][0]<=end["cursor"],
          ("Missing dimension reset or unexpected interruption",stops,rows[-2]["cursor"],end["cursor"]))
    for e in events:
        check(e["type"] not in ("block_mined","player_died","world_left","disconnected",
                                "campaign_ended","player_hurt","damage_taken")
              and not (e["type"]=="mission_step_started" and e["data"].get("tool") in
                       ("baritone.mine","crafting.craft","furnace.smelt")),
              ("Interruption or resource diversion",e["id"],e["type"],e.get("data",{}).get("tool")))
    builds = [e for e in events if e["type"]=="builder_ended"]
    check(len(builds)==1,"Expected one repair")
    patches = clicks(builds[0]["data"],turn,case)
    check(lit and sorted(map(tuple,lit["portal"]))==sorted(aperture)
          and sorted(map(tuple,lit["frame"]))==sorted(rim)
          and first["tick"]<lit["tick"]<changes[0]["tick"]<=end["tick"]
          and builds[0]["id"]<=lit["cursor"]
          and any(r["tick"]==lit["tick"] and r["cursor"]==lit["cursor"] and r["obsidian"]==0
                  for r in rows[1:-1]),"Missing ignition after repair and before transit")
    return dict(case=case,quarterTurns=turn,repairs=patches,lit=lit,arrival=end["pos"],
                transition=changes[0],entryTicks=end["tick"]-first["tick"])


def trial(proc,epoch,cancelled,turn,case):
    setup(proc,epoch,turn,case,cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    first = stair.sample(proc,epoch,False)
    check(first and first["pos"]==list(ORIGIN),"Missing start")
    rows,changes = [first],[]
    lit = None
    check(mq.call("agent.campaign_start",**POLICY)["active"] is True,"Campaign refused")
    deadline=time.monotonic()+75
    while time.monotonic()<deadline:
        check(not cancelled(),"Interrupted")
        time.sleep(.09)
        row = stair.sample(proc,epoch,True)
        stair.audit(cursors,changes)
        if row is None:
            continue
        rows.append(row)
        if row["dim"]==stair.NETHER:
            break
        if not lit and not row["obsidian"]:
            cells = observe(turn)
            if cells==chamber(turn,case,filled=True,lit=True):
                lit = dict(stair.gate(cells),tick=row["tick"],cursor=row["cursor"])
                emit("ignited",**lit)
    else:
        raise RuntimeError("No Nether arrival before deadline")
    page=mq.call("agent.wait",after=first["cursor"],all=True,limit=128)
    emit("history",start=first["cursor"],lastOverworld=rows[-2]["cursor"],arrival=rows[-1]["cursor"],
         transitions=changes,pageCursor=page["cursor"],truncated=page["truncated"],
         records=[dict(id=e["id"],type=e["type"],reason=(e.get("data") or {}).get("reason"),
                       tool=(e.get("data") or {}).get("tool")) for e in page["events"]])
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=rows[-1]["cursor"],
          "Missing native repair history")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    stair.audit(cursors,changes)
    events=[e for e in page["events"] if e["id"]<=rows[-1]["cursor"]]
    emit("builder",records=[e for e in events if e["type"]=="builder_ended"])
    return verify(turn,case,rows,lit,changes,events)


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case",choices=("base","side"),default="base")
    parser.add_argument("--turn",type=int,choices=range(4),default=0)
    args=parser.parse_args()
    interrupted=False

    def cancel(signum,frame):
        global interrupted
        interrupted=True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        proof=run(args.version,lambda:interrupted,
                  scenario=lambda *a: trial(*a,args.turn,args.case),final_session=nether_session)
        emit("verdict",**{k:v for k,v in proof.items() if k not in ("event","supplied","creditsEligible")})
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
