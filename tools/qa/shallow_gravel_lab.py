"""Test dry gravel stairs and a flooded alternative on a disposable solo FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/shallow_gravel_lab.py VERSION --case flooded

Repeat with --case dry. Require exit zero and a passing verdict after shutdown.
Supplied terrain and equipment exclude this trial from the credits streak.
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
from ignition_stair_lab import KIT, POLICY
from reserve_lab import playing_tick
from rest_lab import audit, emit
from stair_escape_lab import run as disposable

START = (X, Y, Z)
NEAR = (X+3, Y-2, Z)
FAR = (X-4, Y-3, Z)
WATER = (X+3, Y-2, Z+1)
TARGET = {"dry": NEAR, "flooded": FAR}
GOAL = dict(POLICY, seconds=80)
SUPPLIES = dict(KIT, stone_shovel=1)
LOOT = ("gravel", "flint")


def stairs(case):
    x, y, z = TARGET[case]
    dx = 1 if x > X else -1
    return [(X+i*dx, Y-i, z) for i in range(1, Y-y+1)]


def fixture(case):
    # A second gravel block below each face prevents a straight downward
    # harvest from the surface. Each seam rests on solid stone.
    cells = {(x,y,z): "grass_block" if y == Y-1 else "dirt" if y == Y-2 else "stone"
             for x in range(X-6,X+7) for y in range(Y-5,Y) for z in range(Z-3,Z+4)}
    for x,y,z in (NEAR, FAR):
        cells[x,y,z] = cells[x,y-1,z] = "gravel"
    if case == "flooded":
        cells[WATER] = "water"
    return cells


def excavated(case):
    cells = fixture(case)
    for x,y,z in stairs(case):
        for h in range(y, Y):
            del cells[x,h,z]
    del cells[TARGET[case]]
    return cells


def terrain(expected):
    region = mq.ctl("blocks", X-6,Y-5,Z-3, X+6,Y+1,Z+3)["blocks"]
    cells = {tuple(b[:3]): b[3].split("[")[0].removeprefix("minecraft:") for b in region}
    check(cells == expected, ("Unexpected terrain", [(p, expected.get(p), cells.get(p))
          for p in cells.keys() | expected.keys() if cells.get(p) != expected.get(p)][:12]))


def setup(proc, epoch, cancelled, case):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    for lo, hi, block in ((5,3,"stone"),(2,2,"dirt"),(1,1,"grass_block")):
        field.cmd(f"fill {X-7} {Y-lo} {Z-7} {X+7} {Y-hi} {Z+7} {block}")
    for x,y,z in (NEAR,FAR):
        field.cmd(f"fill {x} {y-1} {z} {x} {y} {z} gravel")
    if case == "flooded":
        field.cmd(f"setblock {field.xyz(WATER)} water")
    field.ticks(10)
    field.supply(**SUPPLIES)
    terrain(fixture(case))
    for item in (*LOOT, "flint_and_steel", "fire_charge"):
        field.server_items(item,0)
    for p in (NEAR,FAR,WATER):
        field.expect(p,fixture(case)[p])
    hint = mq.call("agent.progression", **dict(GOAL,goal="dragon",pinnedGather=True,creditsRun=True))["next"]
    check(hint.get("kind") == "scout" and hint.get("forFlint") is True
          and hint.get("lookFor") == ["gravel"] and hint.get("nearbyMatches") == 4,
          ("Expected four observed gravel blocks with no direct gather", hint))
    emit("fixture", case=case, epoch=epoch, policy=GOAL, kit=SUPPLIES, hint=hint,
         near=NEAR, far=FAR, water=WATER if case=="flooded" else None)


def sample(proc, epoch, cancelled, running):
    tick = playing_tick(proc, epoch, cancelled)
    game = mq.call("game.get_state", entities=False)
    campaign = mq.call("agent.campaign_status")
    check(game["instance"] == field_lab.NAME and game["inWorld"] and not game["dead"]
          and not game["creative"] and campaign["active"] is running and
          (not running or campaign["creativeSeen"] is False and campaign["respawns"] == 0),
          "Unexpected campaign or player state")
    last = campaign.get("lastResult") or {}
    counts = field.counts()
    row = dict(tick=tick, cursor=game["cursor"], pos=game["position"], ground=game["onGround"],
               hp=game["health"], wet=game["inWater"], air=game["air"], phase=campaign.get("phase"),
               strategy=last.get("strategy"), pin=(last.get("gravelStair") or {}).get("pos"),
               destination=last.get("destination"), gravel=counts.get("gravel",0), flint=counts.get("flint",0))
    emit("sample", **row)
    return row


def verify(case, rows, epoch, page):
    target = list(TARGET[case])
    first, last = rows[0], rows[-1]
    check(first["ground"] and math.dist(first["pos"], [X+.5,Y,Z+.5]) < .04
          and first["gravel"] == first["flint"] == 0, "Invalid campaign start")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= last["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1,page["cursor"]+1))
          and sum(e["type"]=="campaign_started" for e in events) == 1
          and not any(e["type"] in ("navigation_started","mine_failed","player_died","world_left",
                                    "disconnected","job_failed") for e in events), "Interrupted campaign")
    started = [e for e in events if e["type"]=="mission_step_started" and e["data"].get("tool")=="baritone.mine"]
    mined = [e for e in events if e["type"]=="block_mined"]
    check(len(started)==len(mined)==1 and started[0]["data"]["observedAt"]==mined[0]["data"]["pos"]==target
          and started[0]["id"] < mined[0]["id"], "Missing or wrong pinned mining receipt")
    previous = first
    planned = []
    for row in rows:
        dt = row["tick"]-previous["tick"]
        check(0<=dt<=30 and row["cursor"]>=previous["cursor"] and row["hp"]==20
              and row["wet"] is False and row["air"]==300 and target[1]-.05<=row["pos"][1]<=Y+.05
              and math.dist(row["pos"],previous["pos"])<=1+.42*dt, ("Unsafe or discontinuous stair",row))
        if row["pin"] is not None:
            check(row["pin"]==target and row["strategy"]=="cut_return_step", ("Unsafe seam choice",row))
            if not planned or planned[-1]!=row["destination"]:
                planned.append(row["destination"])
        previous = row
    check(planned==[list(p) for p in stairs(case)], ("Missing verified stair leg",planned))
    check(last["gravel"]+last["flint"]==1 and last["cursor"]>=mined[0]["id"],
          "Unconfirmed pickup")
    return dict(case=case, target=target, protected=NEAR if case=="flooded" else FAR,
                steps=planned, mined=mined[0]["id"], ticks=last["tick"]-first["tick"],
                drop="flint" if last["flint"] else "gravel")


def trial(proc, epoch, cancelled, case):
    setup(proc,epoch,cancelled,case)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True,"Campaign refused")
    deadline = time.monotonic()+65
    while time.monotonic()<deadline:
        time.sleep(.04)
        row = sample(proc,epoch,cancelled,True)
        rows.append(row)
        if row["gravel"]+row["flint"]==1:
            break
        if len(rows)%8==0:
            audit(cursors)
    else:
        raise RuntimeError("No gravel or flint pickup in 65 seconds")
    check(mq.call("agent.campaign_cancel")["active"] is False,"Campaign did not stop")
    audit(cursors)
    page = mq.call("agent.wait",after=rows[0]["cursor"],all=True,limit=128)
    emit("history", events=[e for e in page["events"] if e["type"] in
                            ("mission_step_started","block_mined","mine_failed")])
    proof = verify(case,rows,epoch,page)
    field_lab.session(proc,epoch)
    # Server predicates run only after cancellation, and never edit the world.
    expected = excavated(case)
    terrain(expected)
    for p in set(fixture(case))-set(expected) | {NEAR,FAR,WATER}:
        field.expect(p,expected.get(p,"air"))
    for x,y,z in [START,*stairs(case)]:
        field.expect((x,y-1,z),expected[x,y-1,z])
    for item in LOOT:
        field.server_items(item,int(item==proof["drop"]))
    field.server_items("iron_ingot",1)
    field.server_items("obsidian",10)
    return proof


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case",choices=tuple(TARGET),default="flooded")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        print(json.dumps(disposable(args.version,lambda:interrupted,
                                    scenario=lambda *a:trial(*a,args.case))),flush=True)
    except Exception as exc:
        emit("verdict",passed=False,case=args.case,reason=str(exc))
        sys.exit(1)
